//! The Result panel: the Reading, the Translation, an Explanation on request and a card for one word.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use futures_channel::mpsc;
use futures_util::StreamExt;
use gtk::gdk::{Key, ModifierType};
use gtk::{gdk, gio, glib};
use kandong_core::analysis::{OfflineAnalysis, Segment};
use kandong_core::reading::{Layout, Style};
use kandong_core::text::has_han;

use crate::app::App;
use crate::backend::{self, Backend, Request};
use crate::reading::{self, Fonts, Palette};
use crate::store;
use crate::workspace::Workspace;
use crate::{Lookup, capture};

const WIDTH: i32 = 480;
const PADDING: i32 = 16;
const INNER: i32 = WIDTH - PADDING * 2;
/// Each Passage is a few widgets, and a whole web page selected by mistake would be thousands.
const LONGEST_TEXT: usize = 5_000;

const NO_BACKEND: &str = "No Translation: no Backend is set up in ~/.config/kandong/backend.json. See docs/linux.md.";

/// A Passage's Reading, or the whole text's.
struct Block {
    layout: Layout,
    /// Where its segments start in the whole text's.
    start: usize,
    text: String,
    area: gtk::DrawingArea,
}

/// The Lookup on show.
#[derive(Default)]
struct Shown {
    /// What the user gave, and the Chinese being read: the same, unless it is a Reverse Lookup.
    source: String,
    chinese: String,
    reverse: bool,
    segments: Vec<Segment>,
    blocks: Vec<Block>,
    selected: Option<usize>,
    saved: HashSet<String>,
    translation: String,
}

pub struct Panel {
    app: Rc<App>,
    window: adw::ApplicationWindow,
    title: adw::WindowTitle,
    pin: gtk::ToggleButton,
    /// Takes the keyboard, so that no label does and selects its text over the user's selection.
    reading: gtk::Box,
    scroller: gtk::ScrolledWindow,
    answer: gtk::Label,
    caption: gtk::Label,
    explain: gtk::Button,
    explanation: gtk::Label,
    card: gtk::Box,
    short: Rc<Fonts>,
    passage: Rc<Fonts>,
    workspace: Workspace,
    shown: RefCell<Shown>,
    /// The Lookup being shown, so a late answer to an earlier one is dropped.
    current: Cell<u64>,
}

fn label(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().wrap(true).xalign(0.0).selectable(true).visible(false).css_classes(classes.to_vec());
    label.wrap_mode(pango::WrapMode::WordChar).width_request(INNER).max_width_chars(1).build()
}

fn folder() -> std::path::PathBuf {
    glib::user_config_dir().join("kandong")
}

impl Panel {
    pub fn new(app: &Rc<App>) -> Rc<Self> {
        let title = adw::WindowTitle::new("Kandong", "");
        let pin = gtk::ToggleButton::builder().icon_name("view-pin-symbolic").tooltip_text("Keep open (P)").build();
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&pin);

