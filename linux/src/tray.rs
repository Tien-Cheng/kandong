//! The icon in the top bar. Ubuntu, KDE and others show it; plain GNOME needs the AppIndicator extension.

use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib};
use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};

use crate::app::{App, Change, open_url};
use crate::grammar;
use crate::system::{self, Update};

struct Tray {
    /// The Local Backend's name, if there is one.
    local: Option<String>,
    update: Option<Update>,
    crash: Option<String>,
}

/// Runs a command as a shortcut would. The token is what lets the panel take the keyboard on Wayland.
fn run(arguments: &'static [&'static str], token: Option<String>) {
    // On a thread, as the command waits for the app, which may be waiting for the tray.
    std::thread::spawn(move || {
        let mut command = std::process::Command::new("/proc/self/exe");
        command.args(arguments).envs(token.map(|token| ("XDG_ACTIVATION_TOKEN", token)));
        if let Err(error) = command.status() {
            eprintln!("The menu's command didn't run: {error}");
        }
    });
}

fn item(label: &str, activate: impl Fn(&mut Tray, Option<String>) + Send + 'static) -> MenuItem<Tray> {
    // An underscore marks a shortcut letter.
    StandardItem { label: label.replace('_', "__"), activate: Box::new(activate), ..Default::default() }.into()
}

fn command(label: &str, arguments: &'static [&'static str]) -> MenuItem<Tray> {
    item(label, move |_, token| run(arguments, token))
}

impl ksni::Tray for Tray {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "com.tiencheng.kandong".into()
    }

    fn title(&self) -> String {
        "Kandong".into()
    }

    fn icon_name(&self) -> String {
        "com.tiencheng.kandong".into()
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![];
        if let Some(crash) = self.crash.clone() {
            let report = move |tray: &mut Self, _| {
                open_url(&system::feedback_url(Some(&crash)));
                tray.crash = None;
            };
            menu.extend([item("Kandong had a problem. Report…", report), MenuItem::Separator]);
        }
        menu.extend([
            command("Look Up Selection", &["selection"]),
            command("Capture Screen Region", &["capture"]),
            command("Look Up Clipboard", &["clipboard"]),
            MenuItem::Separator,
        ]);
        if let Some(name) = &self.local {
            let header = format!("With the Local Backend ({name})").replace('_', "__");
            menu.extend([
                StandardItem { label: header, enabled: false, ..Default::default() }.into(),
                command("Look Up Selection", &["selection", "--local"]),
                command("Capture Screen Region", &["capture", "--local"]),
                MenuItem::Separator,
            ]);
        }
        menu.extend([
            command("History", &["history"]),
            command("Vocabulary", &["vocabulary"]),
            command("Terms", &["terms"]),
            command("AI Backends", &["ai"]),
            command("Settings", &["settings"]),
            MenuItem::Separator,
        ]);
        if let Some(update) = self.update.clone() {
            menu.push(item(&format!("Kandong {} Is Available…", update.version), move |_, _| open_url(&update.url)));
        }
        menu.extend([item("Send Feedback…", |_, _| open_url(&system::feedback_url(None))), command("Quit Kandong", &["quit"])]);
        menu
    }
}

/// Shows the icon, and looks for updates once a day if the user lets it.
pub fn start(app: &Rc<App>) {
    let local = |app: &App| app.settings().backend_for(true).map(|backend| backend.name.clone());
    let tray = Tray { local: local(app), update: None, crash: system::take_crash() };
    let app = Rc::clone(app);
    glib::spawn_future_local(async move {
        // It appears later if what shows icons starts later, as it may at login.
        let handle = match gio::spawn_blocking(move || tray.assume_sni_available(true).spawn()).await {
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => return eprintln!("No icon in the top bar: {error}"),
            Err(_) => return,
        };
        let (this, tray) = (Rc::downgrade(&app), handle.clone());
        app.connect_changed(move |change| {
            if let (Change::Settings, Some(app)) = (change, this.upgrade()) {
                let (local, tray) = (local(&app), tray.clone());
                gio::spawn_blocking(move || tray.update(|tray| tray.local = local));
            }
        });
        loop {
            if app.settings().check_for_updates {
                let tray = handle.clone();
                let check = move || match system::check_for_update() {
                    Ok(update) => _ = tray.update(|tray| tray.update = update),
                    Err(error) => eprintln!("{error}"),
                };
                _ = gio::spawn_blocking(check).await;
                if gio::spawn_blocking(grammar::update).await.unwrap_or(false) {
                    app.reload_grammar();
                }
            }
            glib::timeout_future(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}
