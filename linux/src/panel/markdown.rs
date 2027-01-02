//! An Explanation's Markdown as widgets: headings, bullets, tables and inline marks, forgiving the
//! sloppy syntax models sometimes stream ("-**word**", an unclosed "**").

use std::cell::RefCell;

use gtk::glib;
use gtk::prelude::*;
use kandong_core::text::is_han;

use super::label;
use crate::reading::{LANGUAGE, family};
use crate::settings::Typeface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Block {
    Blank,
    Rule,
    Heading(String),
    Bullet(usize, String),
    Paragraph(String),
    /// The first row is the header.
    Table(Vec<Align>, Vec<Vec<String>>),
}

fn parse(markdown: &str) -> Vec<Block> {
    // The fence some models wrap the whole in would show all of it as it is.
    let lines: Vec<&str> = markdown.lines().filter(|line| !line.trim_start().starts_with("```")).collect();
    let mut blocks = vec![];
    let mut at = 0;
    while at < lines.len() {
        if let Some(header) = cells(lines[at])
            && let Some(alignments) = lines.get(at + 1).and_then(|line| alignments(line, header.len()))
        {
            let columns = header.len();
            let rows: Vec<_> = lines[at + 2..]
                .iter()
                .take_while(|line| !line.trim_start().starts_with('#'))
                .map_while(|line| cells(line))
                .collect();
            at += 2 + rows.len();
            let rows = std::iter::once(header).chain(rows).map(|row| fitted(row, columns)).collect();
            blocks.push(Block::Table(alignments, rows));
            continue;
        }
        blocks.push(block(lines[at]));
        at += 1;
    }
    blocks
}

fn block(raw: &str) -> Block {
    let line = raw.trim();
    if line.is_empty() {
        return Block::Blank;
    }
    if line.len() >= 3 && ['-', '*', '_'].iter().any(|mark| line.chars().all(|c| c == *mark)) {
        return Block::Rule;
    }
    if line.starts_with('#') {
        return Block::Heading(balanced(line.trim_start_matches('#').trim()));
    }
    let level = raw.chars().take_while(|c| [' ', '\t'].contains(c)).count() / 2;
    let marked = ["- ", "* ", "+ ", "•"].iter().find_map(|marker| line.strip_prefix(marker));
    // "-**word**: …" is a bullet missing its space; "-5" and "--" aren't.
    let unspaced = line.strip_prefix('-').filter(|rest| rest.starts_with(|c: char| c != '-' && !c.is_numeric()));
    match marked.or(unspaced) {
        Some(text) => Block::Bullet(level, balanced(text.trim())),
        None => Block::Paragraph(balanced(line)),
    }
}

/// A table row's cells, minding `\|` and code; `None` if the line has no | of its own.
fn cells(raw: &str) -> Option<Vec<String>> {
    let line = raw.trim();
    let (mut cells, mut cell) = (vec![], String::new());
    let (mut in_code, mut escaped) = (false, false);
    for c in line.chars() {
        match c {
            '|' if escaped => {
                cell.pop();
                cell.push('|');
            }
            '|' if !in_code => cells.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
        in_code ^= c == '`';
        escaped = c == '\\' && !in_code;
    }
    if cells.is_empty() {
        return None;
    }
    cells.push(cell);
    let mut cells: Vec<String> = cells.iter().map(|cell| cell.trim().to_owned()).collect();
    // The outer pipes, and a row still being written, leave empty ones at the ends.
    if line.starts_with('|') {
        cells.remove(0);
    }
    if cells.last().is_some_and(String::is_empty) {
        cells.pop();
    }
    (!cells.is_empty()).then_some(cells)
}

/// The line under a table's header, such as `|---|:-:|--:|`.
fn alignments(line: &str, columns: usize) -> Option<Vec<Align>> {
    let cells = cells(line).filter(|cells| cells.len() == columns)?;
    let align = |cell: &String| {
        let dashes = cell.strip_prefix(':').unwrap_or(cell);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        let is_rule = !dashes.is_empty() && dashes.chars().all(|c| c == '-');
        is_rule.then_some(match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::End,
            _ => Align::Start,
        })
    };
    cells.iter().map(align).collect()
}

/// A row with as many cells as the header; what's over goes in the last.
fn fitted(mut row: Vec<String>, columns: usize) -> Vec<String> {
    if row.len() > columns {
        let last = row.split_off(columns - 1).join(" | ");
        row.push(last);
    }
    row.resize(columns, String::new());
    row.iter().map(|cell| balanced(cell)).collect()
}

