import Foundation

/// Splits a model's Markdown Explanation into simple blocks the panel can render line by line,
/// forgiving the sloppy syntax models sometimes stream ("-**word**", an unclosed "**").
public enum MarkdownLines {
    public enum ColumnAlignment: Equatable, Sendable {
        case leading
        case center
        case trailing
    }

    public enum Block: Equatable, Sendable {
        case blank
        case heading(String)
        case bullet(level: Int, text: String)
        case paragraph(String)
        case table(headers: [String], alignments: [ColumnAlignment], rows: [[String]])
    }

    public static func parse(_ markdown: String) -> [Block] {
        let lines = markdown.components(separatedBy: .newlines)
        var blocks: [Block] = []
        var index = 0

        while index < lines.count {
            if index + 1 < lines.count,
               let headers = tableCells(lines[index]),
               let alignments = tableAlignments(lines[index + 1], expectedColumns: headers.count) {
                var rows: [[String]] = []
                var rowIndex = index + 2
                while rowIndex < lines.count {
                    let trimmed = lines[rowIndex].trimmingCharacters(in: .whitespaces)
                    if trimmed.isEmpty || trimmed.hasPrefix("#") { break }
                    guard let rawCells = tableCells(lines[rowIndex]) else { break }
                    rows.append(normalizeRow(rawCells, columnCount: headers.count))
                    rowIndex += 1
                }
                blocks.append(.table(headers: headers.map(balanced), alignments: alignments, rows: rows))
                index = rowIndex
                continue
            }
            blocks.append(block(lines[index]))
            index += 1
        }
        return blocks
    }

    static func block(_ raw: String) -> Block {
        let line = raw.trimmingCharacters(in: .whitespaces)
        if line.isEmpty { return .blank }
        if line.hasPrefix("#") {
            return .heading(balanced(line.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces)))
        }
        let level = raw.prefix(while: { $0 == " " || $0 == "\t" }).count / 2
        for marker in ["- ", "* ", "+ ", "• ", "•"] where line.hasPrefix(marker) {
            return .bullet(level: level, text: balanced(String(line.dropFirst(marker.count)).trimmingCharacters(in: .whitespaces)))
        }
        // "-**word**: …" — a bullet missing its space.
        if line.hasPrefix("-"), !line.hasPrefix("--"), line.dropFirst().first.map({ !$0.isNumber }) ?? false {
            return .bullet(level: level, text: balanced(String(line.dropFirst()).trimmingCharacters(in: .whitespaces)))
        }
        return .paragraph(balanced(line))
    }

    /// Splits a GFM pipe-table row into trimmed cells, respecting `\|` escapes and inline `` `code` `` spans.
    /// Returns nil if the line does not contain an unescaped pipe separator.
    static func tableCells(_ raw: String) -> [String]? {
        let trimmed = raw.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty, trimmed.contains("|") else { return nil }

        var cells: [String] = []
        var current = ""
        var codeDelimiter = 0
        var sawPipe = false
        let chars = Array(trimmed)
        var i = 0

        while i < chars.count {
            let ch = chars[i]
            if ch == "\\" && codeDelimiter == 0 && i + 1 < chars.count && chars[i + 1] == "|" {
                current.append("|")
                i += 2
                continue
            }
            if ch == "`" {
                let start = i
                while i < chars.count, chars[i] == "`" { i += 1 }
                let length = i - start
                if codeDelimiter == 0 { codeDelimiter = length }
                else if codeDelimiter == length { codeDelimiter = 0 }
                current.append(contentsOf: chars[start..<i])
                continue
            }
            if ch == "|" && codeDelimiter == 0 {
                sawPipe = true
                cells.append(current.trimmingCharacters(in: .whitespaces))
                current = ""
                i += 1
                continue
            }
            current.append(ch)
            i += 1
        }
        cells.append(current.trimmingCharacters(in: .whitespaces))
        guard sawPipe else { return nil }

        // Drop empty leading/trailing bookend cells produced by outer pipes (`| a | b |`).
        if trimmed.hasPrefix("|"), cells.first?.isEmpty == true { cells.removeFirst() }
        if trimmed.hasSuffix("|"), !trimmed.hasSuffix("\\|"), cells.last?.isEmpty == true { cells.removeLast() }

        guard !cells.isEmpty else { return nil }
        return cells
    }

    /// Parses a GFM delimiter row (`|---|:---:|---:|`), forgiving single-dash cells while streaming.
    static func tableAlignments(_ raw: String, expectedColumns: Int) -> [ColumnAlignment]? {
        guard let cells = tableCells(raw), cells.count == expectedColumns else { return nil }
        var alignments: [ColumnAlignment] = []
        alignments.reserveCapacity(cells.count)

        for cell in cells {
            guard !cell.isEmpty else { return nil }
            let leftColon = cell.hasPrefix(":")
            let rightColon = cell.hasSuffix(":")
            var inner = Substring(cell)
            if leftColon { inner = inner.dropFirst() }
            if rightColon, !inner.isEmpty { inner = inner.dropLast() }
            guard !inner.isEmpty, inner.allSatisfy({ $0 == "-" }) else { return nil }

            if leftColon && rightColon {
                alignments.append(.center)
            } else if rightColon {
                alignments.append(.trailing)
            } else {
                alignments.append(.leading)
            }
        }
        return alignments
    }

    private static func normalizeRow(_ cells: [String], columnCount: Int) -> [String] {
        guard columnCount > 0 else { return [] }
        if cells.count == columnCount {
            return cells.map(balanced)
        }
        if cells.count < columnCount {
            return cells.map(balanced) + Array(repeating: "", count: columnCount - cells.count)
        }
        let head = Array(cells.prefix(columnCount - 1))
        let tail = cells.dropFirst(columnCount - 1).joined(separator: " | ")
        return (head + [tail]).map(balanced)
    }

    /// Drops a dangling "**" so one unclosed marker doesn't print literally or bold the rest.
    static func balanced(_ text: String) -> String {
        guard text.components(separatedBy: "**").count % 2 == 0, let last = text.range(of: "**", options: .backwards) else { return text }
        var fixed = text
        fixed.removeSubrange(last)
        return fixed
    }
}
