import Foundation

/// Crashes since the user last sent or dismissed a Crash report. They're offered on every launch
/// until then; crashes from before Kandong had Feedback never are.
public final class CrashInbox {
    /// Up to three different crashes, newest first, with how often each happened.
    public private(set) var crashes: [CrashSubmission] = []
    /// Whether there's a crash since the user last opened the menu that offers to report it.
    public private(set) var hasUnseen = false

    private let defaults: UserDefaults
    private let folder: URL
    private var scanned = Date.distantPast

    private static let resolvedKey = "crashReportsResolved"
    private static let seenKey = "crashReportsSeen"

    public init(defaults: UserDefaults = .standard, folder: URL = CrashReportFinder.defaultFolder) {
        self.defaults = defaults
        self.folder = folder
        if defaults.object(forKey: Self.resolvedKey) == nil { defaults.set(Date(), forKey: Self.resolvedKey) }
    }

    public func check() {
        scanned = Date()
        let resolved = defaults.object(forKey: Self.resolvedKey) as? Date ?? scanned
        let seen = defaults.object(forKey: Self.seenKey) as? Date ?? .distantPast
        let found = CrashReportFinder.reports(in: folder, after: resolved).prefix(20).compactMap { file -> (CrashReport, Date)? in
            guard let report = try? CrashReport.parse(ipsData: Data(contentsOf: file.url)), report.isReportable else { return nil }
            return (report, file.date)
        }
        crashes = CrashReport.grouped(found.map(\.0)).prefix(3).map { CrashSubmission($0.report, occurrences: $0.count) }
        hasUnseen = found.contains { $0.1 > seen }
    }

    /// The user opened the menu, which offers the report.
    public func markSeen() {
        guard hasUnseen else { return }
        hasUnseen = false
        defaults.set(scanned, forKey: Self.seenKey)
    }

    /// The user sent or dismissed what was offered.
    public func resolve() {
        crashes = []
        hasUnseen = false
        defaults.set(scanned, forKey: Self.resolvedKey)
    }
}
