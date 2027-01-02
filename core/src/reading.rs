//! Where everything in the Reading goes: pinyin above each character, and Chinese and English on
//! one baseline per row. The app measures text and draws; this places it.

use std::ops::Range;

use crate::analysis::Segment;
use crate::text::{graphemes, is_newline, is_whitespace};

/// How a run of the Reading is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// Chinese characters and full-width punctuation.
    Han,
    /// Everything else: English, numbers, URLs, emoji.
    Latin,
    Pinyin,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub han_size: f64,
    pub pinyin_size: f64,
    pub word_gap: f64,
    pub row_gap: f64,
}

impl Style {
    /// A sentence or two: the Chinese is set large, it's what the user is here to read.
    pub const SHORT: Self = Self { han_size: 26.0, pinyin_size: 12.0, word_gap: 6.0, row_gap: 10.0 };
    /// Long text in Passages.
    pub const PASSAGE: Self = Self { han_size: 22.0, pinyin_size: 11.0, word_gap: 5.0, row_gap: 6.0 };

    /// English capitals stand about as tall beside the Chinese as in the Chinese font's own Latin.
    pub fn latin_size(&self) -> f64 {
        (self.han_size * 0.96).round()
    }
}

/// A hair of space between neighbouring syllables' pinyin.
const CELL_PADDING: f64 = 1.5;
/// Room around a word for its selection box.
const WORD_INSET: f64 = 2.0;
const PINYIN_GAP: f64 = 2.0;

/// Measures text in the faces the Reading is drawn with.
pub trait Measure {
    fn width(&self, text: &str, face: Face) -> f64;
    fn ascent(&self, face: Face) -> f64;
    fn descent(&self, face: Face) -> f64;
}

#[derive(Clone, Debug, PartialEq)]
enum UnitKind {
    /// An index into the segments.
    Word(usize),
    Text(String, Face),
    LineBreak,
}

/// The smallest piece of the Reading that is placed on its own.
#[derive(Clone, Debug, PartialEq)]
struct Unit {
    kind: UnitKind,
    /// No gap before it: punctuation, the name after "@", anything beside a full-width mark.
    is_attached: bool,
    /// Stays on the previous unit's line.
    stays_with_previous: bool,
}

const CLOSING: &str = "，。、！？；：,.!?;:)）」』】》〉”’…%";
const OPENING: &str = "@#（(「『【《〈“‘";
/// Marks Chinese and English share a code point for; they follow the text they touch.
const SHARED: &str = "“”‘’…—·";
/// Marks whose right half is empty, so it may hang past the margin.
const HANGING: &str = "，。、！？；：";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    None,
    Space,
    Han,
    Latin,
    FullWidthMark,
    Opening,
}

impl Edge {
    fn attaches_next(self) -> bool {
        matches!(self, Self::FullWidthMark | Self::Opening)
    }
}

enum Token {
    Run(String, Face),
    Space,
    Newline,
}

fn units(segments: &[Segment]) -> Vec<Unit> {
    let mut units = vec![];
    let mut previous = Edge::None;
    for (index, segment) in segments.iter().enumerate() {
        if segment.is_word() {
            units.push(Unit {
                kind: UnitKind::Word(index),
                is_attached: previous.attaches_next(),
                stays_with_previous: previous == Edge::Opening,
            });
            previous = Edge::Han;
            continue;
        }
        let after_word = index > 0 && segments[index - 1].is_word();
        let before_word = segments.get(index + 1).is_some_and(Segment::is_word);
        for token in tokens(&segment.original, after_word, before_word) {
            match token {
                Token::Space => previous = if previous == Edge::None { Edge::None } else { Edge::Space },
                Token::Newline => {
                    units.push(Unit { kind: UnitKind::LineBreak, is_attached: false, stays_with_previous: false });
                    previous = Edge::None;
                }
                Token::Run(text, face) => {
                    let closes = text.chars().all(|c| CLOSING.contains(c));
                    let follows = !matches!(previous, Edge::None | Edge::Space);
                    let latin_on_latin = previous == Edge::Latin && face == Face::Latin;
                    let full_width = face == Face::Han;
                    let opens = text.ends_with(|c| OPENING.contains(c));
                    units.push(Unit {
                        kind: UnitKind::Text(text, face),
                        is_attached: follows && (closes || full_width || latin_on_latin || previous.attaches_next()),
                        stays_with_previous: follows && (closes || previous == Edge::Opening),
                    });
                    previous = if opens {
                        Edge::Opening
                    } else if full_width {
                        Edge::FullWidthMark
                    } else {
                        Edge::Latin
                    };
                }
            }
        }
    }
    units
}