/// Drops a "**" that has no partner, so it doesn't show, or make the rest bold.
fn balanced(text: &str) -> String {
    match text.rfind("**") {
        Some(last) if text.matches("**").count() % 2 == 1 => format!("{}{}", &text[..last], &text[last + 2..]),
        _ => text.to_owned(),
    }
}

/// Bold, italics, code and links as Pango markup, with the Chinese a little larger than the English
/// around it, in the user's typeface, so that its strokes stay clear.
fn inline(text: &str, strong: bool, typeface: Typeface) -> String {
    let (mut markup, mut plain) = (String::new(), String::new());
    let (mut bold, mut italic) = (false, false);
    let (mut rest, mut before) = (text, None);
    loop {
        let code = rest.strip_prefix('`').and_then(|rest| rest.split_once('`'));
        let link = rest.strip_prefix('[').and_then(|rest| rest.split_once("](http")).filter(|(name, _)| !name.contains(['[', ']']));
        let link = link.and_then(|(name, rest)| Some((name, rest.split_once(')')?.1)));
        let after = rest.strip_prefix('*').and_then(|rest| rest.chars().next());
        let is_mark = rest.is_empty() || code.is_some() || rest.starts_with("**") || {
            // One * is a mark beside a word, and only if it has a partner: "2 * 3" isn't emphasis.
            let closes = italic && before.is_some_and(|c: char| !c.is_whitespace());
            let opens = !italic && after.is_some_and(|c| !c.is_whitespace()) && rest[1..].contains('*');
            rest.starts_with('*') && (closes || opens)
        };
        if is_mark {
            markup += &styled(&std::mem::take(&mut plain), strong || bold, italic, typeface);
        }
        if rest.is_empty() {
            return markup;
        } else if let Some((code, after)) = code {
            markup += &format!("<tt>{}</tt>", styled(code, strong || bold, italic, typeface));
            rest = after;
        } else if let Some((name, after)) = link {
            plain += name;
            rest = after;
        } else if let (true, Some(after)) = (is_mark, rest.strip_prefix("**")) {
            bold = !bold;
            rest = after;
        } else if is_mark {
            italic = !italic;
            rest = &rest[1..];
        } else {
            let escaped = rest.strip_prefix('\\').filter(|rest| rest.starts_with(|c: char| c.is_ascii_punctuation()));
            let from = escaped.unwrap_or(rest);
            let c = from.chars().next().unwrap_or_default();
            plain.push(c);
            before = Some(c);
            rest = &from[c.len_utf8()..];
        }
    }
}

fn styled(text: &str, strong: bool, italic: bool, typeface: Typeface) -> String {
    let mut markup = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let end = rest.find(|c| is_han(c) != is_han(first)).unwrap_or(rest.len());
        let run = glib::markup_escape_text(&rest[..end]);
        if is_han(first) {
            // The bundled typeface has one weight, so emphasis falls to the desktop's own.
            let family = family(if strong { Typeface::System } else { typeface });
            markup += &format!("<span font_family=\"{family}\" size=\"115%\" lang=\"{LANGUAGE}\">{run}</span>");
        } else {
            markup += &run;
        }
        rest = &rest[end..];
    }
    if strong && !markup.is_empty() {
        markup = format!("<b>{markup}</b>");
    }
    if italic && !markup.is_empty() {
        markup = format!("<i>{markup}</i>");
    }
    markup
}

/// Shows Markdown that is still growing: what hasn't changed stays as it is, and stays selected.
pub struct Markdown {
    pub root: gtk::Box,
    shown: RefCell<Vec<(Block, gtk::Widget)>>,
}

impl Markdown {
    pub fn new() -> Self {
        Self { root: gtk::Box::new(gtk::Orientation::Vertical, 4), shown: RefCell::default() }
    }

    pub fn set(&self, text: &str, typeface: Typeface) {
        let blocks = parse(text);
        let mut shown = self.shown.borrow_mut();
        let same = shown.iter().zip(&blocks).take_while(|((old, _), new)| old == *new).count();
        shown.drain(same..).for_each(|(_, widget)| self.root.remove(&widget));
        for block in blocks.into_iter().skip(same) {
            let widget = draw(&block, typeface);
            self.root.append(&widget);
            shown.push((block, widget));
        }
    }
}

fn text(markup: &str) -> gtk::Label {
    let label = label(&[]);
    label.set_markup(markup);
    label
}

