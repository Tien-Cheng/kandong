//! Drawing the Lookup on show. Each part is drawn by itself, so that a word of the Translation or a
//! step to the next word touches only what it changes.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kandong_core::reading::Style;

use super::block::Block;
use super::markdown::Markdown;
use super::session::{self, Ask, Explanation, Progress, Session, Status};
use super::{INNER, Panel, label, vertical};
use crate::ai::{self, Fix};
use crate::app::open_url;
use crate::reading::{LANGUAGE, family, set_as};
use crate::settings::{BackendConfig, Settings, Typeface};
use crate::store::Source;
use crate::system;

const THINKING: &str = "Thinking before it answers…";

pub struct Header {
    pub bar: adw::HeaderBar,
    icon: gtk::Image,
    source: gtk::Label,
    flip: gtk::Button,
    traditional: gtk::ToggleButton,
    say: gtk::Button,
    pub badge: gtk::MenuButton,
    badge_icon: gtk::Image,
    badge_name: gtk::Label,
    /// Changed in place, as a new one would close the menu while it is open.
    menu: gio::Menu,
    pub pin: gtk::ToggleButton,
}

fn describe(widget: &impl IsA<gtk::Accessible>, name: &str) {
    widget.update_property(&[gtk::accessible::Property::Label(name)]);
}

impl Header {
    pub fn new() -> Self {
        let bar = adw::HeaderBar::builder().title_widget(&gtk::Box::new(gtk::Orientation::Horizontal, 0)).build();
        let icon = gtk::Image::new();
        let source = gtk::Label::builder().css_classes(["dim-label", "heading"]).ellipsize(pango::EllipsizeMode::End).build();
        let from = gtk::Box::builder().spacing(6).margin_start(8).margin_end(4).build();
        icon.add_css_class("dim-label");
        from.append(&icon);
        from.append(&source);
        let flip = gtk::Button::builder().valign(gtk::Align::Center).build();
        bar.pack_start(&from);
        bar.pack_start(&flip);

        let pin = gtk::ToggleButton::builder().icon_name("view-pin-symbolic").tooltip_text("Keep open (P)").build();
        describe(&pin, "Pin: keep open when clicking elsewhere");
        let (badge_icon, badge_name) = (gtk::Image::new(), gtk::Label::new(None));
        badge_name.set_ellipsize(pango::EllipsizeMode::End);
        let inside = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        inside.append(&badge_icon);
        inside.append(&badge_name);
        let menu = gio::Menu::new();
        let badge = gtk::MenuButton::builder().css_classes(["flat"]).child(&inside).menu_model(&menu).build();
        let say = gtk::Button::builder().icon_name("audio-volume-high-symbolic").tooltip_text("Say the text (Space)").build();
        describe(&say, "Say the text");
        let traditional =
            gtk::ToggleButton::builder().label("繁").tooltip_text("Show the original Traditional characters").build();
        describe(&traditional, "Traditional characters");
        // From the right.
        bar.pack_end(&pin);
        bar.pack_end(&badge);
        bar.pack_end(&say);
        bar.pack_end(&traditional);
        Self { bar, icon, source, flip, traditional, say, badge, badge_icon, badge_name, menu, pin }
    }
}

/// The text, or one Passage of it.
pub struct Row {
    /// Its place in the session's `parts`; `None` is a text shown whole.
    part: Option<usize>,
    root: gtk::Box,
    /// What was looked up, when that isn't what is read.
    source: gtk::Label,
    reading: gtk::Box,
    block: RefCell<Option<Block>>,
    /// Chinese as it comes in, until it is read.
    unread: gtk::Label,
    translation: gtk::Label,
    missing: gtk::Label,
    explanation: OnceCell<ExplanationView>,
}

impl Row {
    fn new(part: Option<usize>) -> Self {
        let (source, unread, translation) = (label(&["body", "dim-label"]), label(&[]), label(&["body"]));
        let missing = label(&["caption", "kandong-corrected"]);
        missing.set_text("Not translated");
        let (root, reading) = (vertical(if part.is_some() { 4 } else { 10 }), vertical(0));
        for widget in [source.upcast_ref::<gtk::Widget>(), reading.upcast_ref(), unread.upcast_ref(), translation.upcast_ref()] {
            root.append(widget);
        }
        root.append(&missing);
        let (block, explanation) = (RefCell::default(), OnceCell::new());
        Self { part, root, source, reading, block, unread, translation, missing, explanation }
    }

    pub fn select(&self, word: Option<usize>) {
        self.block.borrow().iter().for_each(|block| block.select(word));
    }

    pub fn bounds(&self, within: &impl IsA<gtk::Widget>) -> Option<gtk::graphene::Rect> {
        self.root.compute_bounds(within)
    }

    pub fn explanation_bounds(&self, within: &impl IsA<gtk::Widget>) -> Option<gtk::graphene::Rect> {
        self.explanation.get()?.root.compute_bounds(within)
    }

