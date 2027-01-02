//! Words: stepping through them, the word card, and the Word breakdown.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use kandong_core::analysis::Segment;

use super::session::{Status, is_known};
use super::view::han;
use super::{Panel, label, vertical};
use crate::app::Change;
use crate::reading::Palette;
use crate::workspace::Term;

/// Inside the rows of the Word breakdown, left and right.
pub const ROW_PADDING: i32 = 8;

fn hsk(level: u8) -> String {
    if level >= 7 { "HSK 7–9".into() } else { format!("HSK {level}") }
}

/// Dictionary senses tidied for reading, without notes on measure words or numbered pinyin:
/// "decision (CL:個|个[ge4])" is "decision", and "as in 他日[ta1 ri4]" is "as in 他日".
pub fn clean(gloss: &str) -> String {
    thread_local!(static TIDY: Vec<(glib::Regex, &'static str)> = [
        (r"\s*\(?CL:[^);]*\)?", ""),
        (r"[^\s|\[,;()]+\|([^\s|\[,;()]+)", r"\1"),
        (r"\[[A-Za-z:]+[1-5](?:\s+[A-Za-z:]+[1-5])*\]", ""),
        (r"\s*;\s*(?=;|$)", ""),
    ]
    .into_iter()
    .filter_map(|(pattern, with)| {
        let regex = glib::Regex::new(pattern, glib::RegexCompileFlags::DEFAULT, glib::RegexMatchFlags::DEFAULT);
        Some((regex.ok().flatten()?, with))
    })
    .collect());
    let tidy = |text: String, (regex, with): &(glib::Regex, &str)| {
        regex.replace(&*text, 0, *with, glib::RegexMatchFlags::DEFAULT).map_or(text.clone(), String::from)
    };
    TIDY.with(|rules| rules.iter().fold(gloss.to_owned(), tidy)).trim().to_owned()
}

/// Pinyin with each syllable in its tone's colour.
fn pinyin(word: &Segment, size: i32) -> String {
    let palette = Palette::current();
    let syllable = |s: &kandong_core::pinyin::Syllable| {
        format!("<span foreground=\"#{:06X}\">{}</span>", palette.tone(s.tone), glib::markup_escape_text(&s.text))
    };
    let syllables: Vec<_> = word.syllables.iter().map(syllable).collect();
    format!("<span size=\"{}\" weight=\"500\">{}</span>", size * pango::SCALE * 3 / 4, syllables.join(" "))
}

impl Panel {
    pub(super) fn step(self: &Rc<Self>, by: isize) {
        let next = {
            let session = self.session.borrow();
            let segments = &session.analysis.segments;
            let words: Vec<usize> = (0..segments.len()).filter(|at| segments[*at].is_word()).collect();
            let Some(last) = words.len().checked_sub(1) else { return };
            match session.selected.and_then(|selected| words.iter().position(|word| *word == selected)) {
                Some(at) => words[at.saturating_add_signed(by).min(last)],
                // In a long text, from the Passage being read.
                None if session.is_long() => match self.part_in_sight().and_then(|part| self.first_word(part)) {
                    Some(word) => word,
                    None => words[0],
                },
                None => words[if by < 0 { last } else { 0 }],
            }
        };
        self.select(Some(next));
    }

    /// Goes to the first word of the Passage before or after.
    pub(super) fn step_passage(self: &Rc<Self>, by: isize) {
        let next = {
            let parts = self.session.borrow().parts.len();
            let parts: Vec<(usize, usize)> = (0..parts).filter_map(|part| Some((part, self.first_word(part)?))).collect();
            let selected = self.session.borrow().selected;
            let Some(part) = self.part_in_sight() else { return };
            let Some(at) = parts.iter().position(|(other, _)| *other == part) else { return };
            // Without a word, or partway through a Passage going up, the Passage itself comes first.
            let stays = selected.is_none() || by < 0 && selected != Some(parts[at].1);
            parts[if stays { at } else { at.saturating_add_signed(by).min(parts.len() - 1) }].1
        };
        self.select(Some(next));
    }

    fn first_word(&self, part: usize) -> Option<usize> {
        let session = self.session.borrow();
        session.range(Some(session.parts.get(part)?.passage.id)).find(|at| session.analysis.segments[*at].is_word())
    }

