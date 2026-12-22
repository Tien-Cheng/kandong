import Foundation
import Testing
@testable import KandongKit

@Suite struct CrashReportTests {
    private static func fixture(_ name: String) throws -> Data {
        try Data(contentsOf: try #require(Bundle.module.url(forResource: "Fixtures/\(name)", withExtension: "ips")))
    }

    /// The fixture with its JSON edited, to build variations of a real report.
    private static func edited(_ name: String, header edit: (inout [String: Any]) -> Void = { _ in }, body editBody: (inout [String: Any]) -> Void) throws -> Data {
        let data = try fixture(name)
        let newline = try #require(data.firstIndex(of: UInt8(ascii: "\n")))
        var header = try #require(try JSONSerialization.jsonObject(with: data[..<newline]) as? [String: Any])
        var body = try #require(try JSONSerialization.jsonObject(with: data[data.index(after: newline)...]) as? [String: Any])
        edit(&header)
        editBody(&body)
        return try JSONSerialization.data(withJSONObject: header) + Data("\n".utf8) + JSONSerialization.data(withJSONObject: body)
    }

    @Test func readsASwiftRuntimeFailure() throws {
        let report = try CrashReport.parse(ipsData: Self.fixture("crash-swift-runtime"))
        #expect(report.appVersion == "0.1.0")
        #expect(report.build == "10")
        #expect(report.macOS == "macOS 27.0.1 (26A434)")
        #expect(report.exceptionType == "EXC_BREAKPOINT")
        #expect(report.signal == "SIGTRAP")
        #expect(report.queue == "com.apple.main-thread")
        #expect(!report.fromException)
        #expect(report.isReportable)
        #expect(report.frames[1] == CrashReport.Frame(image: "Kandong", symbol: "specialized AppDelegate.application(_:open:)", imageOffset: 27880, symbolOffset: 4840, file: "AppDelegate.swift", line: 57))
        #expect(report.title == "Crash: Unexpectedly found nil while implicitly unwrapping an Optional value in AppDelegate.application(_:open:)")
        #expect(report.summary.contains("Kandong 0.1.0 (10) · macOS 27.0.1 (26A434) · ARM-64"))
        #expect(report.summary.contains("Swift runtime failure: Unexpectedly found nil while implicitly unwrapping an Optional value\n"))
        #expect(report.summary.contains("specialized AppDelegate.application(_:open:) (AppDelegate.swift:57)"))
    }

    @Test func usesWhereAnUncaughtExceptionWasThrown() throws {
        let report = try CrashReport.parse(ipsData: Self.fixture("crash-exception"))
        #expect(report.fromException)
        #expect(report.frames.first?.symbol == "__exceptionPreprocess")
        #expect(report.messages == ["abort() called"])
        #expect(report.title == "Crash: Uncaught exception in AppKit -[NSWindow(NSDisplayCycle) _postWindowNeedsUpdateConstraints]")
        #expect(report.summary.contains("Exception thrown at:"))
        #expect(report.summary.contains("Message: abort() called"))
    }

    @Test func leavesOutRegistersAndOtherThreads() throws {
        let data = try Self.edited("crash-swift-runtime") { body in
            var threads = body["threads"] as! [[String: Any]]
            threads[0]["threadState"] = ["x": [["value": 123456789]]]
            body["threads"] = threads
            body["userID"] = 501
        }
        let summary = try CrashReport.parse(ipsData: data).summary
        #expect(!summary.contains("123456789"))
        #expect(!summary.contains("501"))
        #expect(summary.split(separator: "\n").count < 40)
    }

    @Test func signatureIgnoresAddressesAndVersions() throws {
        let original = try CrashReport.parse(ipsData: Self.fixture("crash-swift-runtime"))
        let moved = try CrashReport.parse(ipsData: Self.edited("crash-swift-runtime", header: { $0["app_version"] = "0.9.0" }) { body in
            var threads = body["threads"] as! [[String: Any]]
            threads[0]["frames"] = (threads[0]["frames"] as! [[String: Any]]).map { var frame = $0; frame["imageOffset"] = 99; frame["sourceLine"] = 80; return frame }
            body["threads"] = threads
        })
        #expect(moved.signature == original.signature)
        #expect(original.signature.count == 16)
    }

    @Test func signatureChangesWithWhereKandongCrashed() throws {
        let original = try CrashReport.parse(ipsData: Self.fixture("crash-swift-runtime"))
        let elsewhere = try CrashReport.parse(ipsData: Self.edited("crash-swift-runtime") { body in
            var threads = body["threads"] as! [[String: Any]]
            var frames = threads[0]["frames"] as! [[String: Any]]
            frames[1]["symbol"] = "LookupSession.finish()"
            threads[0]["frames"] = frames
            body["threads"] = threads
        })
        #expect(elsewhere.signature != original.signature)
        #expect(elsewhere.title.hasSuffix("in LookupSession.finish()"))
    }

    @Test func skipsLaunchFailuresAndOtherApps() throws {
        let dyld = try CrashReport.parse(ipsData: Self.edited("crash-swift-runtime") { body in
            body["termination"] = ["namespace": "DYLD", "indicator": "Library missing"]
        })
        #expect(!dyld.isReportable)
        let other = try CrashReport.parse(ipsData: Self.edited("crash-swift-runtime", header: { $0["bundleID"] = "com.example.other" }) { _ in })
        #expect(!other.isReportable)
        #expect(throws: (any Error).self) { try CrashReport.parse(ipsData: Data("not a report".utf8)) }
    }

    @Test func redactsHomeFolders() throws {
        let report = try CrashReport.parse(ipsData: Self.edited("crash-swift-runtime") { body in
            body["termination"] = ["namespace": "SIGNAL", "indicator": "Trace/BPT trap: 5",
                                   "reasons": ["tried: '/Users/jane.doe/Applications/Kandong.app/Contents/Frameworks/Sparkle'", "at \(NSHomeDirectory())/x"]]
        })
        #expect(report.summary.contains("tried: '~/Applications/Kandong.app/Contents/Frameworks/Sparkle'"))
        #expect(report.summary.contains("at ~/x"))
        #expect(!report.summary.contains("jane.doe"))
        #expect(!report.summary.contains(NSHomeDirectory()))
    }

    @Test func groupsRepeatsOfTheSameCrash() throws {
        let a = try CrashReport.parse(ipsData: Self.fixture("crash-swift-runtime"))
        let b = try CrashReport.parse(ipsData: Self.fixture("crash-exception"))
        let groups = CrashReport.grouped([a, b, a])
        #expect(groups.map(\.report) == [a, b])
        #expect(groups.map(\.count) == [2, 1])
    }

    @Test func findsKandongReportsNewestFirst() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("crash-finder-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let now = Date()
        for (name, age) in [("Kandong-old.ips", 3600.0), ("Kandong-new.ips", 10), ("Kandong-newer.ips", 5), ("Other-new.ips", 5), ("Kandong-new.diag", 5)] {
            let url = folder.appendingPathComponent(name)
            try Data().write(to: url)
            try FileManager.default.setAttributes([.modificationDate: now.addingTimeInterval(-age)], ofItemAtPath: url.path)
        }
        let found = CrashReportFinder.reports(in: folder, after: now.addingTimeInterval(-60))
        #expect(found.map(\.url.lastPathComponent) == ["Kandong-newer.ips", "Kandong-new.ips"])
    }

    @Test func crashSubmissionCarriesTheReport() throws {
        let report = try CrashReport.parse(ipsData: Self.fixture("crash-swift-runtime"))
        let submission = CrashSubmission(report, occurrences: 2, note: "  \n")
        #expect(submission.signature == report.signature)
        #expect(submission.report == report.summary)
        #expect(submission.note == nil)
        #expect(submission.system == SystemInfo(version: "0.1.0", build: "10", macOS: "macOS 27.0.1 (26A434)", mac: "ARM-64"))
    }

    // MARK: Loops

    private static func frame(_ image: String, _ symbol: String) -> CrashReport.Frame {
        CrashReport.Frame(image: image, symbol: symbol, symbolOffset: 8)
    }

    /// A stack overflow whose last call happened at `top`, part way round the loop.
    private static func overflow(top: [String], from offset: Int, times: Int = 50) throws -> CrashReport {
        let loop = [frame("SwiftUI", "label()"), frame("Kandong", "ReadingNode.label()"), frame("AppKit", "attribute")]
        let turned = Array(loop[offset...] + loop[..<offset])
        var report = try CrashReport.parse(ipsData: fixture("crash-swift-runtime"))
        report.exceptionType = "EXC_BAD_ACCESS"
        report.frames = top.map { frame("CoreFoundation", $0) } + (0..<times).flatMap { _ in turned } + [frame("Kandong", "main")]
        return report
    }

    @Test func listsALoopOnce() throws {
        let summary = try Self.overflow(top: ["__CFStringEqual"], from: 0).summary
        #expect(summary.components(separatedBy: "ReadingNode.label()").count == 2)
        #expect(summary.contains("… the 3 frames above repeat 49 more times"))
        #expect(summary.contains("main"))
        #expect(summary.split(separator: "\n").count < 15)
    }

    @Test func knowsALoopWhereverItRanOutOfStack() throws {
        let one = try Self.overflow(top: ["__CFStringEqual"], from: 0)
        let other = try Self.overflow(top: ["dyld_get_active_platform", "_CFMacOSCompatible"], from: 2, times: 12)
        #expect(one.signature == other.signature)
        #expect(one.title == "Crash: Repeating calls in ReadingNode.label()")
    }

    @Test func aFewRepeatsAreNotTheCrash() throws {
        let few = try Self.overflow(top: [], from: 0, times: 3)
        #expect(!few.title.contains("Repeating calls"))
        #expect(few.summary.contains("repeat 2 more times"))
    }
}

@Suite struct CrashInboxTests {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("crash-inbox-\(UUID().uuidString)")
    private let suite = "crash-inbox-\(UUID().uuidString)"

