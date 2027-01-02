//! The Result panel. In this prototype the Reading is real; the Translation and Explanation are canned.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use kandong_core::analysis::{OfflineAnalysis, Segment};
use kandong_core::reading::{Layout, Style};
use windows::Win32::Foundation::HWND;
use windows_canvas::{Canvas as Drawing, Invalidator};
use windows_reactor::*;

use crate::frame::{self, Event};
use crate::selection::{Method, Selection};
use crate::typeset::{self, Fonts, Palette, paragraph_height};

pub const WIDTH: f64 = 480.0;
const PADDING: f64 = 16.0;
const HEADER: f64 = 40.0;
const INNER: f64 = WIDTH - PADDING * 2.0;
/// A swap chain can't be taller than this, and long text will be Passages, each with its own.
const LONGEST_TEXT: usize = 600;

const CANNED_TRANSLATION: &str = "The Translation will appear here. This prototype has no Backend.";
const CANNED_EXPLANATION: &str = "The Explanation will appear here: how the sentence is built, and what each part does in it.";
const HINT: &str = "Select some Chinese, then tap right Ctrl.";

/// A Lookup, read and analysed.
#[derive(Debug)]
pub struct Lookup {
    pub id: u64,
    pub selection: Selection,
    pub analysis: OfflineAnalysis,
}

#[derive(Clone)]
pub struct Input {
    pub lookup: Option<Arc<Lookup>>,
    pub fonts: Rc<Fonts>,
    /// The test that opens and closes the panel many times does without the keyboard.
    pub takes_focus: bool,
}