        let reading =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).focusable(true).width_request(INNER).build();
        let (answer, caption, explanation) = (label(&["body"]), label(&["caption", "dim-label"]), label(&["body"]));
        let explain = gtk::Button::builder().label("Explain (E)").halign(gtk::Align::Start).visible(false).build();
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        for side in [
            reading.upcast_ref::<gtk::Widget>(),
            answer.upcast_ref(),
            caption.upcast_ref(),
            explain.upcast_ref(),
            explanation.upcast_ref(),
        ] {
            content.append(side);
        }
        content.set_margin_start(PADDING);
        content.set_margin_end(PADDING);
        content.set_margin_top(4);
        content.set_margin_bottom(PADDING);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(560)
            .child(&content)
            .build();
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).visible(false).build();
        card.set_margin_start(PADDING);
        card.set_margin_end(PADDING);
        card.set_margin_bottom(12);

        // A plain box: libadwaita's bars measure wrapped text as if it had no width.
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        view.append(&header);
        view.append(&scroller);
        view.append(&card);
        let window = adw::ApplicationWindow::builder()
            .application(&app.gtk)
            .title("Kandong")
            .width_request(WIDTH)
            // So the window is always as tall as what it shows.
            .resizable(false)
            .content(&view)
            .build();

        let fonts = |style| Rc::new(Fonts::new(style, window.pango_context()));
        let panel = Rc::new(Self {
            app: Rc::clone(app),
            short: fonts(Style::SHORT),
            passage: fonts(Style::PASSAGE),
            workspace: Workspace::new(folder()),
            shown: RefCell::default(),
            current: Cell::new(0),
            window,
            title,
            pin,
            reading,
            scroller,
            answer,
            caption,
            explain,
            explanation,
            card,
        });
        panel.connect();
        panel
    }

    fn connect(self: &Rc<Self>) {
        let this = Rc::clone(self);
        self.explain.connect_clicked(move |_| this.toggle_explanation());
        let this = Rc::clone(self);
        self.window.connect_close_request(move |_| {
            this.close();
            glib::Propagation::Stop
        });
        let this = Rc::clone(self);
        self.window.connect_is_active_notify(move |window| {
            if !window.is_active() && !this.pin.is_active() {
                this.close();
            }
        });
        let this = Rc::clone(self);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            this.redraw();
            this.show_card();
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let this = Rc::clone(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| this.pressed(key, modifiers));
        self.window.add_controller(keys);
    }

    fn pressed(self: &Rc<Self>, key: Key, modifiers: ModifierType) -> glib::Propagation {
        let held = modifiers
            & (ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK | ModifierType::SHIFT_MASK);
        if held == ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK && key.to_lower() == Key::c {
            let shown = self.shown.borrow();
            self.window.clipboard().set_text(if shown.reverse { &shown.chinese } else { &shown.translation });
            return glib::Propagation::Stop;
        }
        // Space presses a button that Tab has reached.
        let on_button = gtk::prelude::GtkWindowExt::focus(&self.window).is_some_and(|w| w.is::<gtk::Button>());
        if !held.is_empty() || on_button && key == Key::space {
            return glib::Propagation::Proceed;
        }
        match key.to_lower() {
            Key::Left => self.step(-1),
            Key::Right => self.step(1),
            Key::space => self.say(),
            Key::s => self.save(),
            Key::e => self.toggle_explanation(),
            Key::r => self.flip(),
            Key::p => self.pin.set_active(!self.pin.is_active()),
            // Esc first lets go of a selected word, then closes.
            Key::Escape if self.shown.borrow().selected.is_some() => self.select(None),
            Key::Escape => self.close(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn close(&self) {
        // Anything still being asked is no longer wanted.
        self.current.set(self.current.get() + 1);
        self.window.set_visible(false);
    }

    /// Clears the panel for another Lookup and returns its number.
    fn start(&self, title: &str) -> u64 {
        self.current.set(self.current.get() + 1);
        self.title.set_subtitle(title);
        *self.shown.borrow_mut() = Shown::default();
        while let Some(child) = self.reading.first_child() {
            self.reading.remove(&child);
        }
        for widget in [self.answer.upcast_ref::<gtk::Widget>(), self.caption.upcast_ref(), self.explanation.upcast_ref()] {
            widget.set_visible(false);
        }
        self.explain.set_visible(false);
        self.explain.set_label("Explain (E)");
        self.card.set_visible(false);
        self.current.get()
    }

    fn is_current(&self, id: u64) -> bool {
        self.current.get() == id
    }

    fn say_in(label: &gtk::Label, text: &str) {
        label.set_text(text);
        label.set_visible(!text.is_empty());
    }

    fn present(&self) {
        self.window.present();
        self.reading.grab_focus();
    }

    /// Looks up text from the main window. `backend` is a `BackendConfig::id`; `None` is the Default one.
    pub fn look_up_text(self: Rc<Self>, text: &str, _source: store::Source, _backend: Option<&str>) {
        self.open(Lookup::Text(text.to_owned()), false);
    }

    /// Shows a History entry with its saved Translation, without asking a Backend.
    pub fn reopen(self: Rc<Self>, entry: &store::Entry) {
        self.open(Lookup::Text(entry.text.clone()), false);
    }

    pub fn open(self: Rc<Self>, source: Lookup, _local: bool) {
        glib::spawn_future_local(async move {
            match source {
                Lookup::Text(text) => {
                    self.start("");
                    self.present();
                    self.look_up(text, "Other app", false).await;
                }
                Lookup::Selection => {
                    let id = self.start("Selection");
                    self.present();
                    self.wait_for_keyboard().await;
                    let text = self.window.primary_clipboard().read_text_future().await.ok().flatten().unwrap_or_default();
                    if !self.is_current(id) {
                    } else if text.trim().is_empty() {
                        Self::say_in(
                            &self.answer,
                            "Nothing is selected. Some apps don't share their selection: copy the text and look up the clipboard instead.",
                        );
                    } else {
                        self.look_up(text.into(), "Selection", false).await;
                    }
                }
                Lookup::Clipboard => {
                    let id = self.start("Clipboard");
                    self.present();
                    self.wait_for_keyboard().await;
                    let clipboard = self.window.clipboard();
                    if clipboard.formats().contain_mime_type("image/png")
                        && !clipboard.formats().contains_type(glib::Type::STRING)
                    {
                        let picture = clipboard.read_texture_future().await.ok().flatten();
                        return if self.is_current(id) {
                            self.look_up_picture(picture, "Clipboard").await
                        };
                    }
                    let text = clipboard.read_text_future().await.ok().flatten().unwrap_or_default();
                    if !self.is_current(id) {
                    } else if text.trim().is_empty() {
                        Self::say_in(&self.answer, "The clipboard has no text or picture.");
                    } else {
                        self.look_up(text.into(), "Clipboard", false).await;
                    }
                }
                Lookup::Capture => {
                    self.close();
                    let id = self.start("Screen capture");
                    match capture::region().await {
                        _ if !self.is_current(id) => {}
                        Ok(None) => {}
                        Ok(picture) => {
                            self.present();
                            self.look_up_picture(picture, "Screen capture").await;
                        }
                        Err(error) => {
                            self.present();
                            Self::say_in(&self.answer, &error);
                        }
                    }
                }
            }
        });
    }

    /// On Wayland only the app with the keyboard is told what is selected or copied.
    async fn wait_for_keyboard(&self) {
        for _ in 0..50 {
            if self.window.is_active() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
    }

    async fn look_up_picture(self: &Rc<Self>, picture: Option<gdk::Texture>, title: &str) {
        let id = self.start(title);
        let Some(picture) = picture else { return Self::say_in(&self.answer, "The picture couldn't be read.") };
        Self::say_in(&self.caption, "Reading the picture…");
        let png = picture.save_to_png_bytes();
        let text = gio::spawn_blocking(move || capture::read_text(&png))
            .await
            .unwrap_or_else(|_| Err("Reading the picture failed.".into()));
        if !self.is_current(id) {
            return;
        }
        match text {
            Ok(text) if text.is_empty() => {
                self.start(title);
                Self::say_in(&self.answer, "No text was found in the picture.");
            }
            Ok(text) => self.look_up(text, title, false).await,
            Err(error) => {
                self.start(title);
                Self::say_in(&self.answer, &error);
            }
        }
    }

    /// Chinese is read and translated; English, or anything when `flipped`, is said in Chinese.
    async fn look_up(self: &Rc<Self>, text: String, title: &str, flipped: bool) {
        let id = self.start(title);
        let text = text.trim();
        let source: String = text.chars().take(LONGEST_TEXT).collect();
        if source.len() < text.len() {
            self.title.set_subtitle(&format!("{title}, first {LONGEST_TEXT} characters"));
        }
        let reverse = flipped || !has_han(&source);
        {
            let mut shown = self.shown.borrow_mut();
            (shown.source, shown.reverse) = (source.clone(), reverse);
        }
        if !reverse && !self.read(id, source.clone()).await {
            return;
        }
        let backend = match Backend::load(&folder()) {
            Ok(Some(backend)) => backend,
            Ok(None) => return Self::say_in(&self.caption, NO_BACKEND),
            Err(error) => return Self::say_in(&self.caption, &error),
        };
        self.explain.set_visible(!reverse);
        Self::say_in(&self.caption, &format!("Translating with {}…", backend.model));
        let (context, terms) = (self.workspace.context(), self.workspace.matching_terms(&source));
        let build = if reverse { backend::reverse } else { backend::learn };
        let model = backend.model.clone();
        let reply = self.ask(id, backend, build(&source, &context, &terms), |_| {}).await;
        if !self.is_current(id) {
            return;
        }
        let wanted = if reverse { "chinese" } else { "translation" };
        let answer = match reply.and_then(|reply| Ok((backend::field(&reply, wanted)?, reply))) {
            Ok((answer, _)) if !reverse => answer,
            Ok((chinese, reply)) => {
                if !self.read(id, chinese).await {
                    return;
                }
                self.explain.set_visible(true);
                backend::field(&reply, "note").unwrap_or_default()
            }
            Err(error) => return Self::say_in(&self.caption, &error),
        };
        self.shown.borrow_mut().translation = if reverse { source } else { answer.clone() };
        Self::say_in(&self.answer, &answer);
        Self::say_in(&self.caption, &model);
    }

    /// Shows the Reading of `chinese`; false if it is no longer wanted or the dictionary is missing.
    async fn read(self: &Rc<Self>, id: u64, chinese: String) -> bool {
        let text = chinese.clone();
        let analysis = match self.app.engine().await {
            Ok(engine) => {
                gio::spawn_blocking(move || engine.offline(&text)).await.map_err(|_| "Reading the text failed.".to_owned())
            }
            Err(error) => Err(error),
        };
        if !self.is_current(id) {
            return false;
        }
        match analysis {
            Ok(analysis) => {
                self.show_reading(chinese, analysis);
                true
            }
            Err(error) => {
                Self::say_in(&self.answer, &error);
                false
            }
        }
    }

    fn show_reading(self: &Rc<Self>, chinese: String, analysis: OfflineAnalysis) {
        let parts: Vec<_> = if analysis.passages.is_empty() {
            vec![(0..analysis.segments.len(), chinese.clone())]
        } else {
            analysis.passages.iter().map(|p| (p.range(), p.passage.text.clone())).collect()
        };
        let (fonts, style) = if parts.len() == 1 { (&self.short, Style::SHORT) } else { (&self.passage, Style::PASSAGE) };
        let mut blocks = vec![];
        for (index, (range, text)) in parts.into_iter().enumerate() {
            let segments = &analysis.segments[range.clone()];
            let layout = Layout::new(segments, f64::from(INNER), style, &**fonts);
            let area = gtk::DrawingArea::builder().content_width(INNER).content_height(layout.height.ceil() as i32).build();
            area.set_accessible_role(gtk::AccessibleRole::Img);
            let words: Vec<_> = segments
                .iter()
                .map(|s| if s.is_word() { format!("{} {}", s.original, s.pinyin()) } else { s.original.clone() })
                .collect();
            area.update_property(&[gtk::accessible::Property::Label(&words.join(" "))]);

            let (this, fonts) = (Rc::downgrade(self), Rc::clone(fonts));
            area.set_draw_func(move |_, cairo, _, _| {
                let Some(this) = this.upgrade() else { return };
                let shown = this.shown.borrow();
                let Some(block) = shown.blocks.get(index) else { return };
                let selected = shown.selected.and_then(|s| s.checked_sub(block.start));
                let palette = Palette { dark: adw::StyleManager::default().is_dark() };
                reading::draw(cairo, &block.layout, &shown.segments[block.start..], &fonts, palette, selected, &shown.saved);
            });
            let click = gtk::GestureClick::new();
            let this = Rc::downgrade(self);
            click.connect_pressed(move |_, _, x, y| {
                let Some(this) = this.upgrade() else { return };
                let word = {
                    let shown = this.shown.borrow();
                    let word = shown.blocks.get(index).and_then(|b| Some(b.start + b.layout.word_at(x, y)?));
                    word.filter(|w| shown.selected != Some(*w))
                };
                this.select(word);
            });
            area.add_controller(click);
            self.reading.append(&area);
            blocks.push(Block { layout, start: range.start, text, area });
        }
        let mut shown = self.shown.borrow_mut();
        shown.saved = self.workspace.saved_words();
        (shown.chinese, shown.segments, shown.blocks) = (chinese, analysis.segments, blocks);
    }

    /// Asks on another thread, giving `on_text` the reply so far while this Lookup is on show.
    async fn ask(&self, id: u64, backend: Backend, request: Request, on_text: impl Fn(&str)) -> Result<String, String> {
        let (sender, mut texts) = mpsc::unbounded();
        let reply = gio::spawn_blocking(move || backend.ask(&request, |text| _ = sender.unbounded_send(text.to_owned())));
        while let Some(text) = texts.next().await {
            if self.is_current(id) {
                on_text(&text);
            }
        }
        reply.await.unwrap_or_else(|_| Err("Asking the Backend failed.".into()))
    }

    fn toggle_explanation(self: &Rc<Self>) {
        if !self.explain.is_visible() {
            return;
        }
        if self.explanation.is_visible() {
            self.explanation.set_visible(false);
            return self.explain.set_label("Explain (E)");
        }
        let Ok(Some(backend)) = Backend::load(&folder()) else { return };
        self.explain.set_label("Hide Explanation (E)");
        Self::say_in(&self.explanation, "Explaining…");
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let id = this.current.get();
            let request = {
                let shown = this.shown.borrow();
                let terms = this.workspace.matching_terms(&shown.chinese);
                backend::explain(&shown.chinese, &shown.translation, &this.workspace.context(), &terms)
            };
            let show = |text: &str| this.explanation.set_markup(&markup(&backend::visible(text)));
            let reply = this.ask(id, backend, request, show).await;
            if let Err(error) = reply
                && this.is_current(id)
            {
                this.explanation.set_text(&error);
            }
        });
    }

    /// Says mixed Chinese and English all in Chinese, or goes back to reading it.
    fn flip(self: &Rc<Self>) {
        let (source, reverse) = {
            let shown = self.shown.borrow();
            (shown.source.clone(), shown.reverse)
        };
        if has_han(&source) && source.contains(|c: char| c.is_ascii_alphabetic()) {
            let (this, title) = (Rc::clone(self), self.title.subtitle());
            glib::spawn_future_local(async move { this.look_up(source, &title, !reverse).await });
        }
    }

    fn step(self: &Rc<Self>, by: isize) {
        let next = {
            let shown = self.shown.borrow();
            let words: Vec<usize> = (0..shown.segments.len()).filter(|at| shown.segments[*at].is_word()).collect();
            let Some(last) = words.len().checked_sub(1) else { return };
            let at = shown.selected.and_then(|selected| words.iter().position(|w| *w == selected));
            words[at.map_or(if by < 0 { last } else { 0 }, |at| at.saturating_add_signed(by).min(last))]
        };
        self.select(Some(next));
    }

    fn redraw(&self) {
        self.shown.borrow().blocks.iter().for_each(|block| block.area.queue_draw());
    }

    fn select(self: &Rc<Self>, word: Option<usize>) {
        self.shown.borrow_mut().selected = word;
        self.redraw();
        self.show_card();
        if let Some(word) = self.selected() {
            self.scroll_to_selected();
            let spoken = format!("{}, {}, {}", word.text, word.pinyin(), word.gloss());
            self.reading.announce(&spoken, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }

    /// Keeps the word in view while stepping through a long text.
    fn scroll_to_selected(&self) {
        let shown = self.shown.borrow();
        let Some(at) = shown.selected else { return };
        let Some(block) = shown.blocks.iter().rev().find(|b| b.start <= at) else { return };
        let Some(item) = block.layout.items.iter().find(|i| i.segment == Some(at - block.start)) else { return };
        let Some(top) = block.area.compute_point(&self.reading, &gtk::graphene::Point::zero()) else { return };
        let y = f64::from(top.y()) + item.frame.y;
        self.scroller.vadjustment().clamp_page(y, y + item.frame.height);
    }

    fn selected(&self) -> Option<Segment> {
        let shown = self.shown.borrow();
        shown.selected.and_then(|at| shown.segments.get(at).cloned())
    }

    fn show_card(self: &Rc<Self>) {
        while let Some(child) = self.card.first_child() {
            self.card.remove(&child);
        }
        let word = self.selected();
        self.card.set_visible(word.is_some());
        let Some(word) = word else { return };
        self.card.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let palette = Palette { dark: adw::StyleManager::default().is_dark() };
        let pinyin: Vec<_> = word
            .syllables
            .iter()
            .map(|s| format!("<span foreground=\"#{:06X}\">{}</span>", palette.tone(s.tone), glib::markup_escape_text(&s.text)))
            .collect();
        let name = label(&[]);
        name.set_markup(&format!(
            "<span font_family=\"LXGW WenKai Lite\" size=\"24pt\">{}</span>  <span size=\"13pt\" weight=\"500\">{}</span>",
            glib::markup_escape_text(&word.original),
            pinyin.join(" ")
        ));
        name.set_visible(true);
        self.card.append(&name);

        let level = word.hsk_level.map(|level| if level == 7 { "HSK 7–9".to_owned() } else { format!("HSK {level}") });
        let others: Vec<_> = word.alternative_readings.iter().take(3).map(String::as_str).collect();
        let others = (!others.is_empty()).then(|| format!("also {}", others.join(", ")));
        let facts = label(&["caption", "dim-label"]);
        Self::say_in(&facts, &level.into_iter().chain(others).collect::<Vec<_>>().join("  ·  "));
        self.card.append(&facts);
        let gloss = label(&["body"]);
        gloss.set_lines(4);
        gloss.set_ellipsize(pango::EllipsizeMode::End);
        Self::say_in(&gloss, &word.gloss());
        self.card.append(&gloss);

        let saved = self.shown.borrow().saved.contains(&word.text);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let button = |name: &str, action: fn(&Rc<Self>)| {
            let button = gtk::Button::with_label(name);
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| _ = this.upgrade().map(|this| action(&this)));
            buttons.append(&button);
        };
        button(if saved { "Saved (S)" } else { "Save (S)" }, Self::save);
        button("Say (Space)", Self::say);
        self.card.append(&buttons);
    }

    fn save(self: &Rc<Self>) {
        let Some(word) = self.selected() else { return };
        let sentence = {
            let shown = self.shown.borrow();
            let block = shown.blocks.iter().rev().find(|b| shown.selected.is_some_and(|at| b.start <= at));
            block.map(|b| b.text.clone()).unwrap_or_default()
        };
        let today = glib::DateTime::now_local().and_then(|now| now.format("%Y-%m-%d")).unwrap_or_default();
        if let Err(error) = self.workspace.toggle_word(&word, &sentence, &today) {
            return Self::say_in(&self.caption, &format!("The word wasn't saved: {error}"));
        }
        self.shown.borrow_mut().saved = self.workspace.saved_words();
        self.redraw();
        self.show_card();
    }

    /// Says the word, or the whole text, with the desktop's speech service.
    fn say(self: &Rc<Self>) {
        let text = self.selected().map_or_else(|| self.shown.borrow().chinese.clone(), |word| word.text);
        if text.is_empty() {
            return;
        }
        if let Err(error) = crate::system::say(&text) {
            Self::say_in(&self.caption, &error);
        }
    }
}

/// The Markdown models use in an Explanation, as Pango markup: headings, bullets, bold, italics and code.
fn markup(markdown: &str) -> String {
    let inline = |text: &str| {
        let mut result = String::new();
        // An odd piece is between two marks; the last may still be waiting for its second.
        for (at, piece) in text.split("**").enumerate() {
            let mut piece = glib::markup_escape_text(&piece.replace('`', "")).to_string();
            while piece.matches('*').count() > 1 {
                piece = piece.replacen('*', "<i>", 1).replacen('*', "</i>", 1);
            }
            result += &if at % 2 == 1 { format!("<b>{piece}</b>") } else { piece };
        }
        result
    };
    let lines = markdown.lines().filter(|line| !line.trim_start().starts_with("```")).map(|line| {
        let text = line.trim_start();
        let indent = &line[..line.len() - text.len()];
        if text.starts_with('#') {
            format!("<b>{}</b>", inline(&text.trim_start_matches('#').trim().replace("**", "")))
        } else if let Some(item) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
            format!("{indent}• {}", inline(item))
        } else {
            format!("{indent}{}", inline(text))
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_markup() {
        let text = "## **Structure**\n- **还** `hái` <b> & *more*, 2 * 3\nunfinished **bold";
        assert_eq!(
            super::markup(text),
            "<b>Structure</b>\n• <b>还</b> hái &lt;b&gt; &amp; <i>more</i>, 2 * 3\nunfinished <b>bold</b>"
        );
    }
}
