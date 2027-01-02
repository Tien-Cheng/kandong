//! Measuring and drawing the Reading with DirectWrite and Direct2D.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use kandong_core::analysis::Segment;
use kandong_core::reading::{Face, Layout, Measure, Style};
use windows_canvas::{ColorF, DrawingSession, Rect, Result, RoundedRect, Vector2};
use windows_text::{FontCollection, FontWeight, TextFormat, TextLayout, WordWrapping};

const ROOM: f32 = 100_000.0;
pub const KAI: &str = "LXGW WenKai Lite";
pub const INTERFACE: &str = "Segoe UI Variable Text";

/// Colours that follow light and dark, as on the Mac: pinyin keeps 4.5:1 against the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
}

impl Palette {
    fn pick(self, light: u32, dark: u32) -> u32 {
        if self.dark { dark } else { light }
    }

    pub fn tone(self, tone: u8) -> u32 {
        match tone {
            1 => self.pick(0xD0312D, 0xFF6961),
            2 => self.pick(0x1F7F3A, 0x4CD472),
            3 => self.pick(0x2160C8, 0x6EA8FF),
            4 => self.pick(0x8340BF, 0xC792FF),
            _ => self.pick(0x737373, 0xA3A3A3),
        }
    }

    pub fn sheet(self) -> u32 {
        self.pick(0xFCFBF8, 0x1C1C1E)
    }

    pub fn text(self) -> u32 {
        self.pick(0x1B1B1B, 0xF5F5F5)
    }

    pub fn secondary(self) -> u32 {
        self.pick(0x5F5F5F, 0xB0B0B0)
    }

    pub fn line(self) -> u32 {
        self.pick(0xE3E1DC, 0x38383A)
    }

    fn selected(self) -> u32 {
        self.pick(0xD9E6FB, 0x2C4468)
    }

    fn saved(self) -> u32 {
        self.pick(0xB08400, 0xF2C94C)
    }
}

pub fn color(hex: u32) -> ColorF {
    ColorF::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

struct Line {
    layout: TextLayout,
    width: f64,
    baseline: f64,
}

/// The fonts of one style, with their shaped text kept: the same few hundred syllables and characters
/// come back in every text.
pub struct Fonts {
    style: Style,
    han: TextFormat,
    latin: TextFormat,
    pinyin: TextFormat,
    lines: RefCell<HashMap<(Face, String), Rc<Line>>>,
}

impl Fonts {
    /// `kai` is the bundled typeface; without it the Chinese is set in YaHei.
    pub fn new(style: Style, kai: Option<&FontCollection>) -> Self {
        let format = |family: &str, size: f64| {
            TextFormat::new(family, size as f32).with_word_wrapping(WordWrapping::NoWrap).with_locale("zh-CN")
        };
        let han = match kai {
            Some(fonts) => format(KAI, style.han_size).with_collection(fonts),
            None => format("Microsoft YaHei UI", style.han_size),
        };
        Self {
            style,
            han,
            latin: format(INTERFACE, style.latin_size()),
            pinyin: format(INTERFACE, style.pinyin_size).with_weight(FontWeight(500)),
            lines: RefCell::default(),
        }
    }

    fn line(&self, text: &str, face: Face) -> Rc<Line> {
        let mut lines = self.lines.borrow_mut();
        if lines.len() > 8_000 {
            lines.clear();
        }
        let line = lines.entry((face, text.to_owned())).or_insert_with(|| {
            let format = match face {
                Face::Han => &self.han,
                Face::Latin => &self.latin,
                Face::Pinyin => &self.pinyin,
            };
            let layout = TextLayout::new(text, format, ROOM, ROOM);
            let width = f64::from(layout.metrics().width_including_trailing_whitespace);
            let baseline = layout.line_metrics().first().map_or(0.0, |line| f64::from(line.baseline));
            Rc::new(Line { layout, width, baseline })
        });
        Rc::clone(line)
    }

    fn size(&self, face: Face) -> f64 {
        match face {
            Face::Han => self.style.han_size,
            Face::Latin => self.style.latin_size(),
            Face::Pinyin => self.style.pinyin_size,
        }
    }
}

impl Measure for Fonts {
    fn width(&self, text: &str, face: Face) -> f64 {
        self.line(text, face).width
    }

    // Segoe's own are looser than San Francisco's; the rows should be as close as on the Mac.
    fn ascent(&self, face: Face) -> f64 {
        self.size(face) * if face == Face::Han { 0.93 } else { 0.95 }
    }

    fn descent(&self, face: Face) -> f64 {
        self.size(face) * if face == Face::Han { 0.26 } else { 0.24 }
    }
}

/// The height of a paragraph of the interface's text.
pub fn paragraph_height(text: &str, size: f64, width: f64) -> f64 {
    let format = TextFormat::new(INTERFACE, size as f32);
    f64::from(TextLayout::new(text, &format, width.max(1.0) as f32, ROOM).metrics().height)
}

/// Draws the Reading with its top left at (0, 0).
pub fn draw(
    session: &DrawingSession<'_>,
    layout: &Layout,
    segments: &[Segment],
    fonts: &Fonts,
    palette: Palette,
    selected: Option<usize>,
    saved: &HashSet<String>,
) -> Result<()> {
    let mut brushes = HashMap::new();
    for hex in [palette.text(), palette.selected(), palette.saved()].into_iter().chain((1..=5).map(|tone| palette.tone(tone))) {
        brushes.insert(hex, session.create_solid_brush(color(hex))?);
    }
    for item in &layout.items {
        let frame = Rect::from_xywh(item.frame.x as f32, item.frame.y as f32, item.frame.width as f32, item.frame.height as f32);
        if item.segment.is_some() && item.segment == selected {
            session.fill_rounded_rect(&RoundedRect::uniform(frame, 5.0), &brushes[&palette.selected()]);
        }
        if item.segment.is_some_and(|index| saved.contains(&segments[index].text)) {
            let y = frame.bottom - 1.5;
            session.draw_line(
                Vector2::new(frame.left + 4.0, y),
                Vector2::new(frame.right - 4.0, y),
                &brushes[&palette.saved()],
                1.5,
            );
        }
        for run in &item.runs {
            let line = fonts.line(&run.text, run.face);
            let color = run.tone.map_or(palette.text(), |tone| palette.tone(tone));
            let brush = brushes.get(&color).unwrap_or(&brushes[&palette.tone(5)]);
            session.draw_text_layout(Vector2::new(run.x as f32, (run.y - line.baseline) as f32), &line.layout, brush);
        }
    }
    Ok(())
}
