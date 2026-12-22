import CryptoKit
import Foundation

/// A crash report macOS wrote for Kandong (`~/Library/Logs/DiagnosticReports/Kandong-*.ips`), cut
/// down to what a bug report needs: versions, the exception and the crashing backtrace. Registers,
/// other threads, memory, loaded images and the user's ID are left out, and home folders are
/// redacted. See docs/adr/0012-feedback-through-a-relay.md.
public struct CrashReport: Equatable, Sendable {
    public struct Frame: Equatable, Sendable {
        public var image: String
        public var symbol: String?
        /// Offset into the image, for frames macOS couldn't symbolicate.
        public var imageOffset: Int?
        /// Offset into the symbol.
        public var symbolOffset: Int?
        public var file: String?
        public var line: Int?
    }

    public var incidentID: String
    public var bundleID: String?
    public var appVersion: String
    public var build: String
    public var macOS: String
    /// The Mac's model, or its CPU type in a report that has no model.
    public var mac: String
    public var exceptionType: String
    public var signal: String?
    public var terminationNamespace: String?
    public var terminationIndicator: String?
    public var terminationReasons: [String]
    /// Application-specific messages, e.g. "abort() called" or a Swift fatal error.
    public var messages: [String]
    public var queue: String?
    /// Where an uncaught exception was thrown, or else the crashed thread.
    public var frames: [Frame]
    /// The frames are where an uncaught Objective-C exception was thrown.
    public var fromException: Bool

    static let kandongImage = "Kandong"
    static let bundleID = "com.tiencheng.kandong"

    /// Reads an `.ips` file: a JSON header line, then the report as JSON.
    public static func parse(ipsData data: Data) throws -> CrashReport {
        guard let newline = data.firstIndex(of: UInt8(ascii: "\n")),
              let header = try JSONSerialization.jsonObject(with: data[..<newline]) as? [String: Any],
              let body = try JSONSerialization.jsonObject(with: data[data.index(after: newline)...]) as? [String: Any]
        else { throw CocoaError(.fileReadCorruptFile) }

        let images = (body["usedImages"] as? [[String: Any]]) ?? []
        func frames(_ list: Any?) -> [Frame] {
            ((list as? [[String: Any]]) ?? []).map { frame in
                let index = frame["imageIndex"] as? Int
                let image = index.flatMap { images.indices.contains($0) ? images[$0]["name"] as? String : nil }
                let file = (frame["sourceFile"] as? String).map { ($0 as NSString).lastPathComponent }
                return Frame(image: image ?? "???", symbol: frame["symbol"] as? String,
                             imageOffset: frame["imageOffset"] as? Int, symbolOffset: frame["symbolLocation"] as? Int,
                             file: file == "<compiler-generated>" ? nil : file, line: frame["sourceLine"] as? Int)
            }
        }
        let threads = (body["threads"] as? [[String: Any]]) ?? []
        let faulting = (body["faultingThread"] as? Int).flatMap { threads.indices.contains($0) ? threads[$0] : nil }
        let thrown = frames(body["lastExceptionBacktrace"])
        let exception = body["exception"] as? [String: Any]
        let termination = body["termination"] as? [String: Any]
        let messages = ((body["asi"] as? [String: [String]]) ?? [:]).sorted { $0.key < $1.key }.flatMap(\.value)

        return CrashReport(
            incidentID: header["incident_id"] as? String ?? body["incident"] as? String ?? "",
            bundleID: header["bundleID"] as? String,
            appVersion: header["app_version"] as? String ?? "?",
            build: header["build_version"] as? String ?? "?",
            macOS: header["os_version"] as? String ?? "?",
            mac: body["modelCode"] as? String ?? body["cpuType"] as? String ?? "?",
            exceptionType: exception?["type"] as? String ?? "?",
            signal: exception?["signal"] as? String,
            terminationNamespace: termination?["namespace"] as? String,
            terminationIndicator: termination?["indicator"] as? String,
            terminationReasons: termination?["reasons"] as? [String] ?? [],
            messages: messages,
            queue: (faulting?["queue"] ?? faulting?["name"]) as? String,
            frames: thrown.isEmpty ? frames(faulting?["frames"]) : thrown,
            fromException: !thrown.isEmpty
        )
    }

