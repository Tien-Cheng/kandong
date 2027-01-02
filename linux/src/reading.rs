//! Measuring and drawing the Reading with Pango and Cairo.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use kandong_core::analysis::Segment;
use kandong_core::pinyin::Syllable;
use kandong_core::reading::{Face, Layout, Measure, Style};
use pango::prelude::*;

use crate::settings::Typeface;

const KAI: &str = "LXGW WenKai Lite";
/// So that a font with several countries' shapes of a character draws China's.
pub const LANGUAGE: &str = "zh-cn";

/// Without the bundled typeface, or for a character it lacks, fontconfig finds another.
pub fn family(typeface: Typeface) -> &'static str {
    match typeface {
        Typeface::Kai => "LXGW WenKai Lite, Noto Sans CJK SC, sans-serif",
        Typeface::System => "sans-serif",
    }
}

/// Colours that follow light and dark, as on the Mac: pinyin keeps 4.5:1 against the sheet.
/// With more contrast, darker (or lighter) still.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
}

impl Palette {
    /// As the desktop is set now.
    pub fn current() -> Self {
        Self { dark: adw::StyleManager::default().is_dark() }
    }

    fn pick(self, light: u32, dark: u32, light_contrast: u32, dark_contrast: u32) -> u32 {
        match (self.dark, adw::StyleManager::default().is_high_contrast()) {
            (false, false) => light,
            (true, false) => dark,
            (false, true) => light_contrast,
            (true, true) => dark_contrast,
        }
    }

    pub fn tone(self, tone: u8) -> u32 {
        match tone {
            1 => self.pick(0xD0312D, 0xFF6961, 0xA51D1A, 0xFF9690),
            2 => self.pick(0x1F7F3A, 0x4CD472, 0x135E28, 0x7EE69A),
            3 => self.pick(0x2160C8, 0x6EA8FF, 0x16459A, 0xA1C6FF),
            4 => self.pick(0x8340BF, 0xC792FF, 0x62268F, 0xDDB8FF),
            _ => self.pick(0x737373, 0xA3A3A3, 0x545454, 0xC8C8C8),
        }
    }

    /// The solid sheet the Reading sits on, which the other colours are chosen for.
    pub fn sheet(self) -> u32 {
        self.pick(0xFCFBF8, 0x1C1C1E, 0xFFFFFF, 0x000000)
    }

    fn text(self) -> u32 {
        self.pick(0x1B1B1B, 0xF5F5F5, 0x000000, 0xFFFFFF)
    }

    /// The selected word's box and its outline.
    fn selected(self) -> (u32, u32) {
        (self.pick(0xDFE9F8, 0x243247, 0xCFE0F8, 0x1D3B66), self.pick(0x5B8FE0, 0x5C93E6, 0x16459A, 0xA1C6FF))
    }

    /// The words of the grammar pattern being read about.
    fn pattern(self) -> u32 {
        self.pick(0xFFF1C9, 0x4A3C12, 0xFFE9A8, 0x5C4800)
    }

    /// A word in the Vocabulary.
    pub fn saved(self) -> u32 {
        self.pick(0xB08400, 0xF2C94C, 0x7A5C00, 0xFFDB70)
    }

    /// A reading the AI changed for this context, and what went wrong.
    pub fn corrected(self) -> u32 {
        self.pick(0xB35900, 0xFFA94D, 0x8A4400, 0xFFC27F)
    }
}

/// The fonts of one style and typeface, with the widths already measured kept.
pub struct Fonts {
    pub style: Style,
    typeface: Typeface,
    context: pango::Context,
    widths: RefCell<HashMap<(Face, String), f64>>,
}

impl Fonts {
    /// `context` is a widget's, so text is drawn the way the desktop is set to draw it.
    pub fn new(style: Style, typeface: Typeface, context: pango::Context) -> Self {
        Self { style, typeface, context, widths: RefCell::default() }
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
        font.set_family(if face == Face::Han { family(self.typeface) } else { "sans-serif" });
        font.set_absolute_size(self.size(face) * f64::from(pango::SCALE));
        if face == Face::Pinyin {
            font.set_weight(pango::Weight::Medium);
        }
        let line = pango::Layout::new(&self.context);
        line.set_font_description(Some(&font));
        line.set_text(text);
        if face == Face::Han {
            let attributes = pango::AttrList::new();
            attributes.insert(pango::AttrLanguage::new(&pango::Language::from_string(LANGUAGE)));
            line.set_attributes(Some(&attributes));
        }
        line
    }
}

