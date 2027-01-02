//! The Result panel: the Reading with its Translation, an Explanation on request and a card for one word.

mod block;
mod grammar;
mod lookup;
mod markdown;
mod session;
mod view;
mod words;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gdk::{Key, ModifierType};
use gtk::{gdk, gio, glib};
use kandong_core::reading::Style;

use crate::ai::{self, Cancel};
use crate::app::{App, Change, open_url};
use crate::reading::{Fonts, Palette};
use crate::settings::Typeface;
use crate::system;
use crate::window::Tab;
use session::{Ask, Session, Status};
use view::{ExplanationView, Header, Row};

const WIDTH: i32 = 480;
const PADDING: i32 = 16;
/// The gap between the window's edge and the sheet.
const INSET: i32 = 6;
const INNER: i32 = WIDTH - (PADDING + INSET) * 2;

/// The typeface, and its fonts for short text and for Passages.
type Loaded = (Typeface, Rc<Fonts>, Rc<Fonts>);

pub struct Panel {
    app: Rc<App>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    css: gtk::CssProvider,
    header: Header,
    scroller: gtk::ScrolledWindow,
    /// The rows: the text, or its Passages. Takes the keyboard, so that no button or label has it at first.
    reading: gtk::Box,
    rows: RefCell<Vec<Row>>,
    /// Under the Reading: how the Translation is going, or what went wrong, and what can be done with it.
    answer: gtk::Box,
    explanation: ExplanationView,
    questions: gtk::Box,
    grammar: gtk::Box,
    words: gtk::Box,
    /// Always in sight under the sheet's scrolling part: the word card, or a long text's buttons.
    foot: gtk::Box,
    progress: gtk::Label,
    context_menu: gtk::PopoverMenu,
    actions: gio::SimpleActionGroup,
    session: RefCell<Session>,
    /// The Lookup being shown, so a late answer to an earlier one is dropped.
    current: Cell<u64>,
    cancel: RefCell<Cancel>,
    /// Set when the dictionary or the text has kept the user waiting.
    is_slow: Cell<bool>,
    is_editing_term: Cell<bool>,
    has_spoken: Cell<bool>,
    /// To be shown once there is something to show.
    is_awaited: Cell<bool>,
    /// Whether the window has had the keyboard since it was shown: until then it can't have been left.
    was_active: Cell<bool>,
    fonts: RefCell<Option<Loaded>>,
    saved: RefCell<Rc<HashSet<String>>>,
    /// Whether each Backend can answer, as last checked.
    statuses: RefCell<HashMap<String, ai::Status>>,
}

/// Text that wraps in the width it is given, which can be selected.
fn label(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().wrap(true).wrap_mode(pango::WrapMode::WordChar).xalign(0.0).selectable(true).hexpand(true);
    // It asks for little and is given the row; otherwise its height is worked out for another width.
    label.max_width_chars(1).css_classes(classes.to_vec()).build()
}

