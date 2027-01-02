//! Measuring and drawing the Reading with Pango and Cairo.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use kandong_core::analysis::Segment;
use kandong_core::reading::{Face, Layout, Measure, Style};
use pango::prelude::*;

const KAI: &str = "LXGW WenKai Lite";

/// Colours that follow light and dark, as on the Mac: pinyin keeps 4.5:1 against the sheet.
#[derive(Clone, Copy)]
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

    fn text(self) -> u32 {
        self.pick(0x1B1B1B, 0xF5F5F5)
    }

    fn selected(self) -> u32 {
        self.pick(0xD9E6FB, 0x2C4468)
    }

    fn saved(self) -> u32 {
        self.pick(0xB08400, 0xF2C94C)
    }
}

/// The fonts of one style, with the widths already measured kept.
pub struct Fonts {
    style: Style,
    context: pango::Context,
    widths: RefCell<HashMap<(Face, String), f64>>,
}

impl Fonts {
    /// `context` is a widget's, so text is drawn the way the desktop is set to draw it.
    pub fn new(style: Style, context: pango::Context) -> Self {
        Self { style, context, widths: RefCell::default() }
    }

    fn size(&self, face: Face) -> f64 {
        match face {
            Face::Han => self.style.han_size,
            Face::Latin => self.style.latin_size(),
            Face::Pinyin => self.style.pinyin_size,
        }
    }

    fn line(&self, text: &str, face: Face) -> pango::Layout {
        let mut font = pango::FontDescription::new();
        // Without the bundled typeface, or for a character it lacks, fontconfig finds another.
        font.set_family(if face == Face::Han { "LXGW WenKai Lite, Noto Sans CJK SC, sans-serif" } else { "sans-serif" });
        font.set_absolute_size(self.size(face) * f64::from(pango::SCALE));
        if face == Face::Pinyin {
            font.set_weight(pango::Weight::Medium);
        }
        let line = pango::Layout::new(&self.context);
        line.set_font_description(Some(&font));
        line.set_text(text);
        line
    }
}

impl Measure for Fonts {
    fn width(&self, text: &str, face: Face) -> f64 {
        let key = (face, text.to_owned());
        let measure = || f64::from(self.line(text, face).size().0) / f64::from(pango::SCALE);
        *self.widths.borrow_mut().entry(key).or_insert_with(measure)
    }

    // Set rather than asked of the font, so rows are as close as on the Mac whatever the desktop's font.
    fn ascent(&self, face: Face) -> f64 {
        self.size(face) * if face == Face::Han { 0.93 } else { 0.95 }
    }

    fn descent(&self, face: Face) -> f64 {
        self.size(face) * if face == Face::Han { 0.26 } else { 0.24 }
    }
}

/// Makes the bundled typeface available to this process only.
pub fn load_typeface(path: &std::path::Path) {
    let map = pangocairo::FontMap::default();
    if map.list_families().iter().all(|f| f.name() != KAI)
        && let Err(error) = map.add_font_file(path)
    {
        eprintln!("Using the system's Chinese font: {error}");
    }
}

/// Draws the Reading with its top left at (0, 0). `selected` is an index into `segments`.
pub fn draw(
    cairo: &gtk::cairo::Context,
    layout: &Layout,
    segments: &[Segment],
    fonts: &Fonts,
    palette: Palette,
    selected: Option<usize>,
    saved: &HashSet<String>,
) {
    let paint = |hex: u32| {
        let part = |shift: u32| f64::from((hex >> shift) as u8) / 255.0;
        cairo.set_source_rgb(part(16), part(8), part(0));
    };
    for item in &layout.items {
        let frame = item.frame;
        if item.segment.is_some() && item.segment == selected {
            paint(palette.selected());
            cairo.rectangle(frame.x, frame.y, frame.width, frame.height);
            _ = cairo.fill();
        }
        if item.segment.is_some_and(|index| saved.contains(&segments[index].text)) {
            paint(palette.saved());
            cairo.rectangle(frame.x + 4.0, frame.y + frame.height - 2.0, frame.width - 8.0, 1.5);
            _ = cairo.fill();
        }
        for run in &item.runs {
            let line = fonts.line(&run.text, run.face);
            paint(run.tone.map_or(palette.text(), |tone| palette.tone(tone)));
            cairo.move_to(run.x, run.y - f64::from(line.baseline()) / f64::from(pango::SCALE));
            pangocairo::functions::show_layout(cairo, &line);
        }
    }
}
