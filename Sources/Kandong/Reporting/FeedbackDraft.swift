import AppKit
import Observation
import KandongKit

/// Feedback being written. It outlives its window, so closing the window loses nothing.
@MainActor
@Observable
final class FeedbackDraft {
    enum Status: Equatable {
        case editing
        case sending
        case sent
        case failed(String)
    }

    var kind = FeedbackKind.problem
    /// The whole message, or for a Crash report what the user was doing.
    var message = ""
    var contact = ""
    /// The Lookup it was opened from. Sent only if `includesLookup`.
    var lookup: String?
    var includesLookup = false
    var system: SystemInfo
    /// The crashes to report; empty for a Suggestion or Problem report.
    let crashes: [CrashSubmission]
    private(set) var status = Status.editing
    /// How many of `crashes` have gone, so trying again doesn't send them twice.
    @ObservationIgnored private var sentCrashes = 0

    init(system: SystemInfo, crashes: [CrashSubmission] = [], status: Status = .editing) {
        self.system = system
        self.crashes = crashes
        self.status = status
    }

    var isCrash: Bool { !crashes.isEmpty }
    var isTooLong: Bool { message.utf16.count > (isCrash ? 2_000 : FeedbackSubmission.messageLimit) }

    var canSend: Bool {
        status != .sending && !isTooLong && (isCrash || !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    /// The crash reports, exactly as sent.
    var crashText: String {
        crashes.map { "\($0.title)\n\n\($0.report)" }.joined(separator: "\n\n――――――――\n\n")
    }

    private var reports: [Report] {
        guard isCrash else {
            return [.feedback(FeedbackSubmission(kind: kind, message: message, contact: contact,
                                                 lookup: includesLookup ? lookup : nil, system: system))]
        }
        return crashes.map { .crash($0.with(note: message)) }
    }

    /// Everything that would be sent, for the user to keep or send another way.
    var plainText: String {
        ([message] + (isCrash ? [crashText] : [includesLookup ? lookup ?? "" : "", system.summary]))
            .filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    func send(with client: ReportClient) async {
        guard canSend else { return }
        status = .sending
        do {
            for report in reports.dropFirst(sentCrashes) {
                try await client.send(report)
                if isCrash { sentCrashes += 1 }
            }
            status = .sent
            AppModel.announce("Feedback sent")
        } catch {
            status = .failed(error.localizedDescription)
            AppModel.announce(error.localizedDescription)
        }
    }
}
