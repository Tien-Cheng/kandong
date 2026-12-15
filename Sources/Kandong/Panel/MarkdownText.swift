import SwiftUI
import KandongKit

/// Renders the Explanation's Markdown: headings, bullets, tables and inline styling. Its Chinese is
/// set a little larger than the English around it, in the user's Chinese typeface, so strokes stay clear.
struct MarkdownText: View {
    let markdown: String
    var typeface: ReadingTypeface = .kai

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(MarkdownLines.parse(markdown).enumerated()), id: \.offset) { _, block in
                switch block {
                case .blank:
                    Color.clear.frame(height: 2)
                case .heading(let text):
                    inline(text, strong: true).font(.headline)
                case .bullet(let level, let text):
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text("•")
                        inline(text)
                    }
                    .padding(.leading, CGFloat(level) * 12)
                case .paragraph(let text):
                    inline(text)
                case .table(let headers, let alignments, let rows):
                    tableView(headers: headers, alignments: alignments, rows: rows)
                }
            }
        }
        .textSelection(.enabled)
    }

    private static let hanSize: CGFloat = 15

    private func tableView(headers: [String], alignments: [MarkdownLines.ColumnAlignment], rows: [[String]]) -> some View {
        Grid(alignment: .topLeading, horizontalSpacing: 14, verticalSpacing: 0) {
            GridRow {
                ForEach(Array(headers.enumerated()), id: \.offset) { col, header in
                    tableCell(inline(header, strong: true).fontWeight(.semibold),
                              alignments: alignments, column: col, isLast: col + 1 == headers.count)
                }
            }
            if !rows.isEmpty {
                Divider().gridCellUnsizedAxes(.horizontal)
            }
            ForEach(Array(rows.enumerated()), id: \.offset) { rowIndex, row in
                GridRow {
                    ForEach(Array(row.enumerated()), id: \.offset) { col, cell in
                        tableCell(inline(cell),
                                  alignments: alignments, column: col, isLast: col + 1 == headers.count)
                    }
                }
                if rowIndex + 1 < rows.count {
                    Divider()
                        .opacity(0.45)
                        .gridCellUnsizedAxes(.horizontal)
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
        .background(.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6))
        .overlay(
            RoundedRectangle(cornerRadius: 6)
                .stroke(.separator.opacity(0.5), lineWidth: 0.5)
        )
        .padding(.vertical, 2)
    }

    @ViewBuilder
    private func tableCell(_ text: Text, alignments: [MarkdownLines.ColumnAlignment], column: Int, isLast: Bool) -> some View {
        let content = text
            .multilineTextAlignment(textAlignment(for: alignments, at: column))
            .padding(.vertical, 5)
            .fixedSize(horizontal: false, vertical: true)
            .gridColumnAlignment(horizontalAlignment(for: alignments, at: column))
        if isLast {
            content.frame(maxWidth: .infinity, alignment: frameAlignment(for: alignments, at: column))
        } else {
            content
        }
    }

    private func horizontalAlignment(for alignments: [MarkdownLines.ColumnAlignment], at column: Int) -> HorizontalAlignment {
        guard column < alignments.count else { return .leading }
        switch alignments[column] {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    private func frameAlignment(for alignments: [MarkdownLines.ColumnAlignment], at column: Int) -> Alignment {
        guard column < alignments.count else { return .topLeading }
        switch alignments[column] {
        case .leading: return .topLeading
        case .center: return .top
        case .trailing: return .topTrailing
        }
    }

    private func textAlignment(for alignments: [MarkdownLines.ColumnAlignment], at column: Int) -> TextAlignment {
        guard column < alignments.count else { return .leading }
        switch alignments[column] {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    private func inline(_ text: String, strong: Bool = false) -> Text {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        var attributed = (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
        var start = attributed.startIndex
        while let first = attributed.characters[start...].firstIndex(where: \.isHan) {
            let end = attributed.characters[first...].firstIndex { !$0.isHan } ?? attributed.endIndex
            for (intent, range) in attributed[first..<end].runs[\.inlinePresentationIntent] {
                // The bundled WenKai has one weight, so emphasis falls to the system face.
                let isStrong = strong || intent?.contains(.stronglyEmphasized) == true
                attributed[range].font = isStrong ? .system(size: Self.hanSize, weight: .semibold) : ReadingFont.font(size: Self.hanSize, typeface: typeface)
            }
            start = end
        }
        return Text(attributed)
    }
}
