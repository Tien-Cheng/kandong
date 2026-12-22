import AppKit
import SwiftUI
import KandongKit

/// The window for Feedback: one for Suggestions and Problem reports, another for a Crash report.
@MainActor
final class FeedbackWindowController: NSObject, NSWindowDelegate {
    private(set) var draft: FeedbackDraft?
    private var window: NSWindow?
    private let client: ReportClient

    init(client: ReportClient) {
        self.client = client
    }

    /// Shows the draft that was left, or a new one.
    /// - Parameter onResolve: called once it's sent, or dismissed with Don't Send.
    func show(_ makeDraft: () -> FeedbackDraft, onResolve: @escaping () -> Void = {}) {
        if draft == nil || draft?.status == .sent {
            close()
            draft = makeDraft()
        }
        guard let draft else { return }
        if window == nil {
            let view = FeedbackView(draft: draft, send: { [weak self] in
                self?.send(draft, onResolve: onResolve)
            }, dismiss: { [weak self] in
                self?.draft = nil
                self?.close()
                onResolve()
            }, close: { [weak self] in self?.close() })
            let window = NSWindow(contentViewController: NSHostingController(rootView: view))
            window.styleMask = [.titled, .closable]
            window.title = draft.isCrash ? "Crash Report" : "Send Feedback"
            window.isReleasedWhenClosed = false
            window.delegate = self
            window.center()
            self.window = window
        }
        NSApp.activate()
        window?.makeKeyAndOrderFront(nil)
    }

    private func send(_ draft: FeedbackDraft, onResolve: @escaping () -> Void) {
        Task {
            await draft.send(with: client)
            if draft.status == .sent {
                onResolve()
            } else if window == nil {
                // Closed while it was sending: say that it didn't go.
                show({ draft }, onResolve: onResolve)
            }
        }
    }

    private func close() {
        window?.close()
    }

    func windowWillClose(_ notification: Notification) {
        window = nil
        if draft?.status == .sent { draft = nil }
    }
}

struct FeedbackView: View {
    @Bindable var draft: FeedbackDraft
    let send: () -> Void
    /// Don't Send, for a Crash report.
    let dismiss: () -> Void
    let close: () -> Void
    @ViewState private var showsReport: Bool

    init(draft: FeedbackDraft, showsReport: Bool = false, send: @escaping () -> Void, dismiss: @escaping () -> Void, close: @escaping () -> Void) {
        self.draft = draft
        self.send = send
        self.dismiss = dismiss
        self.close = close
        _showsReport = ViewState(wrappedValue: showsReport)
    }

    var body: some View {
        Group {
            if draft.status == .sent {
                sent
            } else {
                VStack(alignment: .leading, spacing: 14) {
                    if draft.isCrash { crashFields } else { feedbackFields }
                    footer
                }
            }
        }
        .padding(20)
        .frame(width: 460)
        .fixedSize(horizontal: false, vertical: true)
    }

    // MARK: Suggestion or Problem report

