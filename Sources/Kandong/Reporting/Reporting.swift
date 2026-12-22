import Foundation
import KandongKit

/// Where Feedback goes, and what it says about this Mac. See docs/adr/0012-feedback-through-a-relay.md.
enum Reporting {
    /// The relay that files issues on a private repo, from Info.plist (`KandongReportURL`). Nil under
    /// `swift run`, which hides Feedback.
    static var client: ReportClient? {
        (Bundle.main.object(forInfoDictionaryKey: "KandongReportURL") as? String)
            .flatMap { URL(string: $0) }
            .map { ReportClient(endpoint: $0, appVersion: version) }
    }

    private static var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "development build"
    }

    static func systemInfo(backend: BackendConfig) -> SystemInfo {
        let os = ProcessInfo.processInfo.operatingSystemVersion
        return SystemInfo(
            version: version,
            build: Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "?",
            macOS: "macOS \(os.majorVersion).\(os.minorVersion).\(os.patchVersion)" + (sysctl("kern.osversion").map { " (\($0))" } ?? ""),
            mac: sysctl("hw.model") ?? "?",
            backend: backend.reportedKind
        )
    }

    private static func sysctl(_ name: String) -> String? {
        var size = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var bytes = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &bytes, &size, nil, 0) == 0 else { return nil }
        return String(cString: bytes)
    }
}

extension LookupSession {
    /// What a Problem report about this Lookup can include, if there's anything to show.
    var excerpt: String? {
        guard !sourceText.isEmpty else { return nil }
        let inPassages = passages.compactMap(\.translation).joined(separator: "\n")
        return LookupExcerpt.text(source: sourceText, direction: direction, words: words,
                                  translation: translation ?? (inPassages.isEmpty ? nil : inPassages))
    }
}