/// Pass-through text as runs of one face, spaces and line breaks.
fn tokens(text: &str, after_han: bool, before_han: bool) -> Vec<Token> {
    let all = graphemes(text);
    let full_width = |c: &&str| c.chars().all(|c| matches!(u32::from(c), 0x3001..=0x303F | 0xFF01..=0xFF60));
    let mut han: Vec<bool> = all.iter().map(full_width).collect();
    for at in 0..all.len() {
        if SHARED.contains(all[at]) && (if at > 0 { han[at - 1] } else { after_han }) {
            han[at] = true;
        }
    }
    for at in (0..all.len()).rev() {
        if SHARED.contains(all[at]) && han.get(at + 1).copied().unwrap_or(before_han) {
            han[at] = true;
        }
    }
    let mut tokens = vec![];
    let (mut run, mut run_face) = (String::new(), Face::Latin);
    for (c, han) in all.into_iter().zip(han) {
        let face = if han { Face::Han } else { Face::Latin };
        let blank = is_whitespace(c);
        // An opening mark starts a run of its own, so the text before it can end the line.
        let splits = face != run_face || han && (OPENING.contains(c) || run.ends_with(|c| OPENING.contains(c)));
        if (blank || splits) && !run.is_empty() {
            tokens.push(Token::Run(std::mem::take(&mut run), run_face));
        }
        if is_newline(c) {
            tokens.push(Token::Newline);
        } else if blank {
            tokens.push(Token::Space);
        } else {
            run_face = face;
            run.push_str(c);
        }
    }
    if !run.is_empty() {
        tokens.push(Token::Run(run, run_face));
    }
    tokens
}

/// Text drawn in one go.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub face: Face,
    /// The left end of its baseline.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    /// The tone, for pinyin.
    pub tone: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// One word, or one run of pass-through text.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The word, as an index into the segments; `None` for pass-through text.
    pub segment: Option<usize>,
    pub frame: Frame,
    pub runs: Vec<Run>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub frame: Frame,
    pub baseline: f64,
    /// The row's items, in `Layout::items`.
    pub items: Range<usize>,
}

/// The Reading laid out, from its top left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub items: Vec<Item>,
    pub rows: Vec<Row>,
    pub height: f64,
}

impl Layout {
    pub fn new(segments: &[Segment], width: f64, style: Style, measure: &dyn Measure) -> Self {
        let mut builder = Builder {
            segments,
            width: width.max(style.han_size * 2.0),
            style,
            measure,
            layout: Self::default(),
            row_start: 0,
            x: 0.0,
            y: 0.0,
        };
        let mut cluster = vec![];
        for unit in units(segments) {
            if unit.kind == UnitKind::LineBreak {
                builder.place(std::mem::take(&mut cluster));
                builder.break_line();
                continue;
            }
            if !unit.stays_with_previous {
                builder.place(std::mem::take(&mut cluster));
            }
            let measured = builder.measured(&unit);
            cluster.push((unit, measured));
        }
        builder.place(cluster);
        builder.break_line();
        builder.layout.height = builder.y;
        builder.layout
    }

    /// The word at a point, as an index into the segments.
    pub fn word_at(&self, x: f64, y: f64) -> Option<usize> {
        let row = self.rows.iter().find(|row| (row.frame.y..row.frame.y + row.frame.height).contains(&y))?;
        self.items[row.items.clone()].iter().find(|item| item.segment.is_some() && item.frame.contains(x, y))?.segment
    }
}

/// A unit measured but not yet placed; runs are relative to its left edge and the row's baseline.
struct Measured {
    segment: Option<usize>,
    width: f64,
    runs: Vec<Run>,
    /// Space at its right end that may hang past the margin.
    hang: f64,
}

struct Builder<'a> {
    segments: &'a [Segment],
    width: f64,
    style: Style,
    measure: &'a dyn Measure,
    layout: Layout,
    row_start: usize,
    x: f64,
    y: f64,
}