    /// The top and height of a word, if it is in this row.
    pub fn place_of(&self, word: usize, within: &impl IsA<gtk::Widget>) -> Option<(f64, f64)> {
        let block = self.block.borrow();
        let block = block.as_ref().filter(|block| block.has(word))?;
        let (frame, top) = (block.frame(word)?, block.area.compute_bounds(within)?.y());
        Some((f64::from(top) + frame.y, frame.height))
    }

    /// Marks the words of a grammar pattern, and no others.
    pub fn mark(&self, words: &BTreeSet<usize>) {
        self.block.borrow().iter().for_each(|block| block.mark(words));
    }

    pub fn set_saved(&self, saved: &Rc<HashSet<String>>) {
        self.block.borrow().iter().for_each(|block| block.set_saved(Rc::clone(saved)));
    }
}

/// An Explanation, or why there is none.
pub struct ExplanationView {
    pub root: gtk::Box,
    title: gtk::Label,
    again: gtk::Button,
    markdown: Markdown,
    working: gtk::Box,
    failure: gtk::Box,
    /// Which one it is of, for the button.
    part: std::cell::Cell<Option<usize>>,
}

impl ExplanationView {
    pub fn new() -> Self {
        let title = heading("Explanation");
        title.set_hexpand(true);
        let again = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Regenerate this Explanation").build();
        again.add_css_class("flat");
        describe(&again, "Regenerate the Explanation");
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        head.append(&title);
        head.append(&again);
        let (root, markdown, working, failure) = (vertical(4), Markdown::new(), working("Explaining…"), vertical(0));
        for part in [&head, &markdown.root, &working, &failure] {
            root.append(part);
        }
        head.bind_property("visible", &markdown.root, "visible").sync_create().build();
        Self { root, title, again, markdown, working, failure, part: Default::default() }
    }
}

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).css_classes(["caption-heading", "dim-label"]).build();
    label.set_accessible_role(gtk::AccessibleRole::Heading);
    label
}

/// Something is going on.
fn working(text: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&gtk::Spinner::builder().spinning(true).build());
    row.append(&gtk::Label::builder().label(text).css_classes(["dim-label"]).build());
    row
}

fn button(icon: &str, text: &str, tooltip: &str) -> gtk::Button {
    let content = adw::ButtonContent::builder().label(text).build();
    if !icon.is_empty() {
        content.set_icon_name(icon);
    }
    gtk::Button::builder().child(&content).tooltip_text(tooltip).valign(gtk::Align::Center).build()
}

/// Things side by side, on as many lines as they need.
fn wrapped(children: impl IntoIterator<Item = gtk::Widget>) -> gtk::FlowBox {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(6)
        .row_spacing(6)
        .max_children_per_line(8)
        .halign(gtk::Align::Start)
        .build();
    for child in children {
        // The buttons take the keyboard, not the places they are in.
        flow.insert(&gtk::FlowBoxChild::builder().focusable(false).child(&child).build(), -1);
    }
    flow
}

fn card(class: &str, spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).css_classes([class]).build()
}

fn show_text(label: &gtk::Label, text: &str) {
    if label.text() != text {
        label.set_text(text);
    }
    label.set_visible(!text.is_empty());
}

fn where_icon(is_on_device: bool) -> &'static str {
    if is_on_device { "computer-symbolic" } else { "weather-overcast-symbolic" }
}

fn where_text(config: &BackendConfig) -> String {
    if config.is_on_device() { "Text stays on this computer".into() } else { format!("Text is sent to {}", config.name) }
}

/// A menu would read one _ as underlining the letter after it.
fn plain(name: &str) -> String {
    name.replace('_', "__")
}

