//! Kandong for Linux: GTK on the shared Core (ADR 0013).
//!
//! Wayland lets no app watch the keyboard, so the desktop's own shortcuts run `kandong selection` and
//! so on. The first one stays running, and later ones hand it their Lookup.

#![allow(dead_code)] // Until the parts built against these interfaces are in.

mod ai;
mod app;
mod backend;
mod capture;
mod dictionaries;
mod engine;
mod panel;
mod reading;
mod reuse;
mod secrets;
mod settings;
mod store;
mod system;
mod tray;
mod window;
mod workspace;

use std::cell::OnceCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use app::App;
use window::Tab;

const ID: &str = "com.tiencheng.kandong";
const USAGE: &str = "Usage: kandong [history | vocabulary | terms | ai | settings]
       kandong selection | clipboard | capture | lookup TEXT  [--local]
       kandong background | quit";

/// What to look up.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    Selection,
    Clipboard,
    Capture,
    Text(String),
}

/// What a command, a link or the tray asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Open {
    Window(Tab),
    /// `local` asks the Local Backend instead of the Default one.
    LookUp {
        source: Lookup,
        local: bool,
    },
}

/// Dictionary data: beside an installed app, or in the repository when run from it.
pub fn data(name: &str) -> PathBuf {
    let installed =
        std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.join("share/kandong/Data").join(name)));
    installed.filter(|p| p.exists()).unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../Data")).join(name))
}

/// A command's words, or a `kandong://` link's.
fn parse(arguments: &[String]) -> Option<Open> {
    let named = |name: &str, local: bool| {
        let source = match name {
            "selection" => Lookup::Selection,
            "clipboard" => Lookup::Clipboard,
            "capture" => Lookup::Capture,
            _ => return None,
        };
        Some(Open::LookUp { source, local })
    };
    let (flags, words): (Vec<&String>, Vec<&String>) = arguments.iter().partition(|a| *a == "--local");
    let local = !flags.is_empty();
    match words.as_slice() {
        [] if !local => Some(Open::Window(Tab::History)),
        [link] if link.starts_with("kandong:") => {
            let uri = glib::Uri::parse(link, glib::UriFlags::ENCODED_QUERY).ok()?;
            let (host, query) = (uri.host()?, uri.query().unwrap_or_default());
            let local = query.split('&').any(|pair| pair == "local=1");
            if host != "lookup" {
                return named(&host, local);
            }
            let text = query.split('&').find_map(|pair| pair.strip_prefix("text="))?.replace('+', " ");
            let source = Lookup::Text(glib::Uri::unescape_string(&text, None)?.into());
            Some(Open::LookUp { source, local })
        }
        [word, text @ ..] if *word == "lookup" && !text.is_empty() => {
            let text = text.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(" ");
            Some(Open::LookUp { source: Lookup::Text(text), local })
        }
        [name] if !local => match name.as_str() {
            "history" => Some(Open::Window(Tab::History)),
            "vocabulary" => Some(Open::Window(Tab::Vocabulary)),
            "terms" => Some(Open::Window(Tab::Terms)),
            "ai" => Some(Open::Window(Tab::Ai)),
            "settings" => Some(Open::Window(Tab::Settings)),
            name => named(name, false),
        },
        [name] => named(name, true),
        _ => None,
    }
}

fn start(gtk: &adw::Application) -> Rc<App> {
    let app = App::new(gtk);
    system::repair_paths();
    if !app.settings().has_added_shortcuts {
        system::add_missing_shortcuts();
        app.update_settings(|settings| settings.has_added_shortcuts = true);
    }
    tray::start(&app);
    app
}

fn main() -> glib::ExitCode {
    // Checked here, before a running Kandong is asked, so a mistake is answered where it was made.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if !["quit", "background"].contains(&arguments.join(" ").as_str()) && parse(&arguments).is_none() {
        eprintln!("{USAGE}");
        return glib::ExitCode::from(2);
    }
    system::note_crashes();
    let gtk = adw::Application::builder().application_id(ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    let app: Rc<OnceCell<Rc<App>>> = Rc::default();
    // Kept while the app runs, as its windows are closed most of the time.
    let held = Rc::new(OnceCell::new());
    gtk.connect_startup(move |gtk| {
        _ = held.set(gtk.hold());
        reading::load_typeface(&data("LXGWWenKaiLite-Regular.ttf"));
    });
    gtk.connect_command_line(move |gtk, line| {
        let arguments: Vec<String> = line.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
        if arguments == ["quit"] {
            gtk.quit();
            return glib::ExitCode::SUCCESS;
        }
        let app = app.get_or_init(|| start(gtk));
        // `background`, at login, only starts it.
        if let Some(open) = parse(&arguments) {
            app.open(open);
        }
        glib::ExitCode::SUCCESS
    });
    let code = gtk.run();
    ai::acp::stop_all();
    ai::chatgpt::finish();
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        let parse = |words: &[&str]| parse(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>());
        let look_up = |source, local| Some(Open::LookUp { source, local });
        let text = |t: &str| look_up(Lookup::Text(t.into()), false);
        assert_eq!(parse(&[]), Some(Open::Window(Tab::History)));
        assert_eq!(parse(&["settings"]), Some(Open::Window(Tab::Settings)));
        assert_eq!(parse(&["capture"]), look_up(Lookup::Capture, false));
        assert_eq!(parse(&["capture", "--local"]), look_up(Lookup::Capture, true));
        assert_eq!(parse(&["lookup", "你好", "吗"]), text("你好 吗"));
        assert_eq!(parse(&["kandong://lookup?text=%E4%BD%A0%E5%A5%BD&local=1"]), look_up(Lookup::Text("你好".into()), true));
        assert_eq!(parse(&["kandong://lookup?text=你%26我+好"]), text("你&我 好"));
        assert_eq!(parse(&["kandong://clipboard?local=1"]), look_up(Lookup::Clipboard, true));
        for wrong in
            [&["kandong://lookup"][..], &["kandong://quit"], &["nonsense"], &["lookup"], &["--local"], &["settings", "--local"]]
        {
            assert_eq!(parse(wrong), None, "{wrong:?}");
        }
    }
}