impl PartialEq for Input {
    fn eq(&self, other: &Self) -> bool {
        self.lookup.as_ref().map(|l| l.id) == other.lookup.as_ref().map(|l| l.id)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Message {
    Key(VirtualKey),
    Select(Option<usize>),
    Save,
    Say,
    Explain,
    Close,
    Left,
    Scheme(ColorScheme),
    Placed,
}

/// What is drawn, shared with the canvas.
struct Sheet {
    layout: Layout,
    segments: Vec<Segment>,
    selected: Option<usize>,
    saved: HashSet<String>,
    palette: Palette,
}

pub struct Panel {
    sheet: Rc<RefCell<Sheet>>,
    drawing: Invalidator,
    /// One window for every Lookup, hidden between them.
    window: Rc<Cell<HWND>>,
    content: ElementRef<Border>,
    scroller: ElementRef<ScrollView>,
    explains: bool,
    note: Option<&'static str>,
    closing: bool,
}

impl Panel {
    fn words(&self) -> Vec<usize> {
        self.sheet.borrow().segments.iter().enumerate().filter(|(_, s)| s.is_word()).map(|(index, _)| index).collect()
    }

    fn step(&mut self, by: isize) -> Option<usize> {
        let words = self.words();
        let last = words.len().checked_sub(1)?;
        let current = self.sheet.borrow().selected.and_then(|selected| words.iter().position(|w| *w == selected));
        let position = match current {
            Some(position) => position.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        Some(words[position])
    }

    fn select(&mut self, selected: Option<usize>, context: &ComponentContext<Self>) {
        self.sheet.borrow_mut().selected = selected;
        self.note = None;
        if let Some(index) = selected {
            let text = spoken(&self.sheet.borrow().segments[index]);
            _ = self.content.request_notification(AutomationNotification::new(text));
        }
        self.drawing.invalidate();
        self.place(context);
    }

    fn selected_word(&self) -> Option<Segment> {
        let sheet = self.sheet.borrow();
        sheet.selected.map(|index| sheet.segments[index].clone())
    }

    fn height(&self, input: &Input) -> f64 {
        let reading = self.sheet.borrow().layout.height;
        let mut height = HEADER + PADDING * 2.0;
        height += if reading > 0.0 {
            reading + 12.0 + paragraph_height(CANNED_TRANSLATION, 14.0, INNER) + 12.0 + 32.0
        } else {
            paragraph_height(HINT, 14.0, INNER)
        };
        if self.explains {
            height += 12.0 + paragraph_height(CANNED_EXPLANATION, 14.0, INNER);
        }
        if let Some(word) = self.selected_word() {
            height += card_height(&word);
        }
        let tallest = input.lookup.as_ref().map_or(600.0, |lookup| frame::tallest(lookup.selection.bounds));
        height.clamp(120.0, tallest.max(120.0))
    }

    /// Fits the window to what it shows, beside the selection.
    fn place(&self, context: &ComponentContext<Self>) {
        let Some(anchor) = context.input().lookup.as_ref().map(|lookup| lookup.selection.bounds) else { return };
        let height = self.height(context.input());
        _ = context.run_window(move |window| {
            frame::place(HWND(window.as_raw()), anchor, WIDTH, height);
            Message::Placed
        });
    }

    fn close(&mut self, gives_back: bool, context: &ComponentContext<Self>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        if gives_back && let Some(lookup) = &context.input().lookup {
            // While the panel still has the keyboard, which is what lets Kandong give it away.
            frame::give_back(lookup.selection.window);
        }
        frame::hide(self.window.get());
    }

    fn open(&mut self, context: &ComponentContext<Self>) {
        let input = context.input();
        let segments = input.lookup.as_ref().map(|l| l.analysis.segments.clone()).unwrap_or_default();
        let has_words = segments.iter().any(Segment::is_word);
        {
            let mut sheet = self.sheet.borrow_mut();
            sheet.layout = if has_words { Layout::new(&segments, INNER, Style::SHORT, &*input.fonts) } else { Layout::default() };
            sheet.segments = if has_words { segments } else { vec![] };
            sheet.selected = None;
        }
        (self.explains, self.note, self.closing) = (false, None, false);
        self.drawing.invalidate();
        self.place(context);
        _ = self.scroller.request_scroll_to(0.0, 0.0, false, |_| {});
        _ = self.content.request_focus();
        let takes_focus = input.takes_focus;
        let asked_from = input.lookup.as_ref().map_or(0, |lookup| lookup.selection.window);
        _ = context.run_window(move |window| {
            let window = HWND(window.as_raw());
            if !frame::still_at(asked_from, window) {
                eprintln!("The user has gone elsewhere, so the panel stays away");
                return Message::Placed;
            }
            frame::show(window);
            if takes_focus && !frame::focus(window) {
                eprintln!("The panel didn't get the keyboard");
            }
            Message::Placed
        });
    }
}

/// How a screen reader says a word.
fn spoken(word: &Segment) -> String {
    let gloss = word.gloss();
    if gloss.is_empty() {
        format!("{}, {}", word.text, word.pinyin())
    } else {
        format!("{}, {}, {gloss}", word.text, word.pinyin())
    }
}

fn facts(word: &Segment) -> String {
    let level = word.hsk_level.map(|level| if level == 7 { "HSK 7–9".to_owned() } else { format!("HSK {level}") });
    let others = &word.alternative_readings[..word.alternative_readings.len().min(3)];
    let others = (!others.is_empty()).then(|| format!("also {}", others.join(", ")));
    level.into_iter().chain(others).collect::<Vec<_>>().join("  ·  ")
}

fn gloss(word: &Segment) -> String {
    if word.definitions.is_empty() { word.gloss() } else { word.definitions[..word.definitions.len().min(4)].join("; ") }
}

fn card_height(word: &Segment) -> f64 {
    let gloss = gloss(word);
    let gloss = if gloss.is_empty() { 0.0 } else { paragraph_height(&gloss, 14.0, INNER).min(76.0) + 8.0 };
    let facts = if facts(word).is_empty() { 0.0 } else { 18.0 + 8.0 };
    1.0 + 24.0 + 42.0 + 8.0 + facts + gloss + 32.0
}

fn brush(hex: u32) -> Color {
    Color { a: 255, r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 }
}

/// Reactor ends the app over a size that isn't a plain positive number, so none gets that far.
fn size(value: f64) -> f64 {
    if value.is_finite() { value.clamp(0.0, 16_000.0) } else { 0.0 }
}

impl Component for Panel {
    type Input = Input;
    type Message = Message;

    fn create(_input: &Input, context: &ComponentContext<Self>) -> Self {
        let sheet = Sheet {
            layout: Layout::default(),
            segments: vec![],
            selected: None,
            saved: HashSet::new(),
            palette: Palette { dark: false },
        };
        let mut panel = Self {
            sheet: Rc::new(RefCell::new(sheet)),
            drawing: Invalidator::new(),
            window: Rc::default(),
            content: ElementRef::new(),
            scroller: ElementRef::new(),
            explains: false,
            note: None,
            closing: false,
        };
        let (sender, kept) = (context.sender(), Rc::clone(&panel.window));
        _ = context.run_window(move |window| {
            let window = HWND(window.as_raw());
            kept.set(window);
            let listens = frame::strip(window, move |event| {
                _ = sender.send(match event {
                    Event::Left => Message::Left,
                    Event::Close => Message::Close,
                });
            });
            assert!(listens, "Windows wouldn't let the panel hear when it is left");
            Message::Placed
        });
        panel.open(context);
        panel
    }

    fn input_changed(&mut self, _input: &Input, context: &ComponentContext<Self>) {
        self.open(context);
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Key(VirtualKey::LEFT) => {
                let word = self.step(-1);
                self.select(word, context);
            }
            Message::Key(VirtualKey::RIGHT) => {
                let word = self.step(1);
                self.select(word, context);
            }
            Message::Key(VirtualKey::SPACE) | Message::Say => self.note = Some("Speech comes later."),
            Message::Key(VirtualKey::S) | Message::Save => {
                if let Some(word) = self.selected_word() {
                    let saved = &mut self.sheet.borrow_mut().saved;
                    if !saved.remove(&word.text) {
                        saved.insert(word.text);
                    }
                }
                self.drawing.invalidate();
            }
            Message::Key(VirtualKey::E) | Message::Explain => {
                self.explains = !self.explains;
                self.place(context);
            }
            // Esc first lets go of a selected word, then closes.
            Message::Key(VirtualKey::ESCAPE) if self.sheet.borrow().selected.is_some() => self.select(None, context),
            Message::Key(VirtualKey::ESCAPE) | Message::Close => self.close(true, context),
            // Unless a new Lookup has since brought the panel back.
            Message::Left if context.input().takes_focus && !frame::has_keyboard(self.window.get()) => self.close(false, context),
            Message::Select(word) => self.select(word, context),
            Message::Scheme(scheme) => {
                self.sheet.borrow_mut().palette.dark = scheme == ColorScheme::Dark;
                self.drawing.invalidate();
            }
            Message::Key(_) | Message::Left | Message::Placed => {}
        }
    }

    fn view(&self, input: &Input, context: &mut ViewContext<Self>) -> View {
        context.window_title("Kandong");
        context.window_visuals(
            WindowVisuals::new()
                .always_on_top(true)
                .minimizable(false)
                .maximizable(false)
                .client_size(WIDTH, 240.0)
                .initial_position(ScreenPoint { x: frame::OFF_SCREEN, y: frame::OFF_SCREEN }),
        );
        context.on_color_scheme(context.callback(Message::Scheme));

        let palette = self.sheet.borrow().palette;
        let sender = context.sender();
        let keys = RoutedCallback::new(move |event: KeyEventInfo| {
            let ours = event.modifiers == InputModifiers::NONE
                && [VirtualKey::LEFT, VirtualKey::RIGHT, VirtualKey::SPACE, VirtualKey::S, VirtualKey::E, VirtualKey::ESCAPE]
                    .contains(&event.key);
            ours && sender.send(Message::Key(event.key))
        });

        let foot: View = match self.selected_word() {
            Some(word) => self.card(&word, palette, context),
            None => View::from(Border::new()),
        };
        Border::new()
            .element_ref(&self.content)
            .is_tab_stop(true)
            .automation_name("Kandong Result")
            .background(brush(palette.sheet()))
            .on_preview_key_down(keys)
            .content(Grid::new().rows([GridLength::Auto, GridLength::STAR, GridLength::Auto]).children((
                self.header(input, palette, context),
                ScrollView::new().element_ref(&self.scroller).grid_row(1).content(self.content(input, palette, context)),
                Border::new().grid_row(2).content(foot),
            )))
            .into()
    }
}

impl Panel {
    fn header(&self, input: &Input, palette: Palette, context: &ViewContext<Self>) -> View {
        let source = match input.lookup.as_ref().and_then(|lookup| lookup.selection.method) {
            Some(Method::Automation) => "Selection",
            Some(Method::Copy) => "Selection, copied",
            None => "Nothing selected",
        };
        Grid::new()
            .height(HEADER)
            .columns([GridLength::STAR, GridLength::Auto])
            .children((
                TextBlock::new()
                    .text(source)
                    .font_size(13.0)
                    .foreground(brush(palette.secondary()))
                    .vertical_alignment(VerticalAlignment::Center)
                    .margin(Thickness::new(PADDING, 0.0, 0.0, 0.0)),
                Button::new()
                    .grid_column(1)
                    .style(ButtonStyle::Subtle)
                    .automation_name("Close")
                    .margin(Thickness::xy(6.0, 0.0))
                    .vertical_alignment(VerticalAlignment::Center)
                    .on_click(context.message(Message::Close))
                    .content(TextBlock::new().text("\u{E711}").font_family("Segoe Fluent Icons").font_size(11.0)),
            ))
            .into()
    }

    fn content(&self, input: &Input, palette: Palette, context: &ViewContext<Self>) -> View {
        let paragraph = |text: &str| {
            TextBlock::new().text(text).font_size(14.0).foreground(brush(palette.text())).text_wrapping(TextWrapping::Wrap)
        };
        let has_reading = self.sheet.borrow().layout.height > 0.0;
        if !has_reading {
            return paragraph(HINT).margin(PADDING).into();
        }
        let explanation: View = if self.explains { paragraph(CANNED_EXPLANATION).into() } else { Border::new().into() };
        StackPanel::new()
            .spacing(12.0)
            .margin(PADDING)
            .children((
                self.reading(input, context),
                paragraph(CANNED_TRANSLATION),
                Button::new().height(32.0).on_click(context.message(Message::Explain)).content(if self.explains {
                    "Hide Explanation (E)"
                } else {
                    "Explain (E)"
                }),
                explanation,
            ))
            .into()
    }

    /// The Reading, drawn whole, under one see-through label a word for screen readers.
    fn reading(&self, input: &Input, context: &ViewContext<Self>) -> View {
        let sheet = self.sheet.borrow();
        let height = size(sheet.layout.height);
        let (drawn, fonts) = (Rc::clone(&self.sheet), Rc::clone(&input.fonts));
        let drawing = Drawing::invalidated(&self.drawing, move |frame| {
            let sheet = drawn.borrow();
            frame.clear(typeset::color(sheet.palette.sheet()));
            typeset::draw(frame, &sheet.layout, &sheet.segments, &fonts, sheet.palette, sheet.selected, &sheet.saved)
        })
        .on_error(|error| eprintln!("Drawing failed: {error:?}"));
        let words = sheet.layout.items.iter().filter_map(|item| {
            let word = &sheet.segments[item.segment?];
            Some(View::from(
                TextBlock::new()
                    .text(&word.original)
                    .opacity(0.0)
                    .automation_name(spoken(word))
                    .is_hit_test_visible(false)
                    .canvas_left(size(item.frame.x))
                    .canvas_top(size(item.frame.y))
                    .width(size(item.frame.width))
                    .height(size(item.frame.height)),
            ))
        });
        let (pressed, sender) = (Rc::clone(&self.sheet), context.sender());
        Border::new()
            .width(INNER)
            .height(height)
            .on_pointer_pressed(Callback::new(move |at: PointerEventInfo| {
                let sheet = pressed.borrow();
                let word = sheet.layout.word_at(at.x, at.y);
                let word = if word == sheet.selected { None } else { word };
                drop(sheet);
                _ = sender.send(Message::Select(word));
            }))
            .content(Grid::new().children((
                Border::new().width(INNER).height(height).content(drawing),
                Canvas::new().children(words.collect::<Vec<_>>()),
            )))
            .into()
    }

    fn card(&self, word: &Segment, palette: Palette, context: &ViewContext<Self>) -> View {
        let saved = self.sheet.borrow().saved.contains(&word.text);
        let secondary = |text: String| TextBlock::new().text(text).font_size(13.0).foreground(brush(palette.secondary()));
        let pinyin = word.syllables.iter().enumerate().map(|(index, syllable)| {
            keyed(
                index as u64,
                TextBlock::new()
                    .text(&syllable.text)
                    .font_size(16.0)
                    .font_weight(FontWeight::MEDIUM)
                    .foreground(brush(palette.tone(syllable.tone)))
                    .vertical_alignment(VerticalAlignment::Center),
            )
        });
        let (facts, gloss) = (facts(word), gloss(word));
        let button = |label: &str, message| Button::new().height(32.0).on_click(context.message(message)).content(label);
        let facts: View = if facts.is_empty() {
            Border::new().into()
        } else {
            secondary(facts).margin(Thickness::new(0.0, 0.0, 0.0, 8.0)).into()
        };
        Border::new()
            .border_brush(brush(palette.line()))
            .border_thickness(Thickness::new(0.0, 1.0, 0.0, 0.0))
            .padding(Thickness::xy(PADDING, 12.0))
            .content(
                StackPanel::new().children((
                    StackPanel::new().orientation(Orientation::Horizontal).spacing(10.0).height(42.0).children((
                        TextBlock::new().text(&word.original).font_size(30.0).foreground(brush(palette.text())),
                        StackPanel::new().orientation(Orientation::Horizontal).spacing(5.0).keyed_children(pinyin),
                    )),
                    Border::new().height(8.0),
                    facts,
                    TextBlock::new()
                        .text(gloss)
                        .font_size(14.0)
                        .foreground(brush(palette.text()))
                        .text_wrapping(TextWrapping::Wrap)
                        .max_lines(4)
                        .margin(Thickness::new(0.0, 0.0, 0.0, 8.0)),
                    StackPanel::new().orientation(Orientation::Horizontal).spacing(8.0).children((
                        button(if saved { "Saved (S)" } else { "Save (S)" }, Message::Save),
                        button("Say (Space)", Message::Say),
                        secondary(self.note.unwrap_or("← → words").to_owned()).vertical_alignment(VerticalAlignment::Center),
                    )),
                )),
            )
            .into()
    }
}

/// The text looked up, cut to what one drawing can hold.
pub fn cut(text: &str) -> String {
    text.chars().take(LONGEST_TEXT).collect()
}
