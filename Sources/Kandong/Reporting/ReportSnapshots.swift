#if DEBUG
import AppKit
import SwiftUI
import KandongKit

/// `Kandong --render-feedback <folder> [crash.ips]` (debug builds only): renders the Feedback windows
/// and the menu bar icon to PNGs, without showing a window or sending anything.
@MainActor
enum ReportSnapshots {
    static func render(to folder: URL, crash: URL?) async {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let system = SystemInfo(version: "0.9.1", build: "29", macOS: "macOS 27.2.1 (26B131)", mac: "Mac15,3", backend: "LM Studio")
        func draft(_ status: FeedbackDraft.Status = .editing, _ change: (FeedbackDraft) -> Void = { _ in }) -> FeedbackDraft {
            let draft = FeedbackDraft(system: system, status: status)
            change(draft)
            return draft
        }
        let wrong = { (draft: FeedbackDraft) in
            draft.message = "行 in 银行 is read xíng\n\nIt should be háng here."
            draft.lookup = LookupExcerpt.text(source: "银行不会借给他", direction: .learn, words: [
                Segment(id: 0, kind: .word, text: "银行", original: "银行", syllables: [Syllable(marked: "yín"), Syllable(marked: "xíng")]),
                Segment(id: 1, kind: .word, text: "不会", original: "不会", syllables: [Syllable(marked: "bú"), Syllable(marked: "huì")]),
            ], translation: "The bank won't lend to him.")
        }
        var views: [(String, FeedbackDraft, Bool)] = [
            ("problem-empty", draft(), false),
            ("suggestion", draft { $0.kind = .suggestion; $0.message = "Show the HSK level in History" }, false),
            ("lookup-offered", draft(.editing, wrong), false),
            ("lookup-included", draft { wrong($0); $0.includesLookup = true; $0.contact = "jane@example.com" }, false),
            ("sending", draft(.sending) { $0.message = "The panel opens behind my window" }, false),
            ("failed", draft(.failed(ReportError.offline.localizedDescription)) { $0.message = "The panel opens behind my window" }, false),
            ("failed-long", draft(.failed(ReportError.unavailable.localizedDescription)) { $0.message = "The panel opens behind my window" }, false),
            ("too-long", draft { $0.message = String(repeating: "Too long. ", count: 900) }, false),
            ("sent", draft(.sent), false),
        ]
        if let crash, let report = try? CrashReport.parse(ipsData: Data(contentsOf: crash)) {
            views.append(("crash", FeedbackDraft(system: system, crashes: [CrashSubmission(report)]), false))
            views.append(("crash-report", FeedbackDraft(system: system, crashes: [CrashSubmission(report, occurrences: 2)]), true))
            print(report.signature, report.title, report.summary, separator: "\n")
        }
        // Each scenario waits for its own layout, so they can all go at once.
        await withTaskGroup(of: Void.self) { group in
            for (name, draft, showsReport) in views {
                for dark in [false, true] {
                    group.addTask { @MainActor in
                        let view = FeedbackView(draft: draft, showsReport: showsReport, send: {}, dismiss: {}, close: {})
                            .background(Color(nsColor: .windowBackgroundColor))
                            .environment(\.colorScheme, dark ? .dark : .light)
                        let host = NSHostingView(rootView: view)
                        host.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                        host.frame = NSRect(origin: .zero, size: host.fittingSize)
                        await save(host, to: folder.appendingPathComponent("\(name)-\(dark ? "dark" : "light").png"))
                    }
                }
            }
            for dot in [false, true] {
                group.addTask { @MainActor in
                    let view = NSImageView(image: StatusIcon.image(hasDot: dot))
                    view.imageScaling = .scaleProportionallyUpOrDown
                    view.frame = NSRect(x: 0, y: 0, width: 120, height: 100)
                    await save(view, to: folder.appendingPathComponent("icon\(dot ? "-dot" : "").png"))
                }
            }
        }
    }

    private static func save(_ view: NSView, to url: URL) async {
        view.layoutSubtreeIfNeeded()
        try? await Task.sleep(for: .milliseconds(300))
        view.layoutSubtreeIfNeeded()
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        try? bitmap.representation(using: .png, properties: [:])?.write(to: url)
    }
}
#endif