impl Builder<'_> {
    fn measured(&self, unit: &Unit) -> Measured {
        match &unit.kind {
            UnitKind::LineBreak => Measured { segment: None, width: 0.0, runs: vec![], hang: 0.0 },
            UnitKind::Text(text, face) => {
                let hangs = *face == Face::Han && text.ends_with(|c| HANGING.contains(c));
                Measured { hang: if hangs { self.style.han_size * 0.5 } else { 0.0 }, ..self.text(text, *face) }
            }
            UnitKind::Word(index) => self.word(*index),
        }
    }

    fn text(&self, text: &str, face: Face) -> Measured {
        let width = self.measure.width(text, face);
        Measured {
            segment: None,
            width,
            runs: vec![Run { text: text.to_owned(), face, x: 0.0, y: 0.0, width, tone: None }],
            hang: 0.0,
        }
    }

    fn word(&self, index: usize) -> Measured {
        let segment = &self.segments[index];
        let mut runs = vec![];
        let mut left = WORD_INSET;
        let pinyin_y = -(self.measure.ascent(Face::Han) + PINYIN_GAP + self.measure.descent(Face::Pinyin));
        let mut cell = |text: &str, pinyin: &str, tone: u8, min_width: f64| {
            let text_width = self.measure.width(text, Face::Han);
            let pinyin_width = if pinyin.is_empty() { 0.0 } else { self.measure.width(pinyin, Face::Pinyin) };
            let width = min_width.max(text_width.max(pinyin_width) + CELL_PADDING * 2.0);
            if !pinyin.is_empty() {
                let x = left + (width - pinyin_width) / 2.0;
                runs.push(Run {
                    text: pinyin.to_owned(),
                    face: Face::Pinyin,
                    x,
                    y: pinyin_y,
                    width: pinyin_width,
                    tone: Some(tone),
                });
            }
            let x = left + (width - text_width) / 2.0;
            runs.push(Run { text: text.to_owned(), face: Face::Han, x, y: 0.0, width: text_width, tone: None });
            left += width;
        };
        if segment.is_aligned() {
            // Even cells keep the characters' rhythm; only a long syllable (zhuàng) widens its own.
            for (c, syllable) in segment.text.chars().zip(&segment.syllables) {
                cell(c.encode_utf8(&mut [0; 4]), &syllable.text, syllable.tone, self.style.han_size * 1.2);
            }
        } else {
            cell(&segment.text, &segment.pinyin(), segment.syllables.first().map_or(5, |s| s.tone), 0.0);
        }
        Measured { segment: Some(index), width: left + WORD_INSET, runs, hang: 0.0 }
    }

    fn row_is_empty(&self) -> bool {
        self.row_start == self.layout.items.len()
    }

    fn gap(&self, unit: &Unit) -> f64 {
        if self.row_is_empty() || unit.is_attached { 0.0 } else { self.style.word_gap }
    }

    /// Places units that stay together, on the next line if this one hasn't room for all of them.
    fn place(&mut self, cluster: Vec<(Unit, Measured)>) {
        let (Some((first, first_box)), Some((_, last_box))) = (cluster.first(), cluster.last()) else { return };
        let inner: f64 =
            cluster[1..].iter().map(|(unit, b)| b.width + if unit.is_attached { 0.0 } else { self.style.word_gap }).sum();
        let total = first_box.width + inner - last_box.hang;
        if self.x + self.gap(first) + total > self.width && !self.row_is_empty() {
            self.break_line();
        }
        let fits = total <= self.width;
        for (unit, measured) in cluster {
            let needed = self.gap(&unit) + measured.width - measured.hang;
            if !fits && self.x + needed > self.width && !self.row_is_empty() {
                self.break_line();
            }
            match &unit.kind {
                UnitKind::Text(text, face) if measured.width - measured.hang > self.width => self.place_broken(text, *face),
                _ => self.add(measured, self.gap(&unit)),
            }
        }
    }

    /// A URL (say) longer than the line, broken wherever the line ends.
    fn place_broken(&mut self, text: &str, face: Face) {
        let mut piece = String::new();
        for c in graphemes(text) {
            if !piece.is_empty() && self.measure.width(&format!("{piece}{c}"), face) > self.width {
                self.add(self.text(&piece, face), 0.0);
                self.break_line();
                piece.clear();
            }
            piece.push_str(c);
        }
        if !piece.is_empty() {
            self.add(self.text(&piece, face), 0.0);
        }
    }

    fn add(&mut self, measured: Measured, gap: f64) {
        self.x += gap;
        let frame = Frame { x: self.x, width: measured.width, ..Frame::default() };
        self.layout.items.push(Item { segment: measured.segment, frame, runs: measured.runs });
        self.x += measured.width;
    }

    /// Ends the row, moving its items from the baseline's space into the layout's.
    fn break_line(&mut self) {
        self.x = 0.0;
        let range = self.row_start..self.layout.items.len();
        self.row_start = range.end;
        if range.is_empty() {
            return;
        }
        let m = self.measure;
        let items = &mut self.layout.items[range.clone()];
        // Rows with no Chinese words don't keep room for pinyin.
        let has_words = items.iter().any(|i| i.segment.is_some());
        let pinyin = if has_words { m.ascent(Face::Pinyin) + m.descent(Face::Pinyin) + PINYIN_GAP } else { 0.0 };
        let ascent = m.ascent(Face::Han).max(m.ascent(Face::Latin));
        let descent = m.descent(Face::Han).max(m.descent(Face::Latin));
        let top = if self.layout.rows.is_empty() { 0.0 } else { self.y + self.style.row_gap };
        let baseline = (top + WORD_INSET + pinyin + ascent).round();
        let bottom = baseline + descent + WORD_INSET;
        for item in items {
            item.frame.y = top;
            item.frame.height = bottom - top;
            for run in &mut item.runs {
                run.x += item.frame.x;
                run.y += baseline;
            }
        }
        let frame = Frame { x: 0.0, y: top, width: self.width, height: bottom - top };
        self.layout.rows.push(Row { frame, baseline, items: range });
        self.y = bottom;
    }
}
