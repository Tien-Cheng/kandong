//! Kandong for Linux: GTK on the shared Core (ADR 0013).
//!
//! Wayland lets no app watch the keyboard, so the desktop's own shortcuts run `kandong selection` and
//! so on. The first one stays running, and later ones hand it their Lookup.

mod backend;
mod capture;
mod panel;
mod reading;
mod workspace;

use std::cell::OnceCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;

use gtk::prelude::*;
use gtk::{gio, glib};
use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::hsk::HskTable;
use kandong_core::segmenter::JiebaSegmenter;

use panel::Panel;

const ID: &str = "com.tiencheng.kandong";
const USAGE: &str = "Usage: kandong [selection | clipboard | capture | lookup TEXT | quit]";

/// What to look up.
#[derive(Debug, PartialEq)]
enum Source {
    Selection,
    Clipboard,
    Capture,
    Text(String),
}

/// Dictionary data: beside an installed app, or in the repository when run from it.
fn data(name: &str) -> PathBuf {
    let installed =
        std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.join("share/kandong/Data").join(name)));
    installed.filter(|p| p.exists()).unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../Data")).join(name))
}

/// Takes a moment the first time, so not for the main thread.
fn analyzer() -> Result<&'static OfflineAnalyzer, String> {
    static ANALYZER: OnceLock<Result<OfflineAnalyzer, String>> = OnceLock::new();
    let load = || {
        let read = |name| std::fs::read_to_string(data(name)).map_err(|e| format!("The dictionary can't be read ({name}): {e}"));
        let (dict, hsk) = (read("cedict_ts.u8")?, read("hsk.tsv")?);
        Ok(OfflineAnalyzer::new(CeDict::parse(&dict, &[]), HskTable::parse(&hsk), Box::new(JiebaSegmenter::new())))
    };
    ANALYZER.get_or_init(load).as_ref().map_err(Clone::clone)
}

/// A command's words, or a `kandong://` link's.
fn parse(arguments: &[String]) -> Option<Source> {
    let named = |name: &str| match name {
        "selection" => Some(Source::Selection),
        "clipboard" => Some(Source::Clipboard),
        "capture" => Some(Source::Capture),
        _ => None,
    };
    match arguments {
        [] => Some(Source::Selection),
        [link] if link.starts_with("kandong:") => {
            let uri = glib::Uri::parse(link, glib::UriFlags::NONE).ok()?;
            let host = uri.host()?;
            if host != "lookup" {
                return named(&host);
            }
            let query = glib::Uri::parse(link, glib::UriFlags::ENCODED_QUERY).ok()?.query()?;
            let text = query.split('&').find_map(|pair| pair.strip_prefix("text="))?.replace('+', " ");
            Some(Source::Text(glib::Uri::unescape_string(&text, None)?.into()))
        }
        [word, text @ ..] if word == "lookup" && !text.is_empty() => Some(Source::Text(text.join(" "))),
        [name] => named(name),
        _ => None,
    }
}

fn main() -> glib::ExitCode {
    // Checked here, before a running Kandong is asked, so a mistake is answered where it was made.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments != ["quit"] && parse(&arguments).is_none() {
        eprintln!("{USAGE}");
        return glib::ExitCode::from(2);
    }
    let app = adw::Application::builder().application_id(ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    let panel: Rc<OnceCell<Rc<Panel>>> = Rc::default();
    // Kept while the app runs, as its window is closed most of the time.
    let held = Rc::new(OnceCell::new());
    app.connect_startup(move |app| {
        _ = held.set(app.hold());
        reading::load_typeface(&data("LXGWWenKaiLite-Regular.ttf"));
        std::thread::spawn(|| _ = analyzer());
    });
    app.connect_command_line(move |app, line| {
        let arguments: Vec<String> = line.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
        match parse(&arguments) {
            Some(source) => Rc::clone(panel.get_or_init(|| Panel::new(app))).open(source),
            None => app.quit(),
        }
        glib::ExitCode::SUCCESS
    });
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        let parse = |words: &[&str]| parse(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>());
        let text = |t: &str| Some(Source::Text(t.into()));
        assert_eq!(parse(&[]), Some(Source::Selection));
        assert_eq!(parse(&["capture"]), Some(Source::Capture));
        assert_eq!(parse(&["lookup", "你好", "吗"]), text("你好 吗"));
        assert_eq!(parse(&["kandong://lookup?text=%E4%BD%A0%E5%A5%BD&local=1"]), text("你好"));
        assert_eq!(parse(&["kandong://lookup?text=你%26我+好"]), text("你&我 好"));
        assert_eq!(parse(&["kandong://clipboard"]), Some(Source::Clipboard));
        assert_eq!(parse(&["kandong://lookup"]), None);
        assert_eq!(parse(&["kandong://quit"]), None);
        assert_eq!(parse(&["nonsense"]), None);
        assert_eq!(parse(&["lookup"]), None);
    }
}