fn vertical(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

impl Panel {
    pub fn new(app: &Rc<App>) -> Rc<Self> {
        // Otherwise Tab reaching a label takes the user's selection away from the app they are reading.
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_label_select_on_focus(false);
        }
        let header = Header::new();
        let reading = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .focusable(true)
            .width_request(INNER)
            .accessible_role(gtk::AccessibleRole::Group)
            .css_classes(["kandong-reading"])
            .build();
        reading.update_property(&[gtk::accessible::Property::Label("Reading")]);
        let explanation = ExplanationView::new();
        let (answer, questions, foot) = (vertical(12), vertical(8), vertical(0));
        let (grammar, words) = (vertical(0), vertical(0));
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).build();
        for part in [&reading, &answer, &explanation.root, &questions, &grammar, &words] {
            content.append(part);
            // The words' rows are wider, so that their text is in line with the rest.
            let margin = if [&grammar, &words].contains(&part) { PADDING - words::ROW_PADDING } else { PADDING };
            part.set_margin_start(margin);
            part.set_margin_end(margin);
        }
        content.set_margin_top(14);
        content.set_margin_bottom(14);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&content)
            .build();
        // A plain box: libadwaita's bars measure wrapped text as if it had no width.
        let sheet =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).vexpand(true).css_classes(["kandong-sheet"]).build();
        sheet.set_overflow(gtk::Overflow::Hidden);
        sheet.append(&scroller);
        sheet.append(&foot);
        sheet.set_margin_start(INSET);
        sheet.set_margin_end(INSET);
        sheet.set_margin_bottom(INSET);
        let view = vertical(0);
        view.append(&header.bar);
        view.append(&sheet);
        let toasts = adw::ToastOverlay::new();
        // Otherwise a header bar asks for room on the left for as much as it has on the right.
        let clamp = adw::Clamp::builder().maximum_size(WIDTH).tightening_threshold(WIDTH).child(&view).build();
        toasts.set_child(Some(&clamp));
        let window = adw::ApplicationWindow::builder()
            .application(&app.gtk)
            .title("Kandong")
            .width_request(WIDTH)
            // So the window is always as tall as what it shows.
            .resizable(false)
            .content(&toasts)
            .build();
        let context_menu = gtk::PopoverMenu::from_model(gio::MenuModel::NONE);
        context_menu.set_has_arrow(false);
        context_menu.set_halign(gtk::Align::Start);
        context_menu.set_parent(&view);

        let panel = Rc::new(Self {
            app: Rc::clone(app),
            window,
            toasts,
            css: gtk::CssProvider::new(),
            header,
            scroller,
            reading,
            rows: RefCell::default(),
            answer,
            explanation,
            questions,
            grammar,
            words,
            foot,
            progress: gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).xalign(0.0).hexpand(true).build(),
            context_menu,
            actions: gio::SimpleActionGroup::new(),
            session: RefCell::default(),
            current: Cell::new(0),
            cancel: RefCell::default(),
            is_slow: Cell::default(),
            is_editing_term: Cell::default(),
            has_spoken: Cell::default(),
            is_awaited: Cell::default(),
            was_active: Cell::default(),
            fonts: RefCell::default(),
            saved: RefCell::default(),
            statuses: RefCell::default(),
        });
        panel.add_actions();
        panel.connect();
        panel.set_colours();
        panel
    }

    fn connect(self: &Rc<Self>) {
        self.connect_buttons();
        let this = Rc::clone(self);
        self.window.connect_close_request(move |_| {
            this.close();
            glib::Propagation::Stop
        });
        let this = Rc::clone(self);
        self.window.connect_is_active_notify(move |_| this.close_if_left());
        // A menu takes the keyboard from the window. Once it is gone, either the window has it back or
        // the user is elsewhere.
        let this = Rc::clone(self);
        self.window.connect_focus_widget_notify(move |_| {
            let this = Rc::clone(&this);
            glib::timeout_add_local_once(Duration::from_millis(200), move || this.close_if_left());
        });
        let this = Rc::clone(self);
        adw::StyleManager::default().connect_dark_notify(move |_| this.set_colours());
        let this = Rc::clone(self);
        adw::StyleManager::default().connect_high_contrast_notify(move |_| this.set_colours());
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &self.css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let this = Rc::downgrade(self);
        self.app.connect_changed(move |change| _ = this.upgrade().map(|this| this.changed(change)));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = Rc::clone(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| this.pressed(key, modifiers));
        self.window.add_controller(keys);
    }

    fn set_colours(self: &Rc<Self>) {
        let palette = Palette::current();
        self.css.load_from_string(&format!(
            ".kandong-sheet {{ background: #{:06X}; border-radius: 10px; }}
             .kandong-sheet scrolledwindow > undershoot {{ background: none; }}
             .kandong-sheet flowboxchild {{ padding: 0; }}
             .kandong-reading:focus {{ outline: none; }}
             .kandong-card {{ background: alpha(currentColor, .06); border-radius: 8px; padding: 12px; }}
             .kandong-failure {{ background: alpha(#{2:06X}, .1); border-radius: 8px; padding: 12px; }}
             .kandong-table {{ background: alpha(currentColor, .03); border-radius: 6px; padding: 4px 10px; \
                               box-shadow: inset 0 0 0 1px alpha(currentColor, .12); }}
             .kandong-foot {{ border-top: 1px solid alpha(currentColor, .15); padding: 10px 16px; }}
             .kandong-word {{ padding: 6px {3}px; font-weight: normal; }}
             .kandong-level {{ padding: 4px 11px; min-width: 10px; }}
             .kandong-selected {{ background: alpha(@accent_bg_color, .15); }}
             .kandong-saved {{ color: #{1:06X}; }}
             .kandong-corrected {{ color: #{2:06X}; }}",
            palette.sheet(),
            palette.saved(),
            palette.corrected(),
            words::ROW_PADDING,
        ));
        self.draw_rows();
        self.draw_grammar();
        self.draw_words();
        self.draw_foot();
    }

    fn changed(self: &Rc<Self>, change: Change) {
        if change == Change::Settings {
            self.statuses.borrow_mut().clear();
        }
        // What is hidden is drawn afresh when it is next shown.
        if !self.window.is_visible() {
            return;
        }
        match change {
            Change::Settings => self.draw(),
            Change::Workspace => {
                let saved = Rc::new(self.app.workspace().saved_words());
                if **self.saved.borrow() != *saved {
                    self.rows.borrow().iter().for_each(|row| row.set_saved(&saved));
                    *self.saved.borrow_mut() = saved;
                    self.draw_words();
                }
                if !self.is_editing_term.get() && self.session.borrow().selected.is_some() {
                    self.draw_foot();
                }
            }
            Change::History => {}
        }
    }

    fn pressed(self: &Rc<Self>, key: Key, modifiers: ModifierType) -> glib::Propagation {
        let held = modifiers
            & (ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK | ModifierType::SHIFT_MASK);
        // An open menu, or the fields of a Term, have the keyboard to themselves.
        if self.has_open_menu() {
            return glib::Propagation::Proceed;
        }
        if self.is_editing_term.get() && key == Key::Escape {
            self.stop_editing_term();
            return glib::Propagation::Stop;
        }
        if self.focus_is_in(gtk::Entry::static_type()) {
            return glib::Propagation::Proceed;
        }
        if held == ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK && key.to_lower() == Key::c {
            let translation = self.session.borrow().translation.clone();
            self.copy(&translation);
            return glib::Propagation::Stop;
        }
        // Space presses a button, or opens a fold, that Tab has reached.
        let on_control = self.focus_is_in(gtk::Button::static_type()) || self.focus_is_in(gtk::Expander::static_type());
        if !held.is_empty() || on_control && key == Key::space {
            return glib::Propagation::Proceed;
        }
        let is_long = self.session.borrow().is_long();
        match key.to_lower() {
            Key::Left => self.step(-1),
            Key::Right => self.step(1),
            Key::Up if is_long => self.step_passage(-1),
            Key::Down if is_long => self.step_passage(1),
            Key::space => self.say(),
            Key::s => self.save(),
            Key::e => self.ask(Ask::Explain { part: self.part_to_explain(), regenerate: false }, None),
            Key::r => self.ask(Ask::Flip, None),
            Key::p => self.header.pin.set_active(!self.header.pin.is_active()),
            // Esc first lets go of a selected word, then closes.
            Key::Escape if self.session.borrow().selected.is_some() => self.select(None),
            Key::Escape => self.close(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn focus_is_in(&self, kind: glib::Type) -> bool {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        focus.is_some_and(|focus| focus.type_().is_a(kind) || focus.ancestor(kind).is_some())
    }

    /// An open menu has the keyboard to itself, and the window counts as inactive meanwhile. The
    /// badge's is asked by itself, as its items, and the focus with them, go when it is filled again.
    fn has_open_menu(&self) -> bool {
        self.header.badge.is_active() || self.context_menu.is_visible() || self.focus_is_in(gtk::Popover::static_type())
    }

    fn close_if_left(&self) {
        if self.window.is_active() {
            self.was_active.set(true);
        }
        let is_here = !self.was_active.get() || self.window.is_active() || self.has_open_menu();
        if self.window.is_visible() && !is_here && !self.header.pin.is_active() {
            self.close();
        }
    }

    fn close(&self) {
        // Anything still being asked is no longer wanted.
        self.cancel.borrow().cancel();
        self.current.set(self.current.get() + 1);
        self.is_awaited.set(false);
        self.window.set_visible(false);
        self.was_active.set(false);
        if self.has_spoken.take() {
            // Saying nothing stops what is being said.
            _ = system::say("");
        }
    }

    /// Clears the panel for another Lookup and returns its number.
    fn begin(self: &Rc<Self>, session: Session) -> u64 {
        self.cancel.replace(Cancel::default()).cancel();
        let id = self.current.get() + 1;
        self.current.set(id);
        let may_ask_login = !session::asks_about_level(&self.app.settings());
        *self.session.borrow_mut() = Session { may_ask_login, ..session };
        *self.saved.borrow_mut() = Rc::new(self.app.workspace().saved_words());
        self.is_slow.set(false);
        self.is_editing_term.set(false);
        self.draw();
        self.scroller.vadjustment().set_value(0.0);
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(this) = this.upgrade().filter(|this| this.is_current(id)) else { return };
            if this.session.borrow().status == Status::Reading {
                this.is_slow.set(true);
                this.draw();
            }
        });
        id
    }

    /// Gives the Reading the keyboard, without scrolling to it.
    fn focus_reading(&self) {
        let viewport = self.scroller.child().and_downcast::<gtk::Viewport>();
        viewport.iter().for_each(|viewport| viewport.set_scroll_to_focus(false));
        self.reading.grab_focus();
        viewport.iter().for_each(|viewport| viewport.set_scroll_to_focus(true));
    }

    fn is_current(&self, id: u64) -> bool {
        self.current.get() == id
    }

    fn set_status(self: &Rc<Self>, status: Status) {
        self.session.borrow_mut().status = status;
        self.draw();
    }

    /// Shows the panel with its Reading, or after a moment without. GNOME places a window by its first
    /// height: one that grows while it is being placed runs off the bottom of the screen.
    fn present_when_drawn(&self) {
        if self.window.is_visible() {
            self.present();
        } else {
            self.is_awaited.set(true);
        }
    }

    fn present(&self) {
        self.is_awaited.set(false);
        // Leaves room on the screen for the header and the word card.
        let monitor = gdk::Display::default().and_then(|d| d.monitors().item(0)).and_downcast::<gdk::Monitor>();
        let screen = monitor.map_or(900, |monitor| monitor.geometry().height());
        self.scroller.set_max_content_height((screen * 11 / 20).clamp(200, 700));
        self.window.present();
        self.focus_reading();
    }

    /// Tells a screen reader that something the user is waiting for has come.
    fn announce(&self, message: &str) {
        self.reading.announce(message, gtk::AccessibleAnnouncementPriority::Medium);
    }

    fn say_briefly(&self, message: &str) {
        // High, so that it takes the place of one still showing.
        let toast = adw::Toast::builder().title(glib::markup_escape_text(message)).timeout(3);
        self.toasts.add_toast(toast.priority(adw::ToastPriority::High).build());
    }

    fn copy(&self, text: &str) {
        if !text.is_empty() {
            self.window.clipboard().set_text(text);
            self.say_briefly("Copied");
        }
    }

    fn open_ai(&self, backend: Option<&str>) {
        self.app.show_window(Tab::Ai, backend);
    }

    fn fonts(&self, style: Style) -> Rc<Fonts> {
        let typeface = self.app.settings().typeface;
        let mut fonts = self.fonts.borrow_mut();
        if fonts.as_ref().is_none_or(|(made, ..)| *made != typeface) {
            let make = |style| Rc::new(Fonts::new(style, typeface, self.window.pango_context()));
            *fonts = Some((typeface, make(Style::SHORT), make(Style::PASSAGE)));
        }
        match &*fonts {
            Some((_, short, _)) if style == Style::SHORT => Rc::clone(short),
            Some((_, _, passage)) => Rc::clone(passage),
            None => unreachable!("made above"),
        }
    }

    /// Asks every Backend whether it can answer, for the menu and for what to offer after an error.
    fn check_backends(self: &Rc<Self>) {
        for config in self.app.settings().backends {
            let this = Rc::clone(self);
            glib::spawn_future_local(async move {
                let id = config.id.clone();
                let Ok(status) = gio::spawn_blocking(move || ai::backend(&config).status()).await else { return };
                let old = this.statuses.borrow_mut().insert(id, status.clone());
                if old.as_ref() != Some(&status) && this.window.is_visible() {
                    this.draw_header();
                    this.draw_failures();
                }
            });
        }
    }

    /// Says the word, or the whole text, with the desktop's speech service.
    fn say(&self) {
        let text = {
            let session = self.session.borrow();
            session.word().map_or_else(|| session.analysis.source.clone(), |word| word.text.clone())
        };
        self.say_text(&text);
    }

    fn say_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.has_spoken.set(true);
        if let Err(error) = system::say(text) {
            self.say_briefly(&error);
        }
    }

    /// What the menus do, as `panel.…`.
    fn add_actions(self: &Rc<Self>) {
        let add = |name: &str, takes_text: bool, act: fn(&Rc<Self>, &str)| {
            let action = gio::SimpleAction::new(name, takes_text.then_some(glib::VariantTy::STRING));
            let this = Rc::downgrade(self);
            action.connect_activate(move |_, text| {
                let Some(this) = this.upgrade() else { return };
                // Once the menu is gone, so that what it does finds the keyboard where it was.
                let text = text.and_then(|text| text.get::<String>()).unwrap_or_default();
                glib::idle_add_local_once(move || act(&this, &text));
            });
            self.actions.add_action(&action);
        };
        add("regenerate", false, |this, _| this.ask(Ask::Regenerate, None));
        add("try", true, |this, id| {
            let config = this.app.settings().backend(id).cloned();
            config.into_iter().for_each(|config| this.try_with(config));
        });
        add("make-default", true, |this, id| this.app.update_settings(|settings| settings.default_backend = id.to_owned()));
        add("ai", false, |this, _| this.open_ai(None));
        // Without the error on show, as a server's can quote the text.
        add("report", false, |_, _| open_url(&system::feedback_url(None)));
        add("say", true, |this, text| this.say_text(text));
        add("copy", true, |this, text| this.copy(text));
        add("save", false, |this, _| this.save());
        add("term", false, |this, _| this.edit_term());
        add("explain", false, |this, _| this.ask(Ask::Explain { part: None, regenerate: false }, None));
        self.window.insert_action_group("panel", Some(&self.actions));
    }
}