    /// The Passage being read: the selected word's, else the first one in sight.
    fn part_in_sight(&self) -> Option<usize> {
        let session = self.session.borrow();
        if let Some(part) = session.selected.and_then(|word| session.part_of(word)) {
            return Some(part);
        }
        let height = self.scroller.height() as f32;
        let is_seen = |part: &usize| {
            let rows = self.rows.borrow();
            let bounds = rows.get(*part).and_then(|row| row.bounds(&self.scroller));
            bounds.is_some_and(|bounds| bounds.y() + bounds.height() > 20.0 && bounds.y() < height - 20.0)
        };
        let has_words = |part: &usize| self.first_word(*part).is_some();
        let parts = 0..session.parts.len();
        parts.clone().filter(has_words).find(is_seen).or_else(|| parts.clone().find(has_words))
    }

    /// The Passage E explains; `None` for a text shown whole.
    pub(super) fn part_to_explain(&self) -> Option<usize> {
        self.part_in_sight()
    }

    /// Shows a word's card, or none.
    pub(super) fn select(self: &Rc<Self>, word: Option<usize>) {
        let old = std::mem::replace(&mut self.session.borrow_mut().selected, word);
        self.is_editing_term.set(false);
        self.rows.borrow().iter().for_each(|row| row.select(word));
        self.draw_foot();
        self.mark_words(old, word);
        let Some(at) = word else { return };
        let spoken =
            self.session.borrow().word().map(|word| format!("{}, {}, {}", word.text, word.pinyin(), clean(&word.gloss())));
        self.announce(&spoken.unwrap_or_default());
        // Once the card has its place, as the word may be behind it.
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(40), move || {
            let this = this.upgrade().filter(|this| this.session.borrow().selected == Some(at));
            this.into_iter().for_each(|this| this.scroll_to(at));
        });
        self.scroll_to(at);
    }

    /// Brings a word in sight, with a little of the text around it.
    fn scroll_to(&self, word: usize) {
        let rows = self.rows.borrow();
        let Some((top, height)) = rows.iter().find_map(|row| row.place_of(word, &self.reading)) else { return };
        self.bring_in_sight(top, height);
    }

    /// Scrolls no more than it takes, and shows the beginning of what is too tall.
    fn bring_in_sight(&self, top: f64, height: f64) {
        // Set even when in sight, as that stops GTK's own scrolling to what has just got the keyboard.
        let adjustment = self.scroller.vadjustment();
        let (top, bottom) = ((top - 10.0).max(0.0), top + height + 24.0);
        adjustment.set_value(adjustment.value().max(bottom - adjustment.page_size()).min(top));
    }

    /// Shows an Explanation just asked for, once it has its place; it may be below what is in sight.
    pub(super) fn scroll_to_explanation(self: &Rc<Self>, part: Option<usize>) {
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            let Some(this) = this.upgrade() else { return };
            let rows = this.rows.borrow();
            let bounds = match part {
                Some(at) => rows.get(at).and_then(|row| row.explanation_bounds(&this.reading)),
                None => this.explanation.root.compute_bounds(&this.reading),
            };
            // Room for what is still to be written.
            bounds.iter().for_each(|bounds| this.bring_in_sight(bounds.y().into(), f64::from(bounds.height()).max(160.0)));
        });
    }

    /// Shows all of a grammar pattern just opened, once it has its place.
    pub(super) fn scroll_to_pattern(self: &Rc<Self>, fold: &gtk::Expander) {
        let (this, fold) = (Rc::downgrade(self), fold.downgrade());
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            let (Some(this), Some(fold)) = (this.upgrade(), fold.upgrade()) else { return };
            let bounds = fold.compute_bounds(&this.reading);
            bounds.iter().for_each(|bounds| this.bring_in_sight(bounds.y().into(), bounds.height().into()));
        });
    }

    pub(super) fn save(self: &Rc<Self>) {
        let (word, sentence) = {
            let session = self.session.borrow();
            let (Some(at), Some(word)) = (session.selected, session.word()) else { return };
            (word.clone(), session.sentence(at))
        };
        let today = glib::DateTime::now_local().and_then(|now| now.format("%Y-%m-%d")).unwrap_or_default();
        if let Err(error) = self.app.workspace().toggle_word(&word, &sentence, &today) {
            return self.say_briefly(&format!("The word wasn’t saved: {error}"));
        }
        self.app.changed(Change::Workspace);
        let is_saved = self.saved.borrow().contains(&word.text);
        self.announce(if is_saved { "Saved to Vocabulary" } else { "Removed from Vocabulary" });
    }

    /// What the selected word means, and what can be done with it.
    pub(super) fn draw_card(self: &Rc<Self>) {
        let session = self.session.borrow();
        let Some(word) = session.word().cloned() else { return };
        let (is_long, traditional) = (session.is_long(), session.traditional);
        drop(session);
        let typeface = self.app.settings().typeface;
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).css_classes(["kandong-foot"]).build();

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name = label(&[]);
        let shown = if traditional { &word.original } else { &word.text };
        name.set_markup(&format!("{}  {}", han(shown, 30, typeface), pinyin(&word, 16)));
        head.append(&name);
        let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close (Esc)").build();
        close.add_css_class("flat");
        close.set_valign(gtk::Align::Start);
        close.update_property(&[gtk::accessible::Property::Label("Close the word")]);
        self.on_click(&close, |this| this.select(None));
        head.append(&close);
        card.append(&head);

        let seen = self.app.store.encounters().get(&word.text).copied().unwrap_or_default();
        let terms = self.app.workspace().terms().unwrap_or_default();
        let corrected = format!("<span foreground=\"#{:06X}\">context reading</span>", Palette::current().corrected());
        let others: Vec<_> = word.alternative_readings.iter().take(3).map(String::as_str).collect();
        let escape = |text: String| glib::markup_escape_text(&text).to_string();
        let facts: Vec<String> = [
            word.hsk_level.map(hsk),
            word.reading_corrected.then_some(corrected),
            (!others.is_empty()).then(|| escape(format!("also {}", others.join(", ")))),
            (seen > 0 && self.saved.borrow().contains(&word.text)).then(|| format!("seen {seen}× since saving")),
            terms.iter().find(|term| term.chinese == word.text).map(|term| escape(format!("Term: {}", term.english))),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !facts.is_empty() {
            let line = label(&["dim-label"]);
            line.set_markup(&facts.join("  ·  "));
            card.append(&line);
        }
        let limited = |text: &str, lines: i32, classes: &[&str]| {
            let label = label(classes);
            label.set_text(text);
            label.set_lines(lines);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_tooltip_text(Some(&word.definitions.join("\n")).filter(|text| !text.is_empty()).map(String::as_str));
            label
        };
        let senses = word.definitions.iter().take(4).cloned().collect::<Vec<_>>().join("; ");
        let gloss = clean(&if senses.is_empty() { word.gloss() } else { senses });
        if !gloss.is_empty() {
            card.append(&limited(&gloss, 4, &["body"]));
        }
        // An Add-on's meaning beside the built-in dictionary's; without one, it is already shown.
        if let Some(first) = word.add_on_glosses.first().filter(|_| !word.definitions.is_empty()) {
            let glosses: Vec<_> = word.add_on_glosses.iter().take(3).map(|g| g.text.as_str()).collect();
            let source = first.source.split(" (").next().unwrap_or_default();
            card.append(&limited(&format!("{source}: {}", glosses.join("; ")), 3, &["dim-label"]));
        }

        let buttons = gtk::Box::builder().spacing(8).margin_top(2).build();
        let button = |icon: &str, text: &str, tooltip: &str, act: fn(&Rc<Self>)| {
            let content = adw::ButtonContent::builder().icon_name(icon).label(text).build();
            let button = gtk::Button::builder().child(&content).tooltip_text(tooltip).build();
            self.on_click(&button, act);
            buttons.append(&button);
        };
        if self.saved.borrow().contains(&word.text) {
            button("starred-symbolic", "Saved", "Remove from Vocabulary (S)", Self::save);
        } else {
            button("non-starred-symbolic", "Save", "Save to Vocabulary, with this sentence (S)", Self::save);
        }
        button("audio-volume-high-symbolic", "Say", "Say the word (Space)", |this| this.say());
        let menu = gio::Menu::new();
        menu.append(Some("Add to Terms…"), Some("panel.term"));
        let copy = gio::MenuItem::new(Some(&format!("Copy {}", word.text)), None);
        copy.set_action_and_target_value(Some("panel.copy"), Some(&word.text.to_variant()));
        menu.append_item(&copy);
        let more =
            gtk::MenuButton::builder().icon_name("view-more-horizontal-symbolic").tooltip_text("More").menu_model(&menu).build();
        more.update_property(&[gtk::accessible::Property::Label("More")]);
        buttons.append(&more);
        let keys = if is_long { "← → words  ↑ ↓ Passages" } else { "← → words" };
        let keys = gtk::Label::builder().label(keys).hexpand(true).xalign(1.0).css_classes(["caption", "dim-label"]).build();
        buttons.append(&keys);
        card.append(&buttons);
        self.fill(&self.foot, vec![card.upcast()]);
    }

    /// Puts the fields of a Term in the card's place.
    pub(super) fn edit_term(self: &Rc<Self>) {
        let Some(word) = self.session.borrow().word().cloned() else { return };
        let terms = match self.app.workspace().terms() {
            Ok(terms) => terms,
            Err(error) => return self.say_briefly(&format!("The Terms can’t be read: {error}")),
        };
        let old = terms.into_iter().find(|term| term.chinese == word.text);
        let guess = word.definitions.first().map(|first| clean(first)).unwrap_or_default();
        let guess = guess.split(" (").next().unwrap_or_default();
        let form = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).css_classes(["kandong-foot"]).build();
        let title = gtk::Label::builder().label(format!("Always translate {} as:", word.text)).xalign(0.0).build();
        let english = gtk::Entry::builder().placeholder_text("English").activates_default(false).build();
        let note = gtk::Entry::builder().placeholder_text("Note (optional)").build();
        english.update_property(&[gtk::accessible::Property::Label(&title.text())]);
        note.update_property(&[gtk::accessible::Property::Label("Note, optional")]);
        english.set_text(old.as_ref().map_or(guess, |term| &term.english));
        note.set_text(old.as_ref().map_or("", |term| &term.note));
        let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
        let cancel = gtk::Button::with_label("Cancel");
        let save = gtk::Button::builder().label("Save Term").css_classes(["suggested-action"]).build();
        buttons.append(&cancel);
        buttons.append(&save);
        for widget in [title.upcast_ref::<gtk::Widget>(), english.upcast_ref(), note.upcast_ref(), buttons.upcast_ref()] {
            form.append(widget);
        }
        let button = save.clone();
        let check = move |english: &gtk::Entry| button.set_sensitive(!english.text().trim().is_empty());
        check(&english);
        english.connect_changed(check);
        for entry in [&english, &note] {
            let save = save.clone();
            entry.connect_activate(move |_| save.emit_clicked());
        }
        self.on_click(&cancel, |this| this.stop_editing_term());
        let (from, chinese, asked) = (english.clone(), word.text, Cell::new(false));
        self.on_click(&save, move |this| {
            let term =
                Term { chinese: chinese.clone(), english: from.text().trim().to_owned(), note: note.text().trim().to_owned() };
            if term.english.is_empty() || asked.get() {
                return;
            }
            match this.app.workspace().save_term(None, &term) {
                Ok(()) => {
                    asked.set(true);
                    this.stop_editing_term();
                    this.app.changed(Change::Workspace);
                }
                Err(error) => this.say_briefly(&format!("The Term wasn’t saved: {error}")),
            }
        });
        self.is_editing_term.set(true);
        self.fill(&self.foot, vec![form.upcast()]);
        english.grab_focus();
    }

    pub(super) fn stop_editing_term(self: &Rc<Self>) {
        self.is_editing_term.set(false);
        self.draw_foot();
    }

    /// The Word breakdown: new words, then, folded, those at or below My level. A long text's new
    /// words are folded too, so that its Passages stay the thing to read.
    pub(super) fn draw_words(self: &Rc<Self>) {
        let my_level = self.app.settings().my_level;
        let (known, new, is_long) = {
            let session = self.session.borrow();
            let is_shown = !matches!(session.status, Status::Reading | Status::ReadingPicture | Status::Message(_));
            let words = if is_shown { session.unique_words() } else { vec![] };
            let (known, new): (Vec<usize>, Vec<usize>) =
                words.into_iter().partition(|at| is_known(&session.analysis.segments[*at], my_level));
            (known, new, session.is_long())
        };
        let mut lists: Vec<gtk::Widget> = vec![];
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        if !new.is_empty() && is_long {
            let which = if known.is_empty() { "" } else { "new " };
            lists.push(self.folded(&format!("{} {which}word{}", new.len(), plural(new.len())), new));
        } else if !new.is_empty() {
            let title = gtk::Label::new(Some(if known.is_empty() { "Words" } else { "New words" }));
            title.set_xalign(0.0);
            title.set_css_classes(&["caption-heading", "dim-label"]);
            title.set_margin_bottom(4);
            title.set_margin_start(ROW_PADDING);
            title.set_accessible_role(gtk::AccessibleRole::Heading);
            lists.push(title.upcast());
            lists.push(self.word_list(&new).upcast());
        }
        if !known.is_empty() {
            let title = format!("{} known word{} (up to {})", known.len(), plural(known.len()), hsk(my_level));
            let list = self.folded(&title, known);
            list.set_margin_top(6);
            lists.push(list);
        }
        self.fill(&self.words, lists);
    }

    fn folded(self: &Rc<Self>, title: &str, words: Vec<usize>) -> gtk::Widget {
        let title = gtk::Label::builder().label(title).css_classes(["dim-label"]).build();
        let fold = gtk::Expander::builder().margin_start(ROW_PADDING).label_widget(&title).build();
        let this = Rc::downgrade(self);
        // Made when first opened: a long text has hundreds.
        fold.connect_expanded_notify(move |fold| {
            if let Some(this) = this.upgrade().filter(|_| fold.child().is_none()) {
                fold.set_child(Some(&this.word_list(&words)));
            }
        });
        fold.upcast()
    }

    fn word_list(self: &Rc<Self>, words: &[usize]) -> gtk::Box {
        let (list, session, typeface) = (vertical(2), self.session.borrow(), self.app.settings().typeface);
        for at in words.iter().copied() {
            let Some(word) = session.analysis.segments.get(at) else { continue };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let name = gtk::Label::builder().xalign(0.0).width_request(76).build();
            name.set_markup(&format!("{}\n{}", han(&word.text, 20, typeface), pinyin(word, 13)));
            row.append(&name);
            let gloss = label(&[]);
            gloss.set_selectable(false);
            gloss.set_lines(2);
            gloss.set_ellipsize(pango::EllipsizeMode::End);
            let meaning = clean(&word.gloss());
            gloss.set_text(if meaning.is_empty() { "—" } else { &meaning });
            row.append(&gloss);
            let mut spoken = vec![word.text.clone(), word.pinyin(), meaning];
            if word.reading_corrected {
                let mark = gtk::Label::builder().label("◌").tooltip_text("Context reading").css_classes(["kandong-corrected"]);
                row.append(&mark.build());
            }
            if let Some(level) = word.hsk_level.map(hsk) {
                row.append(&gtk::Label::builder().label(&level).css_classes(["caption", "dim-label", "numeric"]).build());
                spoken.push(level);
            }
            if self.saved.borrow().contains(&word.text) {
                row.append(&gtk::Image::builder().icon_name("starred-symbolic").css_classes(["kandong-saved"]).build());
                spoken.push("in your Vocabulary".into());
            }
            let button = gtk::Button::builder().child(&row).css_classes(["flat", "kandong-word"]).build();
            button.set_widget_name(&at.to_string());
            button.update_property(&[gtk::accessible::Property::Label(&spoken.join(", "))]);
            if session.selected == Some(at) {
                button.add_css_class("kandong-selected");
            }
            self.on_click(&button, move |this| {
                let word = (this.session.borrow().selected != Some(at)).then_some(at);
                this.select(word);
            });
            list.append(&button);
        }
        list
    }

    /// Marks the selected word in the lists, without drawing them again.
    fn mark_words(&self, old: Option<usize>, new: Option<usize>) {
        fn walk(widget: &gtk::Widget, old: Option<&str>, new: Option<&str>) {
            if let Some(button) = widget.downcast_ref::<gtk::Button>() {
                let name = button.widget_name();
                if Some(name.as_str()) == new {
                    button.add_css_class("kandong-selected");
                } else if Some(name.as_str()) == old {
                    button.remove_css_class("kandong-selected");
                }
                return;
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                walk(&widget, old, new);
                child = widget.next_sibling();
            }
        }
        let (old, new) = (old.map(|at| at.to_string()), new.map(|at| at.to_string()));
        walk(self.words.upcast_ref(), old.as_deref(), new.as_deref());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tidies_senses() {
        let clean = super::clean;
        assert_eq!(clean("decision (CL:個|个[ge4]); to decide"), "decision; to decide");
        assert_eq!(clean("as in 他日[ta1 ri4]"), "as in 他日");
        assert_eq!(clean("see 還|还[hai2]; CL:條|条[tiao2]"), "see 还");
        assert_eq!(clean("hot pot"), "hot pot");
    }
}