fn draw(block: &Block, typeface: Typeface) -> gtk::Widget {
    match block {
        Block::Blank => gtk::Box::builder().height_request(2).build().upcast(),
        Block::Rule => gtk::Separator::builder().margin_top(6).margin_bottom(6).build().upcast(),
        Block::Heading(title) => {
            let label = text(&inline(title, true, typeface));
            label.add_css_class("heading");
            label.set_margin_top(4);
            label.upcast()
        }
        Block::Paragraph(paragraph) => text(&inline(paragraph, false, typeface)).upcast(),
        Block::Bullet(level, item) => {
            let row = gtk::Box::builder().spacing(8).margin_start(*level as i32 * 14).build();
            row.append(&gtk::Label::builder().label("•").valign(gtk::Align::Start).build());
            row.append(&text(&inline(item, false, typeface)));
            row.upcast()
        }
        Block::Table(alignments, rows) => table(alignments, rows, typeface).upcast(),
    }
}

fn table(alignments: &[Align], rows: &[Vec<String>], typeface: Typeface) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(16).margin_top(4).margin_bottom(4).css_classes(["kandong-table"]).build();
    let columns = alignments.len() as i32;
    for (at, row) in rows.iter().enumerate() {
        if at > 0 {
            let line = gtk::Separator::new(gtk::Orientation::Horizontal);
            line.set_opacity(if at == 1 { 1.0 } else { 0.5 });
            grid.attach(&line, 0, at as i32 * 2 - 1, columns, 1);
        }
        for (column, (cell, align)) in row.iter().zip(alignments).enumerate() {
            let (xalign, justify) = match align {
                Align::Start => (0.0, gtk::Justification::Left),
                Align::Center => (0.5, gtk::Justification::Center),
                Align::End => (1.0, gtk::Justification::Right),
            };
            let label = text(&inline(cell, at == 0, typeface));
            // As wide as its words want, where the other labels take the width they are given.
            label.set_max_width_chars(-1);
            label.set_hexpand(column + 1 == alignments.len());
            label.set_valign(gtk::Align::Start);
            (label.set_xalign(xalign), label.set_justify(justify));
            (label.set_margin_top(5), label.set_margin_bottom(5));
            grid.attach(&label, column as i32, at as i32 * 2, 1, 1);
        }
    }
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_models_write() {
        let text = "## **Structure**\n-**还**: yet\n  * two\n-5 degrees\n\n---\n1. **bold";
        let expected = [
            Block::Heading("**Structure**".into()),
            Block::Bullet(0, "**还**: yet".into()),
            Block::Bullet(1, "two".into()),
            Block::Paragraph("-5 degrees".into()),
            Block::Blank,
            Block::Rule,
            Block::Paragraph("1. bold".into()),
        ];
        assert_eq!(parse(text), expected);
        // The whole wrapped in a fence.
        assert_eq!(parse("```markdown\n# A\n```"), [Block::Heading("A".into())]);
    }

    #[test]
    fn parses_tables() {
        let row = |cells: &[&str]| cells.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
        let text = "| Word | Use |\n|:--|--:|\n| 还 | `a|b` \\| c |\n| 没 |\n| x | y | z |\nafter";
        let rows = vec![row(&["Word", "Use"]), row(&["还", "`a|b` | c"]), row(&["没", ""]), row(&["x", "y | z"])];
        assert_eq!(
            parse(text),
            [Block::Table(vec![Align::Start, Align::End], rows), Block::Paragraph("after".into())]
        );
        // While it is still coming in, and a line that only has a | in it.
        assert_eq!(parse("| a | b |\n|--"), [Block::Paragraph("| a | b |".into()), Block::Paragraph("|--".into())]);
        assert_eq!(parse("a | b"), [Block::Paragraph("a | b".into())]);
    }

    #[test]
    fn marks_inline() {
        let markup = |text| inline(text, false, Typeface::System);
        assert_eq!(markup("**a** <b> & *more*, 2 * 3"), "<b>a</b> &lt;b&gt; &amp; <i>more</i>, 2 * 3");
        assert_eq!(markup("`hái *` [site](https://a.b/c) \\*x"), "<tt>hái *</tt> site *x");
        assert_eq!(markup("2*3"), "2*3");
        assert_eq!(markup("*a **b***"), "<i>a </i><i><b>b</b></i>");
        assert!(markup("吃a").starts_with("<span") && markup("吃a").ends_with("吃</span>a"));
        for odd in ["*", "**", "`", "[a](http", "\\", "***", "a*"] {
            assert!(pango::parse_markup(&markup(odd), '\0').is_ok(), "{odd}");
        }
    }
}
