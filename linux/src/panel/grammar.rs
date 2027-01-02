//! The grammar patterns in the text. Opening one marks its words in the Reading and says why it is there.

use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use kandong_core::grammar::Found;

use super::session::{Session, Status};
use super::view::han;
use super::words::ROW_PADDING;
use super::{Panel, label, vertical};
use crate::reading::{LANGUAGE, family};
use crate::settings::Typeface;

/// The clauses a pattern is in, with its words in bold.
fn quoted(session: &Session, place: Range<usize>, words: &BTreeSet<usize>, typeface: Typeface) -> String {
    let said = |at: usize| {
        let segment = &session.analysis.segments[at];
        let text = glib::markup_escape_text(if session.traditional { &segment.original } else { &segment.text });
        if words.contains(&at) { format!("<b>{text}</b>") } else { text.to_string() }
    };
    let (size, text) = (17 * pango::SCALE * 3 / 4, place.map(said).collect::<String>());
    format!("<span font_family=\"{}\" size=\"{size}\" lang=\"{}\">{}</span>", family(typeface), LANGUAGE, text.trim())
}

impl Panel {
    pub(super) fn draw_grammar(self: &Rc<Self>) {
        let grammar = self.app.grammar();
        let mut session = self.session.borrow_mut();
        let is_shown = !matches!(session.status, Status::Reading | Status::ReadingPicture | Status::Message(_));
        let found = if is_shown { grammar.find(&session.analysis) } else { vec![] };
        // The words may have moved, or the pattern gone.
        let open = session.pattern.take().map(|(name, _)| name);
        let open = found.iter().find(|found| Some(&found.pattern.name) == open.as_ref());
        session.pattern = open.map(|found| (found.pattern.name.clone(), found.words.clone()));
        let (is_long, open) = (session.is_long(), open.map(|found| found.pattern.name.clone()));
        drop(session);
        self.mark_pattern();
        if found.is_empty() {
            return self.fill(&self.grammar, vec![]);
        }
        let list = vertical(2);
        let count = found.len();
        let folds: Vec<gtk::Expander> = found.into_iter().map(|found| self.pattern(found, open.as_deref())).collect();
        for fold in &folds {
            list.append(fold);
            let (this, others) = (Rc::downgrade(self), folds.iter().filter(|other| *other != fold));
            let others: Vec<_> = others.map(|other| other.downgrade()).collect();
            fold.connect_expanded_notify(move |fold| {
                if fold.is_expanded() {
                    others.iter().filter_map(|other| other.upgrade()).for_each(|other| other.set_expanded(false));
                }
                this.upgrade().into_iter().for_each(|this| this.mark_pattern());
            });
        }
        let title = gtk::Label::builder().xalign(0.0).build();
        // As with the words: a long text's Passages stay the thing to read.
        if is_long {
            title.set_text(&format!("{count} grammar pattern{}", if count == 1 { "" } else { "s" }));
            title.add_css_class("dim-label");
            let fold = gtk::Expander::builder().margin_start(ROW_PADDING).label_widget(&title).child(&list).build();
            fold.set_expanded(open.is_some());
            return self.fill(&self.grammar, vec![fold.upcast()]);
        }
        title.set_text("Grammar");
        title.set_css_classes(&["caption-heading", "dim-label"]);
        title.set_margin_start(ROW_PADDING);
        title.set_margin_bottom(4);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        self.fill(&self.grammar, vec![title.upcast(), list.upcast()]);
    }

    fn mark_pattern(&self) {
        let session = self.session.borrow();
        let none = BTreeSet::new();
        let words = session.pattern.as_ref().map_or(&none, |(_, words)| words);
        self.rows.borrow().iter().for_each(|row| row.mark(words));
    }

    fn pattern(self: &Rc<Self>, found: Found, open: Option<&str>) -> gtk::Expander {
        let Found { pattern, level, why, place, words } = found;
        let typeface = self.app.settings().typeface;
        let head = gtk::Box::builder().spacing(10).margin_start(4).margin_end(8).build();
        head.append(&gtk::Label::builder().label(han(&pattern.name, 18, typeface)).use_markup(true).build());
        let meaning = gtk::Label::builder().label(&pattern.meaning).ellipsize(pango::EllipsizeMode::End).xalign(0.0).build();
        meaning.add_css_class("dim-label");
        meaning.set_hexpand(true);
        head.append(&meaning);
        head.append(&gtk::Label::builder().label(&*level).css_classes(["caption", "dim-label", "numeric"]).build());
        head.set_hexpand(true);
        let fold = gtk::Expander::builder().label_widget(&head).css_classes(["kandong-pattern"]).build();
        fold.update_property(&[gtk::accessible::Property::Label(&format!("{}, {}, {level}", pattern.name, pattern.meaning))]);
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).css_classes(["kandong-card"]).build();
        body.set_margin_top(4);
        body.set_margin_bottom(6);
        let add = |markup: &str, classes: &[&str]| {
            let label = label(classes);
            label.set_markup(markup);
            body.append(&label);
        };
        add(&quoted(&self.session.borrow(), place, &words, typeface), &[]);
        add(&glib::markup_escape_text(&why), &["body"]);
        add(
            &format!("{}\n{}", han(&pattern.example, 16, typeface), glib::markup_escape_text(&pattern.example_meaning)),
            &["dim-label"],
        );
        fold.set_child(Some(&body));
        fold.set_expanded(open == Some(pattern.name.as_str()));
        let this = Rc::downgrade(self);
        fold.connect_expanded_notify(move |fold| {
            let Some(this) = this.upgrade() else { return };
            let mut session = this.session.borrow_mut();
            if fold.is_expanded() {
                session.pattern = Some((pattern.name.clone(), words.clone()));
            } else if session.pattern.as_ref().is_some_and(|(name, _)| *name == pattern.name) {
                session.pattern = None;
            }
            drop(session);
            if fold.is_expanded() {
                this.scroll_to_pattern(fold);
            }
        });
        fold
    }
}