    /// A crash of the released app while it ran. A launch that dyld refused never ran Kandong's code
    /// (and a broken bundle can't report it anyway).
    public var isReportable: Bool {
        bundleID == Self.bundleID && terminationNamespace != "DYLD"
    }

    private static let runtimeFailure = "Swift runtime failure: "

    /// Kandong's own frames near the top of the backtrace, where the crash happened in its code.
    private var kandongFrames: [Frame] {
        frames.prefix(15).filter { $0.image == Self.kandongImage && $0.symbol?.hasPrefix(Self.runtimeFailure) == false }
    }

    /// Images and symbols that only throw, catch or abort, the same in every crash.
    private static let machineryImages: Set = ["libsystem_kernel.dylib", "libsystem_pthread.dylib", "libsystem_c.dylib", "libc++abi.dylib", "libobjc.A.dylib", "libswiftCore.dylib"]
    private static let machinerySymbols = ["__exceptionPreprocess", "+[NSException ", "+[NSApplication _crashOnException:]", "-[NSApplication _crashOnException:]"]

    /// Symbolicated frames below the crash machinery, where the crash came from.
    private var placeFrames: [Frame] {
        frames.filter { frame in
            guard let symbol = frame.symbol else { return false }
            return !Self.machineryImages.contains(frame.image) && !Self.machinerySymbols.contains { symbol.hasPrefix($0) }
        }
    }

    /// Frames that repeat back to back, as when Kandong runs out of stack calling itself.
    private struct Loop {
        var start: Int
        var length: Int
        /// How many times they appear in a row.
        var times: Int
        var end: Int { start + length * times }
    }

    /// Repeats of up to 64 frames appearing three times or more, in order.
    private static func loops(in frames: [Frame]) -> [Loop] {
        var loops: [Loop] = []
        var start = 0
        while start < frames.count {
            let found = (1...64).lazy.compactMap { length -> Loop? in
                var end = start + length
                while end < frames.count, frames[end] == frames[end - length] { end += 1 }
                let times = (end - start) / length
                return times >= 3 ? Loop(start: start, length: length, times: times) : nil
            }.first
            if let found {
                loops.append(found)
                start = found.end
            } else {
                start += 1
            }
        }
        return loops
    }

    /// The frames of a loop that takes up much of the backtrace, as when Kandong runs out of stack.
    /// macOS may record only a few rounds of it.
    private var mainLoop: ArraySlice<Frame>? {
        Self.loops(in: frames).first { $0.length * $0.times >= 30 }.map { frames[$0.start..<$0.start + $0.length] }
    }