    private func crash(_ name: String, _ fixture: String = "crash-swift-runtime", at date: Date) throws {
        let source = try #require(Bundle.module.url(forResource: "Fixtures/\(fixture)", withExtension: "ips"))
        let url = folder.appendingPathComponent("Kandong-\(name).ips")
        try Data(contentsOf: source).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: date], ofItemAtPath: url.path)
    }

    @Test func offersACrashUntilItsSentOrDismissed() throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer {
            try? FileManager.default.removeItem(at: folder)
            defaults.removePersistentDomain(forName: suite)
        }
        try crash("before", at: Date().addingTimeInterval(-60))
        let first = CrashInbox(defaults: defaults, folder: folder)
        first.check()
        #expect(first.crashes.isEmpty)
        #expect(!first.hasUnseen)

        // Dated just after the first launch, and before the next check.
        defaults.set(Date().addingTimeInterval(-30), forKey: "crashReportsResolved")
        try crash("a", at: Date().addingTimeInterval(-20))
        try crash("b", at: Date().addingTimeInterval(-10))
        try crash("c", "crash-exception", at: Date().addingTimeInterval(-15))
        let second = CrashInbox(defaults: defaults, folder: folder)
        second.check()
        #expect(second.crashes.map(\.occurrences) == [2, 1])
        #expect(second.hasUnseen)
        second.markSeen()
        #expect(!second.hasUnseen)

        // The dot is gone on the next launch, but the offer stands.
        let third = CrashInbox(defaults: defaults, folder: folder)
        third.check()
        #expect(third.crashes.count == 2)
        #expect(!third.hasUnseen)
        third.resolve()
        #expect(third.crashes.isEmpty)

        let fourth = CrashInbox(defaults: defaults, folder: folder)
        fourth.check()
        #expect(fourth.crashes.isEmpty)
    }
}
