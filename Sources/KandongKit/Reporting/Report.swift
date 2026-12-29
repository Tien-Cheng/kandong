import Foundation

/// What Feedback says about the Mac and Kandong: versions, the Mac's model and the kind of Backend,
/// never the Backend's name, URL or key.
public struct SystemInfo: Codable, Equatable, Sendable {
    public var version: String
    public var build: String
    public var macOS: String
    /// e.g. "Mac15,3".
    public var mac: String
    public var backend: String?

    public init(version: String, build: String, macOS: String, mac: String, backend: String? = nil) {
        self.version = version
        self.build = build
        self.macOS = macOS
        self.mac = mac
        self.backend = backend
    }

    /// e.g. "Kandong 0.9.1 (29) · macOS 27.2.1 (26B131) · Mac15,3 · Apple Intelligence"
    public var summary: String {
        (["Kandong \(version) (\(build))", macOS, mac] + (backend.map { [$0] } ?? [])).joined(separator: " · ")
    }
}

extension BackendConfig {
    /// What Feedback calls this Backend: its preset or type, never the name or URL the user gave it.
    public var reportedKind: String {
        switch type {
        case .appleIntelligence: "Apple Intelligence"
        case .appleTranslate: "Apple Translate"
        case .chatGPT: "ChatGPT"
        case .anthropic: "Anthropic"
        case .openAICompatible: preset.flatMap { $0 == .other ? nil : $0.displayName } ?? "OpenAI-compatible"
        case .acp: acp.flatMap { $0.preset == .other ? nil : $0.preset.displayName } ?? "ACP"
        }
    }
}

public enum FeedbackKind: String, Codable, CaseIterable, Identifiable, Sendable {
    case problem, suggestion

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .problem: "Problem"
        case .suggestion: "Suggestion"
        }
    }
}

/// A crash the user agreed to send, with how many times it happened since the last report.
public struct CrashSubmission: Encodable, Equatable, Sendable {
    public var signature: String
    public var title: String
    public var report: String
    public var note: String?
    public var occurrences: Int
    public var system: SystemInfo

    public init(_ crash: CrashReport, occurrences: Int = 1, note: String? = nil) {
        signature = crash.signature
        title = crash.title
        report = crash.summary
        self.occurrences = min(occurrences, 100)
        system = SystemInfo(version: crash.appVersion, build: crash.build, macOS: crash.macOS, mac: crash.mac)
        self.note = Self.noted(note)
    }

    public func with(note: String) -> CrashSubmission {
        var copy = self
        copy.note = Self.noted(note)
        return copy
    }

    private static func noted(_ note: String?) -> String? {
        note.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.flatMap { $0.isEmpty ? nil : $0 }
    }
}

/// A Suggestion or Problem report. The user writes one message; the issue's title is its first line.
public struct FeedbackSubmission: Encodable, Equatable, Sendable {
    public var kind: FeedbackKind
    public var title: String
    public var details: String
    /// Where to reply, if the user gave an address.
    public var contact: String?
    /// The Lookup it's about, if the user chose to include it.
    public var lookup: String?
    public var system: SystemInfo

    /// The relay's limits, in UTF-16 units as it counts them.
    public static let messageLimit = 8_000
    static let titleLimit = 120

    public init(kind: FeedbackKind, message: String, contact: String = "", lookup: String? = nil, system: SystemInfo) {
        self.kind = kind
        (title, details) = Self.split(message)
        let contact = contact.trimmingCharacters(in: .whitespacesAndNewlines)
        self.contact = contact.isEmpty ? nil : contact
        self.lookup = lookup
        self.system = system
    }

    /// The first line as the title, the rest as the details. A first line too long for a title is
    /// shortened there and the details have the whole message.
    static func split(_ message: String) -> (title: String, details: String) {
        let message = message.trimmingCharacters(in: .whitespacesAndNewlines)
        let end = message.firstIndex(where: \.isNewline) ?? message.endIndex
        let line = message[..<end].trimmingCharacters(in: .whitespaces)
        if line.utf16.count <= titleLimit {
            return (line, message[end...].trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return (line.clipped(to: titleLimit), message)
    }
}

extension String {
    /// At most `limit` UTF-16 units, ending in "…" when shortened, and never splitting a character.
    func clipped(to limit: Int) -> String {
        guard utf16.count > limit else { return self }
        var kept = "", length = 0
        for character in self {
            length += character.utf16.count
            if length > limit - 1 { break }
            kept.append(character)
        }
        return kept + "…"
    }
}

/// The Lookup a Problem report is about: its text, readings and Translation, as they'd be sent.
public enum LookupExcerpt {
    public static func text(source: String, direction: Direction, words: [Segment], translation: String?) -> String {
        var parts = ["Text: " + source.clipped(to: 2_000)]
        let translation = translation.flatMap { $0.isEmpty ? nil : $0.clipped(to: 3_000) }
        if direction == .reverse, let translation { parts.append("Chinese: " + translation) }
        let readings = words.map { "\($0.original) \($0.pinyin)" }.joined(separator: " · ")
        if !readings.isEmpty { parts.append("Readings: " + readings.clipped(to: 3_000)) }
        if direction == .learn, let translation { parts.append("Translation: " + translation) }
        return parts.joined(separator: "\n\n")
    }
}

/// Something sent to the report relay, which files it as a GitHub issue.
public enum Report: Equatable, Sendable {
    case crash(CrashSubmission)
    case feedback(FeedbackSubmission)
}

public enum ReportError: LocalizedError, Equatable {
    case offline
    case rateLimited
    case rejected(String)
    case unavailable

    public var errorDescription: String? {
        switch self {
        case .offline: "Not sent. Check your internet connection."
        case .rateLimited: "Not sent: too many reports at once. Wait a minute."
        case .rejected(let message): "Not sent. \(message)"
        case .unavailable: "Not sent. Kandong's report service isn't working right now."
        }
    }
}

/// Sends reports to the relay (`worker/` in this repo), which holds the GitHub token.
public struct ReportClient: Sendable {
    public let endpoint: URL
    let appVersion: String
    let session: URLSession

    public init(endpoint: URL, appVersion: String, session: URLSession = .shared) {
        self.endpoint = endpoint
        self.appVersion = appVersion
        self.session = session
    }

    public func send(_ report: Report) async throws {
        var request: URLRequest
        switch report {
        case .crash(let crash):
            request = URLRequest(url: endpoint.appending(path: "v1/crash"))
            request.httpBody = try JSONEncoder().encode(crash)
        case .feedback(let feedback):
            request = URLRequest(url: endpoint.appending(path: "v1/feedback"))
            request.httpBody = try JSONEncoder().encode(feedback)
        }
        request.httpMethod = "POST"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("Kandong/\(appVersion)", forHTTPHeaderField: "User-Agent")

        let data: Data, response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw ReportError.offline
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        let body = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        switch status {
        case 200..<300:
            // A login page on public Wi-Fi also answers 200; only the relay names an issue.
            guard body?["issueURL"] is String else { throw ReportError.unavailable }
        case 429: throw ReportError.rateLimited
        // 503: the relay is switched off, and says so.
        case 400..<500, 503:
            guard let message = body?["error"] as? String else { throw ReportError.unavailable }
            throw ReportError.rejected(message)
        default: throw ReportError.unavailable
        }
    }
}