    /// The same crash gets the same signature on every Mac and build: the exception type and the
    /// symbols at the top of the backtrace, never addresses. A loop runs out of stack at a
    /// different point each time, so it's known by the symbols in the loop.
    public var signature: String {
        let kandong = kandongFrames.compactMap(\.symbol)
        let symbols = mainLoop.map { Set($0.compactMap(\.symbol)).sorted() }
            ?? (kandong.isEmpty ? Array(placeFrames.compactMap(\.symbol).prefix(8)) : Array(kandong.prefix(5)))
        let digest = SHA256.hash(data: Data(([exceptionType] + symbols).joined(separator: "\n").utf8))
        return digest.prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    /// e.g. "Crash: Unexpectedly found nil while implicitly unwrapping an Optional value in AppDelegate.application(_:open:)".
    public var title: String {
        let loop = mainLoop
        let reason = loop != nil ? "Repeating calls"
            : frames.first?.symbol.flatMap { $0.hasPrefix(Self.runtimeFailure) ? String($0.dropFirst(Self.runtimeFailure.count)) : nil }
            ?? (fromException ? "Uncaught exception" : [exceptionType, signal.map { "(\($0))" }].compactMap { $0 }.joined(separator: " "))
        let inLoop = loop?.first { $0.image == Self.kandongImage && $0.symbol != nil } ?? loop?.first { $0.symbol != nil }
        let place = (inLoop ?? kandongFrames.first ?? placeFrames.first).flatMap { frame in
            frame.symbol.map { (frame.image == Self.kandongImage ? "" : frame.image + " ") + Self.plainSymbol($0) }
        }
        return Redaction.paths(in: "Crash: " + reason + (place.map { " in \($0)" } ?? "")).clipped(to: 120)
    }

    private static func plainSymbol(_ symbol: String) -> String {
        var symbol = symbol
        for prefix in ["specialized ", "@objc ", "merged "] where symbol.hasPrefix(prefix) {
            symbol.removeFirst(prefix.count)
        }
        return symbol
    }

    /// The report as sent: plain text, shown to the user before it's sent.
    public var summary: String {
        var lines = ["Kandong \(appVersion) (\(build)) · \(macOS) · \(mac)"]
        lines.append([exceptionType, signal.map { "(\($0))" }, terminationIndicator.map { "· \($0)" }].compactMap { $0 }.joined(separator: " "))
        lines += terminationReasons.prefix(5).map { "Reason: " + $0.clipped(to: 500) }
        lines += messages.prefix(5).map { "Message: " + $0.clipped(to: 500) }
        lines.append("")
        lines.append(fromException ? "Exception thrown at:" : "Crashed thread\(queue.map { " (\($0))" } ?? ""):")
        let backtrace = backtraceLines
        lines += backtrace.prefix(60)
        if backtrace.count > 60 { lines.append("… \(backtrace.count - 60) more lines") }
        return Redaction.paths(in: lines.joined(separator: "\n"))
    }

    /// One line a frame, with a loop's frames listed once.
    private var backtraceLines: [String] {
        var lines: [String] = []
        func add(_ range: Range<Int>) {
            for index in range {
                let number = String(index).padding(toLength: 4, withPad: " ", startingAt: 0)
                let image = frames[index].image.padding(toLength: max(frames[index].image.count, 24), withPad: " ", startingAt: 0)
                lines.append(number + image + " " + Self.describe(frames[index]))
            }
        }
        var next = 0
        for loop in Self.loops(in: frames) {
            add(next..<loop.start + loop.length)
            let above = loop.length == 1 ? "frame above repeats" : "\(loop.length) frames above repeat"
            lines.append("    … the \(above) \(loop.times - 1) more times")
            next = loop.end
        }
        add(next..<frames.count)
        return lines
    }

    private static func describe(_ frame: Frame) -> String {
        guard let symbol = frame.symbol else { return "+ \(frame.imageOffset ?? 0)" }
        if let file = frame.file { return "\(symbol) (\(file)\(frame.line.map { ":\($0)" } ?? ""))" }
        return symbol + (frame.symbolOffset.flatMap { $0 > 0 ? " + \($0)" : nil } ?? "")
    }

    /// Reports grouped by signature, in the order given, with how many times each crash happened.
    public static func grouped(_ reports: [CrashReport]) -> [(report: CrashReport, count: Int)] {
        var groups: [(report: CrashReport, count: Int)] = []
        for report in reports {
            if let index = groups.firstIndex(where: { $0.report.signature == report.signature }) {
                groups[index].count += 1
            } else {
                groups.append((report, 1))
            }
        }
        return groups
    }
}

/// Finds the crash reports macOS writes for Kandong.
public enum CrashReportFinder {
    public static var defaultFolder: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/DiagnosticReports")
    }

    /// Kandong's `.ips` files in `folder` written after `date`, newest first.
    public static func reports(in folder: URL, after date: Date) -> [(url: URL, date: Date)] {
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
        return files
            .filter { $0.lastPathComponent.hasPrefix("Kandong-") && $0.pathExtension == "ips" }
            .compactMap { url in
                (try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate).map { (url, $0) }
            }
            .filter { $0.1 > date }
            .sorted { $0.1 > $1.1 }
    }
}

/// Keeps the user's name out of reports.
public enum Redaction {
    /// `/Users/<name>/…` and the home folder become `~/…`.
    public static func paths(in text: String) -> String {
        var text = text
        let home = NSHomeDirectory()
        if home.count > 1 { text = text.replacingOccurrences(of: home, with: "~") }
        let userFolder = try! NSRegularExpression(pattern: #"/Users/[^/\s'"]+"#)
        return userFolder.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: "~")
    }
}