impl Panel {
    /// Runs `act` when the button is pressed, for as long as there is a panel.
    pub(super) fn on_click(self: &Rc<Self>, button: &gtk::Button, act: impl Fn(&Rc<Self>) + 'static) {
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| _ = this.upgrade().map(|this| act(&this)));
    }

    /// Puts `children` in the place of what was there. If that had the keyboard, the Reading takes it.
    pub(super) fn fill(&self, slot: &gtk::Box, children: Vec<gtk::Widget>) {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let had_focus = focus.is_some_and(|focus| focus.is_ancestor(slot));
        while let Some(child) = slot.first_child() {
            slot.remove(&child);
        }
        slot.set_visible(!children.is_empty());
        children.iter().for_each(|child| slot.append(child));
        if had_focus {
            self.focus_reading();
        }
    }

    pub(super) fn draw(self: &Rc<Self>) {
        self.draw_header();
        self.draw_rows();
        self.draw_answer();
        self.draw_explanation(None);
        self.draw_questions();
        self.draw_grammar();
        self.draw_words();
        self.draw_foot();
        let has_more_soon = self.session.borrow().status == Status::Reading && !self.is_slow.get();
        if self.is_awaited.get() && !has_more_soon {
            self.present();
        }
    }

    pub(super) fn connect_buttons(self: &Rc<Self>) {
        let header = &self.header;
        self.on_click(&header.flip, |this| this.ask(Ask::Flip, None));
        self.on_click(&header.say, |this| {
            let text = this.session.borrow().analysis.source.clone();
            this.say_text(&text);
        });
        let this = Rc::downgrade(self);
        header.traditional.connect_toggled(move |button| {
            let Some(this) = this.upgrade() else { return };
            if std::mem::replace(&mut this.session.borrow_mut().traditional, button.is_active()) != button.is_active() {
                this.draw_rows();
                this.draw_foot();
            }
        });
        let this = Rc::downgrade(self);
        header.badge.connect_active_notify(move |_| {
            let this = this.upgrade().filter(|this| this.statuses.borrow().is_empty());
            this.into_iter().for_each(|this| this.check_backends());
        });
        self.on_click(&self.explanation.again, |this| this.ask(Ask::Explain { part: None, regenerate: true }, None));
    }

    pub(super) fn draw_header(self: &Rc<Self>) {
        let header = &self.header;
        let settings = self.app.settings();
        let (is_traditional, traditional) = {
            let session = self.session.borrow();
            header.icon.set_icon_name(Some(match session.source {
                Source::Selection => "edit-select-all-symbolic",
                Source::ScreenCapture => "camera-photo-symbolic",
                Source::Clipboard => "edit-paste-symbolic",
                Source::OtherApp => "send-to-symbolic",
                Source::History => "document-open-recent-symbolic",
                Source::Vocabulary => "starred-symbolic",
            }));
            header.source.set_text(session.source.name());
            let can_flip = session.can_flip();
            header.flip.set_visible(can_flip || session.reverse);
            // One way only, it just says which.
            header.flip.set_can_target(can_flip);
            header.flip.set_focusable(can_flip);
            header.flip.set_label(match (session.reverse, can_flip) {
                (false, _) => "中 → EN ⇄",
                (true, true) => "EN → 中 ⇄",
                (true, false) => "EN → 中",
            });
            (if can_flip { WidgetExt::remove_css_class } else { WidgetExt::add_css_class })(&header.flip, "flat");
            (if can_flip { WidgetExt::remove_css_class } else { WidgetExt::add_css_class })(&header.flip, "dim-label");
            let (does, will) = if session.reverse {
                ("Saying it in Chinese", "Translate it into English instead")
            } else {
                ("Reading Chinese into English", "Say it all in Chinese instead")
            };
            header.flip.set_tooltip_text(Some(&if can_flip {
                format!("{will} (R, or look it up again)")
            } else {
                does.to_owned()
            }));
            describe(&header.flip, &if can_flip { format!("{does}. {will}") } else { does.to_owned() });
            header.say.set_visible(session.has_chinese());
            self.draw_badge(&session, &settings);
            let is_traditional = session.analysis.segments.iter().any(|s| s.is_word() && s.is_traditional());
            // The other buttons don't get narrower, and would lie over each other.
            let others = i32::from(can_flip || session.reverse) + i32::from(is_traditional);
            header.badge_name.set_max_width_chars(if others == 0 { 17 } else { 10 });
            header.badge_name.set_visible(others < 2);
            (is_traditional, session.traditional)
        };
        header.traditional.set_visible(is_traditional);
        header.traditional.set_active(traditional);
    }

    fn draw_badge(&self, session: &Session, settings: &Settings) {
        let header = &self.header;
        let statuses = self.statuses.borrow();
        let date = |unix: f64| glib::DateTime::from_unix_local(unix as i64).and_then(|date| date.format("%-d %b")).ok();
        let answered = session.reused.and_then(date).map(|date| format!("Answered on {date}"));
        let (name, hint) = match (&session.config, &session.missing) {
            (_, Some(gone)) if gone.is_empty() => ("No Backend".to_owned(), "No longer set up".to_owned()),
            (_, Some(gone)) => (gone.clone(), format!("{gone} is no longer set up, or has changed since")),
            (Some(config), _) => (config.name.clone(), format!("{} · {}", ai::backend(config).label(), where_text(config))),
            (None, _) => ("No Backend".to_owned(), "No Backend answers this".to_owned()),
        };
        let hint = answered.iter().fold(hint, |hint, answered| format!("{hint} · {answered}"));
        header.badge_icon.set_icon_name(Some(where_icon(session.config.as_ref().is_none_or(BackendConfig::is_on_device))));
        header.badge_name.set_text(&name);
        header.badge.set_tooltip_text(Some(&hint));
        describe(&header.badge, &format!("Backend: {hint}"));

        header.menu.remove_all();
        let first = gio::Menu::new();
        // Without an action it can't be chosen: it is only there to be read.
        answered.iter().for_each(|answered| first.append(Some(answered), Some("panel.none")));
        first.append(Some("Regenerate"), Some("panel.regenerate"));
        header.menu.append_section(None, &first);
        let can_regenerate = !session.text.is_empty()
            && (session.config.is_some() || session.missing.is_some())
            && matches!(session.status, Status::Done | Status::Failed(_));
        if let Some(action) = self.actions.lookup_action("regenerate").and_downcast::<gio::SimpleAction>() {
            action.set_enabled(can_regenerate);
        }
        let others = gio::Menu::new();
        let current = session.config.as_ref().map(|config| config.id.as_str());
        for config in settings.backends.iter().filter(|config| Some(config.id.as_str()) != current) {
            let status = statuses.get(&config.id);
            let name = plain(&config.name);
            let (label, action) = match status {
                Some(status) if !status.is_ready() => (format!("{name} — not ready"), "panel.none"),
                _ if config.is_on_device() => (format!("{name} — on this computer"), "panel.try"),
                _ => (name, "panel.try"),
            };
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(Some(action), (action == "panel.try").then(|| config.id.to_variant()).as_ref());
            others.append_item(&item);
        }
        header.menu.append_section(Some("Answer with"), &others);
        let last = gio::Menu::new();
        if let Some(config) =
            session.config.as_ref().filter(|c| c.id != settings.default_backend && settings.backend(&c.id).is_some())
        {
            let item = gio::MenuItem::new(Some(&format!("Make {} the Default", plain(&config.name))), None);
            item.set_action_and_target_value(Some("panel.make-default"), Some(&config.id.to_variant()));
            last.append_item(&item);
        }
        last.append(Some("AI Settings…"), Some("panel.ai"));
        last.append(Some("Report a Problem…"), Some("panel.report"));
        header.menu.append_section(None, &last);
        if let Some(popover) = header.badge.popover().filter(|_| header.badge.is_active()) {
            popover.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// Draws the Reading and its Translation, in Passages if the text is long.
    pub(super) fn draw_rows(self: &Rc<Self>) {
        let wanted = self.session.borrow().parts.len();
        let drawn = self.rows.borrow().iter().map(|row| row.part).collect::<Vec<_>>();
        let parts: Vec<Option<usize>> = if wanted == 0 { vec![None] } else { (0..wanted).map(Some).collect() };
        if drawn != parts {
            let rows: Vec<Row> = parts.into_iter().map(Row::new).collect();
            self.fill(&self.reading, rows.iter().map(|row| row.root.clone().upcast()).collect());
            *self.rows.borrow_mut() = rows;
        } else {
            // The Typeface, My level or the script may be others.
            self.rows.borrow().iter().for_each(|row| _ = row.block.take());
        }
        (0..self.rows.borrow().len()).for_each(|at| self.draw_row(at));
    }

    pub(super) fn draw_row(self: &Rc<Self>, at: usize) {
        let (rows, session) = (self.rows.borrow(), self.session.borrow());
        let Some(row) = rows.get(at) else { return };
        let settings = self.app.settings();
        let part = row.part.and_then(|at| session.parts.get(at));
        let previous = at.checked_sub(1).and_then(|at| session.parts.get(at));
        row.root.set_margin_top(part.map_or(0, |part| part.gap(previous, session.reverse)));

        let text = part.map_or(session.text.as_str(), |part| part.passage.text.as_str());
        let needs_translation = part.is_none_or(|part| part.needs_translation);
        let translation = part.map_or(session.translation.as_str(), |part| part.translation.as_str());
        let range = session.range(part.map(|part| part.passage.id));
        let segments = &session.analysis.segments[range.clone()];
        let is_read = segments.iter().any(|s| s.is_word());

        let is_waiting = self.is_slow.get() && session.status == Status::Reading;
        let shows_source = !needs_translation && !is_read || is_waiting || session.reverse && needs_translation;
        show_text(&row.source, if shows_source && !session.hides_source { text } else { "" });
        let unread = if session.reverse && !is_read && needs_translation { translation } else { "" };
        if unread.is_empty() {
            show_text(&row.unread, "");
        } else {
            row.unread.set_markup(&han(unread, if part.is_some() { 22 } else { 26 }, settings.typeface));
            row.unread.set_visible(true);
        }
        // An entry from before History kept Translations by Passage shows its own under all of them.
        show_text(&row.translation, if session.reverse || !needs_translation { "" } else { translation });
        let is_missing = part.is_some_and(|part| part.progress == Progress::Missing);
        row.missing.set_visible(is_missing && session.status != Status::Translating);

        let is_shown = row.block.borrow().as_ref().is_some_and(|block| block.start == range.start && block.shows(segments));
        if !is_read {
            row.block.take();
            self.fill(&row.reading, vec![]);
        } else if !is_shown {
            let is_plain = |word: &_| settings.pinyin_for_unknown_only && session::is_known(word, settings.my_level);
            let set = set_as(segments, session.traditional, is_plain);
            let fonts = self.fonts(if part.is_some() { Style::PASSAGE } else { Style::SHORT });
            let block = Block::new(segments, &set, range.start, INNER, fonts, Rc::clone(&self.saved.borrow()));
            block.select(session.selected);
            session.pattern.iter().for_each(|(_, words)| block.mark(words));
            self.connect_block(&block, row.part);
            self.fill(&row.reading, vec![block.area.clone().upcast()]);
            row.block.replace(Some(block));
        }
        let has_explanation = part.is_some_and(|part| part.explanation.is_shown()) || row.explanation.get().is_some();
        drop((rows, session));
        if has_explanation {
            self.draw_explanation(Some(at));
        }
    }

    fn connect_block(self: &Rc<Self>, block: &Block, part: Option<usize>) {
        let click = gtk::GestureClick::builder().button(0).build();
        let (this, pressed) = (Rc::downgrade(self), block.clone());
        click.connect_pressed(move |click, _, x, y| {
            let Some(this) = this.upgrade() else { return };
            let word = pressed.word_at(x, y);
            // The event, as it may be a touchpad's or a held Ctrl's way of asking for a menu.
            if click.current_event().is_some_and(|event| event.triggers_context_menu()) {
                if word.is_some() {
                    this.select(word);
                }
                return this.show_context_menu(&pressed.area, part, x, y);
            }
            if click.current_button() == gdk::BUTTON_PRIMARY {
                this.focus_reading();
                let word = word.filter(|word| this.session.borrow().selected != Some(*word));
                this.select(word);
            }
        });
        block.area.add_controller(click);
    }

    fn show_context_menu(&self, area: &gtk::DrawingArea, part: Option<usize>, x: f64, y: f64) {
        let Some(parent) = self.context_menu.parent() else { return };
        let Some(point) = area.compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32)) else { return };
        let menu = gio::Menu::new();
        let add = |section: &gio::Menu, name: String, action: &str, text: &str| {
            let item = gio::MenuItem::new(Some(&plain(&name)), None);
            item.set_action_and_target_value(Some(action), Some(&text.to_variant()));
            section.append_item(&item);
        };
        {
            let session = self.session.borrow();
            if let Some(word) = session.word() {
                let section = gio::Menu::new();
                add(&section, format!("Say {}", word.text), "panel.say", &word.text);
                let is_saved = self.saved.borrow().contains(&word.text);
                section.append(Some(if is_saved { "Remove from Vocabulary" } else { "Save to Vocabulary" }), Some("panel.save"));
                add(&section, format!("Copy {}", word.text), "panel.copy", &word.text);
                menu.append_section(None, &section);
            }
            let section = gio::Menu::new();
            if let Some(part) = part.and_then(|at| session.parts.get(at)) {
                let chinese = part.chinese(session.reverse).unwrap_or(&part.passage.text);
                add(&section, "Say Passage".into(), "panel.say", chinese);
                add(&section, "Copy Passage".into(), "panel.copy", chinese);
                if !session.reverse && !part.translation.is_empty() {
                    add(&section, "Copy Passage’s Translation".into(), "panel.copy", &part.translation);
                }
            } else {
                add(&section, "Copy Text".into(), "panel.copy", &session.analysis.source);
            }
            menu.append_section(None, &section);
        }
        self.context_menu.set_menu_model(Some(&menu));
        self.context_menu.set_pointing_to(Some(&gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)));
        self.context_menu.popup();
    }

    /// How the Translation is going or why there is none, and what can be done with it. A long text
    /// has most of this in its foot, always in sight.
    pub(super) fn draw_answer(self: &Rc<Self>) {
        let mut parts: Vec<gtk::Widget> = vec![];
        let note = |text: &str, class: &str| {
            let label = label(&["dim-label", class]);
            label.set_text(text);
            label.upcast::<gtk::Widget>()
        };
        let session = self.session.borrow();
        let is_long = session.is_long();
        match &session.status {
            Status::Message(message) => parts.push(note(message, "body")),
            Status::ReadingPicture => parts.push(working("Reading the picture…").upcast()),
            Status::Reading if self.is_slow.get() => {
                let waits = if session.text.is_empty() { "Waiting for the text…" } else { "Opening the dictionary…" };
                parts.push(working(waits).upcast());
            }
            Status::Translating if !is_long => {
                if session.is_thinking {
                    parts.push(working(THINKING).upcast());
                } else if session.translation.is_empty() {
                    parts.push(working(if session.reverse { "Finding the Chinese…" } else { "Translating…" }).upcast());
                }
            }
            Status::Failed(message) if !is_long => {
                if let Some(config) = &session.config {
                    parts.push(self.failure(&session, config, message, Ask::Again));
                }
            }
            Status::NoBackend if !is_long => parts.push(self.no_backend(&session)),
            _ => {}
        }
        if session.status == Status::Done {
            if is_long && !session.reverse && session.parts.iter().all(|part| part.translation.is_empty()) {
                let translation = label(&["body"]);
                translation.set_text(&session.translation);
                parts.push(translation.upcast());
            }
            if !session.note.is_empty() {
                parts.push(note(&session.note, "body"));
            }
            if session.is_reopened {
                parts
                    .push(note("From History. Readings are the dictionary’s; look it up again for context readings.", "caption"));
            }
        }
        if session.is_cut {
            parts.push(note("The text was too long: this is the beginning of it.", "caption"));
        }
        if !is_long {
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            if !session.translation.is_empty() && (session.status == Status::Done || session.is_translated) {
                buttons.append(&self.copy_button(session.reverse));
            }
            let can_explain = session.has_chinese() && (session.config.is_some() || session.missing.is_some());
            if can_explain && !session.explanation.is_shown() {
                let explain = button("accessories-dictionary-symbolic", "Explain", "Grammar and usage notes (E)");
                explain.set_sensitive(session.to_explain(None).is_some());
                self.on_click(&explain, |this| this.ask(Ask::Explain { part: None, regenerate: false }, None));
                buttons.append(&explain);
            }
            if buttons.first_child().is_some() {
                parts.push(buttons.upcast());
            }
            parts.extend(self.question(&session));
        }
        drop(session);
        self.fill(&self.answer, parts);
        if is_long {
            self.draw_progress();
        }
    }

    fn copy_button(self: &Rc<Self>, reverse: bool) -> gtk::Button {
        let text = if reverse { "Copy Chinese" } else { "Copy Translation" };
        let copy = button("edit-copy-symbolic", text, &format!("{text} (Ctrl+Shift+C)"));
        self.on_click(&copy, |this| {
            let translation = this.session.borrow().translation.clone();
            this.copy(&translation);
        });
        copy
    }

    /// No Backend is a normal state: one quiet line, and where to change it.
    fn no_backend(self: &Rc<Self>, session: &Session) -> gtk::Widget {
        let text = match (session.local, session.reverse) {
            (true, _) => "There is no Local Backend, so this text wasn’t sent anywhere.",
            (false, false) => "There is no Backend yet, so no Translation.",
            (false, true) => "Saying this in Chinese needs a Backend, and there is none yet.",
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let label = label(&["dim-label"]);
        label.set_text(text);
        row.append(&label);
        let choose = gtk::Button::builder().label("Choose…").valign(gtk::Align::Center).tooltip_text("Opens AI").build();
        self.on_click(&choose, |this| this.open_ai(None));
        row.append(&choose);
        row.upcast()
    }

    /// Why the Backend couldn't answer, how to fix it, and which others could. `ask` is what failed.
    fn failure(self: &Rc<Self>, session: &Session, config: &BackendConfig, message: &str, ask: Ask) -> gtk::Widget {
        let (statuses, settings) = (self.statuses.borrow(), self.app.settings());
        let status = statuses.get(&config.id);
        let root = card("kandong-failure", 10);
        let said = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icon = gtk::Image::builder().icon_name("dialog-warning-symbolic").valign(gtk::Align::Start).margin_top(2);
        said.append(&icon.css_classes(["kandong-corrected"]).build());
        let text = label(&[]);
        text.set_text(status.filter(|status| !status.is_ready()).map_or(message, |status| status.message()));
        said.append(&text);
        root.append(&said);

        let mut buttons: Vec<gtk::Widget> = vec![];
        if let Some(ai::Status::NeedsSetup(_, Some(fix))) = status {
            let (fix, id) = (fix.clone(), config.id.clone());
            let button = gtk::Button::with_label(match &fix {
                Fix::ConnectChatGpt => "Continue with ChatGPT",
                Fix::ConnectOpenRouter => "Sign in with OpenRouter",
                Fix::EnterKey => "Enter a Key",
                Fix::OpenUrl { label, .. } | Fix::CopyCommand { label, .. } => label,
            });
            button.add_css_class("suggested-action");
            self.on_click(&button, move |this| match &fix {
                Fix::ConnectChatGpt | Fix::ConnectOpenRouter | Fix::EnterKey => this.open_ai(Some(&id)),
                Fix::OpenUrl { url, .. } => open_url(url),
                Fix::CopyCommand { command, .. } => this.copy(command),
            });
            buttons.push(button.upcast());
        }
        let again = gtk::Button::with_label("Try Again");
        self.on_click(&again, move |this| this.ask(ask, None));
        buttons.push(again.upcast());
        let open = gtk::Button::with_label("AI Settings…");
        let id = config.id.clone();
        self.on_click(&open, move |this| this.open_ai(Some(&id)));
        buttons.push(open.upcast());
        root.append(&wrapped(buttons));

        let is_ready = |config: &&BackendConfig| statuses.get(&config.id).is_some_and(ai::Status::is_ready);
        let can_do = |other: &&BackendConfig| !matches!(ask, Ask::Explain { .. }) || other.can_explain();
        let others = settings.backends.iter().filter(|other| other.id != config.id).filter(is_ready).filter(can_do);
        let others: Vec<gtk::Widget> =
            others.map(|other| self.backend_button(other, move |this, other| this.ask(ask, Some(other)))).collect();
        if !others.is_empty() {
            // Translated Passages stay: another Backend gets only what is missing.
            let is_rest = ask == Ask::Rest && !session.translated().is_empty();
            root.append(&heading(if is_rest { "Translate the rest with" } else { "Or try with" }));
            root.append(&wrapped(others));
        }
        root.upcast()
    }

    fn backend_button(self: &Rc<Self>, config: &BackendConfig, act: impl Fn(&Rc<Self>, BackendConfig) + 'static) -> gtk::Widget {
        let button = button(where_icon(config.is_on_device()), &config.name, &where_text(config));
        let config = config.clone();
        self.on_click(&button, move |this| act(this, config.clone()));
        button.upcast()
    }

    /// Asked before a text goes to a Backend other than the one that answered it.
    fn question(self: &Rc<Self>, session: &Session) -> Option<gtk::Widget> {
        let (ask, gone) = (session.question?, session.missing.as_deref().unwrap_or_default());
        let root = card("kandong-card", 8);
        let asked = label(&["heading"]);
        let explains = matches!(ask, Ask::Explain { .. });
        asked.set_text(if explains { "Which Backend should explain this text?" } else { "Which Backend should get this text?" });
        root.append(&asked);
        let why = match &session.config {
            _ if !gone.is_empty() => format!("{gone} is no longer set up, or may have changed since."),
            Some(config) if explains && !config.can_explain() => format!("{} only translates.", config.name),
            _ => String::new(),
        };
        if !why.is_empty() {
            let label = label(&["dim-label"]);
            label.set_text(&why);
            root.append(&label);
        }
        let settings = self.app.settings();
        let pick = |config| self.backend_button(config, move |this, config| this.ask(ask, Some(config)));
        let mut buttons: Vec<gtk::Widget> = settings.backends.iter().filter(|b| !explains || b.can_explain()).map(pick).collect();
        let cancel = gtk::Button::builder().label("Cancel").css_classes(["flat"]).build();
        self.on_click(&cancel, |this| {
            this.session.borrow_mut().question = None;
            this.draw_answer();
            this.draw_foot();
        });
        buttons.push(cancel.upcast());
        root.append(&wrapped(buttons));
        Some(root.upcast())
    }

    /// `part` is a Passage's place; `None` is the whole text.
    pub(super) fn draw_explanation(self: &Rc<Self>, part: Option<usize>) {
        let (rows, session) = (self.rows.borrow(), self.session.borrow());
        let (view, explanation): (_, &Explanation) = match part {
            None => (&self.explanation, &session.explanation),
            Some(at) => {
                let (Some(row), Some(part)) = (rows.get(at), session.parts.get(at)) else { return };
                let view = row.explanation.get_or_init(|| {
                    let view = ExplanationView::new();
                    view.root.add_css_class("kandong-card");
                    view.root.set_margin_top(6);
                    view.part.set(Some(at));
                    self.on_click(&view.again, move |this| this.ask(Ask::Explain { part: Some(at), regenerate: true }, None));
                    row.root.append(&view.root);
                    view
                });
                (view, &part.explanation)
            }
        };
        view.root.set_visible(explanation.is_shown());
        let other = session.explainer.as_ref().filter(|by| session.config.as_ref().is_none_or(|config| config.id != by.id));
        view.title.set_text(&other.map_or("Explanation".to_owned(), |by| format!("Explanation · {}", by.name)));
        view.again.set_sensitive(!explanation.is_writing && session.status != Status::Translating);
        view.markdown.set(&ai::visible(&explanation.text), self.app.settings().typeface);
        view.working.set_visible(explanation.is_writing && explanation.text.is_empty());
        let asked = session.explainer.as_ref().or(session.config.as_ref());
        let failure = explanation.error.as_ref().zip(asked);
        let ask = Ask::Explain { part, regenerate: false };
        let failure = failure.map(|(message, config)| self.failure(&session, config, message, ask));
        self.fill(&view.failure, failure.into_iter().collect());
    }

    /// Draws again what says what went wrong, as more is known of what can be done.
    pub(super) fn draw_failures(self: &Rc<Self>) {
        self.draw_answer();
        let parts: Vec<_> = {
            let session = self.session.borrow();
            let failed = |(at, part): (usize, &session::Part)| part.explanation.error.is_some().then_some(Some(at));
            let parts = session.parts.iter().enumerate().filter_map(failed);
            parts.chain(session.explanation.error.is_some().then_some(None)).collect()
        };
        parts.into_iter().for_each(|part| self.draw_explanation(part));
        if self.session.borrow().selected.is_none() {
            self.draw_foot();
        }
    }

    /// Asked once each: which words are known already, and whether to open Kandong at login.
    pub(super) fn draw_questions(self: &Rc<Self>) {
        let settings = self.app.settings();
        let session = self.session.borrow();
        let is_ready = session.has_chinese() && matches!(session.status, Status::Done | Status::Failed(_) | Status::NoBackend);
        let mut questions: Vec<gtk::Widget> = vec![];
        let ask = |title: &str, before: &str, buttons: Vec<gtk::Widget>| {
            let root = card("kandong-card", 8);
            let asked = label(&["heading"]);
            asked.set_text(title);
            root.append(&asked);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            if !before.is_empty() {
                row.append(&gtk::Label::builder().label(before).css_classes(["dim-label"]).build());
            }
            buttons.iter().for_each(|button| row.append(button));
            root.append(&row);
            let place = label(&["caption", "dim-label"]);
            place.set_text("You can change this in Settings.");
            root.append(&place);
            root.upcast::<gtk::Widget>()
        };
        let choice = |text: &str, tooltip: &str, act: fn(&Rc<Self>, u8), level: u8| {
            let button = gtk::Button::builder().label(text).tooltip_text(tooltip).build();
            if level == 0 {
                button.add_css_class("flat");
            }
            if text.len() == 1 {
                button.add_css_class("kandong-level");
            }
            self.on_click(&button, move |this| act(this, level));
            button.upcast::<gtk::Widget>()
        };
        if is_ready && session::asks_about_level(&settings) {
            let answer = |this: &Rc<Self>, level| {
                this.app.update_settings(|settings| (settings.my_level, settings.has_chosen_level) = (level, true));
            };
            let level = |level: u8| choice(&level.to_string(), &format!("Words up to HSK {level} are known"), answer, level);
            let buttons = (1..=6).map(level).chain([choice("Not Now", "", answer, 0)]).collect();
            questions.push(ask("Fold away words you already know?", "Up to HSK", buttons));
        } else if is_ready && session.may_ask_login && !settings.has_answered_open_at_login && !system::opens_at_login() {
            let answer = |this: &Rc<Self>, yes: u8| {
                // It stays, with the reason, if that fails.
                match if yes == 1 { system::set_opens_at_login(true) } else { Ok(()) } {
                    Ok(()) => this.app.update_settings(|settings| settings.has_answered_open_at_login = true),
                    Err(error) => this.say_briefly(&error),
                }
            };
            let buttons = vec![choice("Open at Login", "", answer, 1), choice("Not Now", "", answer, 0)];
            questions.push(ask("Open Kandong when you log in?", "", buttons));
        }
        drop(session);
        self.fill(&self.questions, questions);
    }

    /// The foot of the sheet: the selected word's card, else a long text's buttons.
    pub(super) fn draw_foot(self: &Rc<Self>) {
        if self.session.borrow().word().is_some() {
            return self.draw_card();
        }
        self.is_editing_term.set(false);
        let session = self.session.borrow();
        if !session.is_long() {
            drop(session);
            return self.fill(&self.foot, vec![]);
        }
        let bar = card("kandong-foot", 10);
        self.question(&session).iter().for_each(|question| bar.append(question));
        if let (Status::Failed(message), Some(config)) = (&session.status, &session.config) {
            bar.append(&self.failure(&session, config, message, Ask::Rest));
        }
        if session.status == Status::NoBackend {
            bar.append(&self.no_backend(&session));
            drop(session);
            return self.fill(&self.foot, vec![bar.upcast()]);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if let Some(old) = self.progress.parent().and_downcast::<gtk::Box>() {
            old.remove(&self.progress);
        }
        row.append(&self.progress);
        if session.status == Status::Done && session.untranslated() > 0 {
            let retry = gtk::Button::builder().label("Retry").tooltip_text("Translate the Passages that are missing").build();
            self.on_click(&retry, |this| this.ask(Ask::Rest, None));
            row.append(&retry);
        }
        if !session.translation.is_empty() && (session.status != Status::Translating || session.is_translated) {
            row.append(&self.copy_button(session.reverse));
        }
        let menu = gio::Menu::new();
        menu.append(Some("Explain Whole Text"), Some("panel.explain"));
        let content = adw::ButtonContent::builder().icon_name("accessories-dictionary-symbolic").label("Explain").build();
        let explain = adw::SplitButton::builder().child(&content).menu_model(&menu).build();
        explain.set_tooltip_text(Some("Grammar and usage notes on this Passage (E)"));
        explain.set_sensitive(matches!(session.status, Status::Done | Status::Failed(_)) && session.has_chinese());
        let this = Rc::downgrade(self);
        explain.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            this.ask(Ask::Explain { part: this.part_to_explain(), regenerate: false }, None);
        });
        row.append(&explain);
        bar.append(&row);
        drop(session);
        self.draw_progress();
        self.fill(&self.foot, vec![bar.upcast()]);
    }

    /// How far a long text's Translation has got.
    pub(super) fn draw_progress(&self) {
        let session = self.session.borrow();
        let wanted = session.parts.iter().filter(|part| part.needs_translation).count();
        let missing = session.untranslated();
        let text = match session.status {
            Status::Translating if session.is_thinking => "Thinking…".to_owned(),
            Status::Translating if missing == 0 => "Finishing…".to_owned(),
            Status::Translating => format!("Translating {} of {wanted}…", wanted + 1 - missing),
            Status::Done | Status::Failed(_) if missing > 0 => format!("{missing} not translated"),
            _ => String::new(),
        };
        self.progress.set_css_classes(&["dim-label", "numeric"]);
        self.progress.set_text(&text);
    }
}

/// Chinese in the user's typeface.
pub fn han(text: &str, size: i32, typeface: Typeface) -> String {
    let (family, size, text) = (family(typeface), size * pango::SCALE * 3 / 4, glib::markup_escape_text(text));
    format!("<span font_family=\"{family}\" size=\"{size}\" lang=\"{LANGUAGE}\">{text}</span>")
}
