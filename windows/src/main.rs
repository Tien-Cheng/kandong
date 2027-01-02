//! Kandong for Windows: the prototype of the Result panel (ADR 0013).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg(windows)]

mod bridge;
mod clipboard;
mod frame;
mod panel;
mod render;
mod selection;
mod stress;
mod trigger;
mod typeset;

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::reading::Style;
use kandong_core::segmenter::JiebaSegmenter;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_reactor::{
    App, Application, ApplicationContext, ApplicationView, ApplicationViewContext, Menu, MenuItem, NotifyIcon,
};
use windows_text::FontCollection;

use panel::{Input, Lookup, Panel};
use typeset::Fonts;

/// A file shipped beside the app, or in the repository when run from it.
pub fn resource(path: &str) -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(path))).filter(|p| p.exists());
    beside.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join(path))
}

pub fn analyzer() -> std::io::Result<OfflineAnalyzer> {
    let read = |name: &str| std::fs::read_to_string(resource(&format!("Data/{name}")));
    let (dict, hsk) = (read("cedict_ts.u8")?, read("hsk.tsv")?);
    Ok(OfflineAnalyzer::new(CeDict::parse(&dict, &[]), HskTable::parse(&hsk), Box::new(JiebaSegmenter::new())))
}

pub fn fonts(style: Style) -> Fonts {
    let kai = std::fs::read(resource("Data/LXGWWenKaiLite-Regular.ttf")).ok();
    let kai = kai.and_then(|data| FontCollection::from_data([data.as_slice()]).ok());
    Fonts::new(style, kai.as_ref())
}

pub enum Message {
    LookedUp(Arc<Lookup>),
    Quit,
}

struct Kandong {
    lookup: Option<Arc<Lookup>>,
    fonts: Rc<Fonts>,
}

/// Reads and analyses each selection on a thread of its own, as other apps may be slow to answer.
fn watch_selections() {
    let (tapped, taps) = mpsc::channel();
    trigger::watch(tapped);
    std::thread::spawn(move || {
        let (reader, analyzer) = match (selection::Reader::new(), analyzer()) {
            (Ok(reader), Ok(analyzer)) => (reader, analyzer),
            (reader, analyzer) => {
                eprintln!("Kandong can't look anything up: {:?} {:?}", reader.err(), analyzer.err());
                return;
            }
        };
        for (id, window) in (1..).zip(taps) {
            let start = std::time::Instant::now();
            let Some(selection) = reader.read(window) else {
                eprintln!("Lookup {id}: the user has gone elsewhere");
                continue;
            };
            let read = start.elapsed();
            let analysis = analyzer.analyze(&panel::cut(&selection.text));
            eprintln!(
                "Lookup {id}: {:?}, {} characters at {:?}, read in {read:?}, ready in {:?}",
                selection.method,
                selection.text.chars().count(),
                selection.bounds,
                start.elapsed()
            );
            bridge::send(Message::LookedUp(Arc::new(Lookup { id, selection, analysis })));
        }
    });
}

impl Application for Kandong {
    type Input = ();
    type Message = Message;

    fn create(_: &(), context: &ApplicationContext<Self>) -> Self {
        let sender = context.sender();
        bridge::open(move |message| _ = sender.send(message));
        match stress::requested() {
            Some(times) => stress::start(times),
            None => watch_selections(),
        }
        Self { lookup: None, fonts: Rc::new(fonts(Style::SHORT)) }
    }

    fn update(&mut self, message: Message, context: &ApplicationContext<Self>) {
        match message {
            Message::LookedUp(lookup) => {
                // Later Lookups reach the same window, which shows itself once it is in place.
                if self.lookup.replace(lookup).is_none() {
                    context.show_window("panel");
                }
            }
            Message::Quit => context.exit(),
        }
    }

    fn view(&self, _: &(), context: &ApplicationViewContext<Self>) -> ApplicationView {
        let input =
            Input { lookup: self.lookup.clone(), fonts: Rc::clone(&self.fonts), takes_focus: stress::requested().is_none() };
        let quit = context.callback(|_| Message::Quit);
        ApplicationView::new().window::<Panel>("panel", input).notify_icon(
            "tray",
            NotifyIcon::new(resource("windows/assets/kandong.ico"))
                .tooltip("Kandong: select Chinese, then tap right Ctrl")
                .menu(Menu::new([MenuItem::item("quit", "Quit Kandong")], quit)),
        )
    }
}

fn main() {
    // The app's own manifest will say this; a second time is refused, harmlessly.
    _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if render::requested() {
        return render::run();
    }
    App::run_application::<Kandong>(()).unwrap();
}