    @ViewBuilder private var feedbackFields: some View {
        Group {
            Picker("Kind of feedback", selection: $draft.kind) {
                ForEach(FeedbackKind.allCases) { Text($0.displayName).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            .frame(maxWidth: .infinity)
            MessageField(text: $draft.message, prompt: draft.kind == .problem ? "What happened, and what did you expect?" : "What would you like Kandong to do?", height: 130)
            if let lookup = draft.lookup {
                VStack(alignment: .leading, spacing: 8) {
                    Toggle("Include this Lookup", isOn: $draft.includesLookup)
                        .help("Adds its text, readings and Translation")
                    if draft.includesLookup { SentText(lookup, height: 96) }
                }
            }
            TextField("Email", text: $draft.contact, prompt: Text("Email, if you'd like a reply (optional)"))
                .labelsHidden()
                .textFieldStyle(.roundedBorder)
                .textContentType(.emailAddress)
        }
        .disabled(draft.status == .sending)
        VStack(alignment: .leading, spacing: 2) {
            Text("Goes privately to Kandong's developer, along with:")
            Text(draft.system.summary).textSelection(.enabled)
        }
        .font(.callout)
        .foregroundStyle(.secondary)
    }

    // MARK: Crash report

    @ViewBuilder private var crashFields: some View {
        let times = draft.crashes.map(\.occurrences).reduce(0, +)
        VStack(alignment: .leading, spacing: 4) {
            Text(times > 1 ? "Kandong quit unexpectedly \(times) times" : "Kandong quit unexpectedly")
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
            Text("A report helps get it fixed. It says where Kandong stopped and which versions you have, and goes only to its developer.")
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        MessageField(text: $draft.message, prompt: "What were you doing? (optional)", height: 64)
            .disabled(draft.status == .sending)
        DisclosureGroup("Crash report", isExpanded: $showsReport) {
            SentText(draft.crashText, height: 180, isCode: true).padding(.top, 6)
        }
    }

    // MARK: Sending

    @ViewBuilder private var footer: some View {
        if case .failed(let message) = draft.status {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Label {
                    Text(message).fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Sheet.corrected)
                }
                Spacer(minLength: 4)
                Button("Copy Text") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(draft.plainText, forType: .string)
                }
                .controlSize(.small)
                .help("Copy everything you wrote, to keep or send another way")
            }
        } else if draft.isTooLong {
            Text("That's too long to send. Shorten it by \((draft.message.utf16.count - (draft.isCrash ? 2_000 : FeedbackSubmission.messageLimit)).formatted()) characters.")
                .foregroundStyle(.secondary)
        }
        HStack {
            if draft.status == .sending {
                ProgressView().controlSize(.small)
                Text("Sending…").foregroundStyle(.secondary)
            }
            Spacer()
            if draft.isCrash {
                Button("Don't Send", action: dismiss).disabled(draft.status == .sending)
            } else {
                Button("Cancel", action: close).keyboardShortcut(.cancelAction).disabled(draft.status == .sending)
            }
            Button(isFailed ? "Try Again" : "Send", action: send)
                .keyboardShortcut(.return, modifiers: .command)
                .buttonStyle(.borderedProminent)
                .disabled(!draft.canSend)
                .help("Send (⌘↩)")
        }
    }

    private var isFailed: Bool {
        if case .failed = draft.status { true } else { false }
    }

    private var sent: some View {
        VStack(spacing: 14) {
            Image(systemName: "checkmark.circle.fill")
                .font(.largeTitle)
                .foregroundStyle(.green)
                .accessibilityHidden(true)
            Text("Sent. Thank you!").font(.headline)
            Button("Done", action: close).keyboardShortcut(.defaultAction)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
    }
}

/// A box to write in: Return starts a new line, and Tab moves on rather than typing a tab.
private struct MessageField: View {
    @Binding var text: String
    let prompt: String
    let height: CGFloat

    var body: some View {
        TextEditor(text: $text)
            .font(.body)
            .scrollContentBackground(.hidden)
            .padding(.horizontal, 3)
            .padding(.vertical, 7)
            .overlay(alignment: .topLeading) {
                if text.isEmpty {
                    // Lined up with the editor's text, which is inset by 5 points.
                    Text(prompt)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 7)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .frame(height: height)
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color(nsColor: .separatorColor)).allowsHitTesting(false))
            .accessibilityLabel(prompt)
            .onKeyPress(keys: [.tab], phases: .down) { press in
                guard let window = NSApp.keyWindow else { return .ignored }
                if press.modifiers.contains(.shift) { window.selectPreviousKeyView(nil) } else { window.selectNextKeyView(nil) }
                return .handled
            }
    }
}

/// Something that will be sent, word for word.
private struct SentText: View {
    let text: String
    let height: CGFloat
    let isCode: Bool

    init(_ text: String, height: CGFloat, isCode: Bool = false) {
        self.text = text
        self.height = height
        self.isCode = isCode
    }

    var body: some View {
        // Backtraces read best unwrapped, scrolling sideways.
        ScrollView(isCode ? [.vertical, .horizontal] : .vertical) {
            Text(text)
                .font(isCode ? .caption.monospaced() : .callout)
                .textSelection(.enabled)
                .fixedSize(horizontal: isCode, vertical: true)
                .padding(8)
                .frame(maxWidth: isCode ? nil : .infinity, alignment: .leading)
        }
        .defaultScrollAnchor(.topLeading)
        .frame(maxWidth: .infinity)
        .frame(height: height)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 6))
    }
}
