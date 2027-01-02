//! One Passage's Reading, or a short text's, drawn in one widget: a widget per word costs about ten
//! times as much, which long text can't afford (ADR 0009).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use gtk::prelude::*;
use kandong_core::analysis::Segment;
use kandong_core::reading::{Frame, Layout};

use super::words::clean;
use crate::reading::{self, Fonts, Palette};

struct Shown {
    segments: Vec<Segment>,
    layout: Layout,
    fonts: Rc<Fonts>,
    selected: Option<usize>,
    /// The words of the grammar pattern that is open.
    pattern: HashSet<usize>,
    saved: Rc<HashSet<String>>,
}

#[derive(Clone)]
pub struct Block {
    pub area: gtk::DrawingArea,
    /// Where its segments start in the whole text's.
    pub start: usize,
    shown: Rc<RefCell<Shown>>,
}

impl Block {
    /// `set` is `segments` as they are to be set: see `reading::set_as`.
    pub fn new(
        segments: &[Segment],
        set: &[Segment],
        start: usize,
        width: i32,
        fonts: Rc<Fonts>,
        saved: Rc<HashSet<String>>,
    ) -> Self {
        let layout = Layout::new(set, f64::from(width), fonts.style, &*fonts);
        let area = gtk::DrawingArea::builder()
            .content_width(width)
            .content_height(layout.height.ceil() as i32)
            .accessible_role(gtk::AccessibleRole::Img)
            .has_tooltip(true)
            .build();
        let words: Vec<_> = segments
            .iter()
            .map(|s| if s.is_word() { format!("{} {}", s.original, s.pinyin()) } else { s.original.clone() })
            .collect();
        area.update_property(&[gtk::accessible::Property::Label(&words.join(" "))]);
        let shown = Rc::new(RefCell::new(Shown {
            segments: segments.to_vec(),
            layout,
            fonts,
            selected: None,
            pattern: HashSet::new(),
            saved,
        }));

        let this = Rc::clone(&shown);
        area.set_draw_func(move |_, cairo, _, _| {
            let shown = this.borrow();
            let palette = Palette::current();
            let Shown { segments, layout, fonts, selected, pattern, saved } = &*shown;
            reading::draw(cairo, layout, segments, fonts, palette, *selected, pattern, saved);
        });
        let this = Rc::clone(&shown);
        area.connect_query_tooltip(move |_, x, y, _, tooltip| {
            let shown = this.borrow();
            let Some(at) = shown.layout.word_at(f64::from(x), f64::from(y)) else { return false };
            let word = &shown.segments[at];
            let mut lines = vec![format!("{} {}", word.text, word.pinyin())];
            if word.reading_corrected {
                let old = word.alternative_readings.first().map_or("reading", String::as_str);
                lines.push(format!("Context reading: the AI changed the dictionary’s {old}"));
            }
            lines.extend(Some(clean(&word.gloss())).filter(|gloss| !gloss.is_empty()));
            lines.extend(shown.saved.contains(&word.text).then(|| "★ In your Vocabulary".to_owned()));
            tooltip.set_text(Some(&lines.join("\n")));
            if let Some(frame) = frame(&shown.layout, at) {
                let (x, y, width, height) = (frame.x as i32, frame.y as i32, frame.width as i32, frame.height as i32);
                tooltip.set_tip_area(&gtk::gdk::Rectangle::new(x, y, width, height));
            }
            true
        });
        Self { area, start, shown }
    }

    pub fn shows(&self, segments: &[Segment]) -> bool {
        self.shown.borrow().segments == segments
    }

    pub fn has(&self, word: usize) -> bool {
        (self.start..self.start + self.shown.borrow().segments.len()).contains(&word)
    }

    /// The word at a point, as an index into the whole text's segments.
    pub fn word_at(&self, x: f64, y: f64) -> Option<usize> {
        Some(self.start + self.shown.borrow().layout.word_at(x, y)?)
    }

    /// Where a word is, by its index in the whole text's segments.
    pub fn frame(&self, word: usize) -> Option<Frame> {
        frame(&self.shown.borrow().layout, word.checked_sub(self.start)?)
    }

    /// `word` is an index into the whole text's segments. Draws only if it has to.
    pub fn select(&self, word: Option<usize>) {
        let word = word.filter(|word| self.has(*word)).map(|word| word - self.start);
        if std::mem::replace(&mut self.shown.borrow_mut().selected, word) != word {
            self.area.queue_draw();
        }
    }

    /// `words` are indices into the whole text's segments.
    pub fn mark(&self, words: &BTreeSet<usize>) {
        let words: HashSet<usize> = words.iter().filter(|word| self.has(**word)).map(|word| word - self.start).collect();
        let is_changed = self.shown.borrow().pattern != words;
        if is_changed {
            self.shown.borrow_mut().pattern = words;
            self.area.queue_draw();
        }
    }

    pub fn set_saved(&self, saved: Rc<HashSet<String>>) {
        self.shown.borrow_mut().saved = saved;
        self.area.queue_draw();
    }
}

fn frame(layout: &Layout, word: usize) -> Option<Frame> {
    layout.items.iter().find(|item| item.segment == Some(word)).map(|item| item.frame)
}