impl Measure for Fonts {
    fn width(&self, text: &str, face: Face) -> f64 {
        let key = (face, text.to_owned());
        let measure = || f64::from(self.line(text, face).size().0) / f64::from(pango::SCALE);
        let mut widths = self.widths.borrow_mut();
        // Enough for several long texts, without keeping every word ever shown.
        if widths.len() > 8_000 {
            widths.clear();
        }
        *widths.entry(key).or_insert_with(measure)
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

/// The segments as they are to be set: in the characters they were written in if `traditional`, and
/// without pinyin where `is_plain`. For `Layout` only, which sets each segment's `text`.
pub fn set_as(segments: &[Segment], traditional: bool, is_plain: impl Fn(&Segment) -> bool) -> Vec<Segment> {
    let set = |segment: &Segment| {
        let mut segment = segment.clone();
        if !segment.is_word() {
            return segment;
        }
        if is_plain(&segment) {
            // Still one for each character, so the characters keep their rhythm.
            let silent = Syllable { text: String::new(), tone: 5 };
            segment.syllables = vec![silent; segment.text.chars().count()];
        }
        if traditional {
            segment.text = segment.original.clone();
        }
        segment
    };
    segments.iter().map(set).collect()
}

/// Draws the Reading with its top left at (0, 0). `selected` and `pattern` are indices into `segments`.
#[expect(clippy::too_many_arguments)]
pub fn draw(
    cairo: &gtk::cairo::Context,
    layout: &Layout,
    segments: &[Segment],
    fonts: &Fonts,
    palette: Palette,
    selected: Option<usize>,
    pattern: &HashSet<usize>,
    saved: &HashSet<String>,
) {
    let paint = |hex: u32| {
        let part = |shift: u32| f64::from((hex >> shift) as u8) / 255.0;
        cairo.set_source_rgb(part(16), part(8), part(0));
    };
    for item in &layout.items {
        let frame = item.frame;
        if item.segment.is_some_and(|index| pattern.contains(&index)) {
            rounded(cairo, frame.x, frame.y, frame.width, frame.height, 5.5);
            paint(palette.pattern());
            _ = cairo.fill();
        }
        if item.segment.is_some() && item.segment == selected {
            let (fill, outline) = palette.selected();
            // Inside the frame, so the outline isn't cut off at the edge.
            rounded(cairo, frame.x + 0.75, frame.y + 0.75, frame.width - 1.5, frame.height - 1.5, 5.5);
            paint(fill);
            _ = cairo.fill_preserve();
            paint(outline);
            cairo.set_line_width(1.5);
            _ = cairo.stroke();
        }
        if item.segment.is_some_and(|index| saved.contains(&segments[index].text)) {
            paint(palette.saved());
            rounded(cairo, frame.x + 4.0, frame.y + frame.height - 2.5, frame.width - 8.0, 2.5, 1.25);
            _ = cairo.fill();
        }
        for run in &item.runs {
            let line = fonts.line(&run.text, run.face);
            paint(run.tone.map_or(palette.text(), |tone| palette.tone(tone)));
            cairo.move_to(run.x, run.y - f64::from(line.baseline()) / f64::from(pango::SCALE));
            pangocairo::functions::show_layout(cairo, &line);
            if run.face == Face::Pinyin && item.segment.is_some_and(|index| segments[index].reading_corrected) {
                // Dots under a context reading, so it shows without relying on colour.
                paint(palette.corrected());
                let y = run.y + fonts.descent(Face::Pinyin) + 1.0;
                let mut x = run.x + 2.0;
                while x <= run.x + run.width - 1.0 {
                    cairo.arc(x, y, 0.7, 0.0, std::f64::consts::TAU);
                    _ = cairo.fill();
                    x += 3.0;
                }
            }
        }
    }
}

fn rounded(cairo: &gtk::cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cairo.new_sub_path();
    cairo.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cairo.arc(x + width - radius, y + height - radius, radius, 0.0, FRAC_PI_2);
    cairo.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    cairo.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    cairo.close_path();
}
