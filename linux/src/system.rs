//! What Kandong asks of the desktop: shortcuts, opening at login, updates, Feedback and speech.

use std::path::PathBuf;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The installed program. After an update it is still the path, not the "(deleted)" old file.
fn program() -> String {
    let path = std::env::current_exe().unwrap_or_else(|_| "kandong".into());
    path.to_string_lossy().trim_end_matches(" (deleted)").to_owned()
}

/// A desktop shortcut that runs Kandong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    /// The command's argument: "selection", "selection --local", "capture"...
    pub command: &'static str,
    pub name: &'static str,
    /// As GTK writes it, e.g. "<Control><Alt>l"; empty if it has none.
    pub accelerator: String,
}

/// Command, name, default accelerator.
const SHORTCUTS: [(&str, &str, &str); 6] = [
    ("selection", "Look up the selection", "<Control><Alt>l"),
    ("capture", "Capture a region of the screen", "<Control><Alt>s"),
    ("clipboard", "Look up the clipboard", "<Control><Alt>v"),
    ("selection --local", "Look up the selection with the Local Backend", "<Control><Alt><Shift>l"),
    ("capture --local", "Capture a region with the Local Backend", "<Control><Alt><Shift>s"),
    ("clipboard --local", "Look up the clipboard with the Local Backend", "<Control><Alt><Shift>v"),
];

const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const LIST: &str = "custom-keybindings";

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.split(':').any(|name| name == "GNOME"))
}

fn has_schema(id: &str) -> bool {
    gio::SettingsSchemaSource::default().is_some_and(|source| source.lookup(id, true).is_some())
}

/// GNOME's list of custom shortcuts, if this is GNOME.
fn media_keys() -> Option<gio::Settings> {
    (is_gnome() && has_schema(MEDIA_KEYS) && has_schema(CUSTOM)).then(|| gio::Settings::new(MEDIA_KEYS))
}

fn custom(path: &str) -> gio::Settings {
    gio::Settings::with_path(CUSTOM, path)
}

fn path(command: &str) -> String {
    format!("/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/kandong-{}/", command.replace(" --", "-"))
}

fn paths(keys: &gio::Settings) -> Vec<String> {
    keys.strv(LIST).iter().map(ToString::to_string).collect()
}

/// `None` where Kandong can't set them (not GNOME).
pub fn shortcuts() -> Option<Vec<Shortcut>> {
    let paths = paths(&media_keys()?);
    let accelerator = |command| {
        let path = path(command);
        if paths.contains(&path) { custom(&path).string("binding").into() } else { String::new() }
    };
    Some(SHORTCUTS.map(|(command, name, _)| Shortcut { command, name, accelerator: accelerator(command) }).into())
}

/// Two ways of writing the same keys are equal.
fn parsed(accelerator: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    let (key, modifiers) = gtk::accelerator_parse(accelerator)?;
    // No keys at all aren't taken by another shortcut that has none.
    key.name().filter(|name| name != "VoidSymbol").map(|_| (key.to_lower(), modifiers))
}

/// What already uses these keys, other than the shortcut at `own`.
fn taken_by(keys: &gio::Settings, accelerator: &str, own: &str) -> Option<String> {
    let wanted = parsed(accelerator)?;
    for path in paths(keys).iter().filter(|path| *path != own) {
        let other = custom(path);
        if parsed(&other.string("binding")) == Some(wanted) {
            return Some(other.string("name").into());
        }
    }
    let ids = [
        MEDIA_KEYS,
        "org.gnome.desktop.wm.keybindings",
        "org.gnome.shell.keybindings",
        "org.gnome.mutter.keybindings",
        "org.gnome.mutter.wayland.keybindings",
    ];
    ids.into_iter().filter(|id| has_schema(id)).find_map(|id| {
        let settings = gio::Settings::new(id);
        let schema = settings.settings_schema()?;
        let key = schema.list_keys().into_iter().find(|key| {
            let bindings = settings.value(key).get::<Vec<String>>().unwrap_or_default();
            bindings.iter().any(|binding| parsed(binding) == Some(wanted))
        })?;
        Some(schema.key(&key).summary().unwrap_or(key).into())
    })
}

/// An empty `accelerator` takes it away. Fails if another shortcut has it, naming that one.
pub fn set_shortcut(command: &str, accelerator: &str) -> Result<(), String> {
    let keys = media_keys().ok_or("Set shortcuts in your desktop's settings.")?;
    let (_, name, _) = SHORTCUTS.into_iter().find(|s| s.0 == command).ok_or("There is no such shortcut.")?;
    let path = path(command);
    if let Some(other) = taken_by(&keys, accelerator, &path) {
        return Err(format!("“{other}” already uses those keys."));
    }
    let failed = |_| "GNOME didn't keep the shortcut.".to_owned();
    let shortcut = custom(&path);
    shortcut.set_string("name", &format!("Kandong: {name}")).map_err(failed)?;
    shortcut.set_string("command", &format!("{} {command}", glib::shell_quote(program()).to_string_lossy())).map_err(failed)?;
    shortcut.set_string("binding", accelerator).map_err(failed)?;
    let mut paths = paths(&keys);
    if !paths.contains(&path) {
        paths.push(path);
        keys.set_strv(LIST, paths).map_err(failed)?;
    }
    gio::Settings::sync();
    Ok(())
}

pub fn restore_default_shortcuts() {
    // All are taken away first, as one may now have another's default.
    for (command, _, _) in SHORTCUTS {
        _ = set_shortcut(command, "");
    }
    add_missing_shortcuts();
}

/// Gives each shortcut that has no keys its default ones, where nothing else uses them.
pub fn add_missing_shortcuts() {
    let missing = shortcuts().unwrap_or_default().into_iter().zip(SHORTCUTS).filter(|(now, _)| now.accelerator.is_empty());
    for (_, (command, _, default)) in missing {
        if let Err(error) = set_shortcut(command, default) {
            eprintln!("No shortcut for `kandong {command}`: {error}");
        }
    }
}

/// Puts right shortcuts and the login entry that run a Kandong no longer there, as after changing from
/// a build in the home folder to the package.
pub fn repair_paths() {
    let is_gone = |command: &str| {
        let words = glib::shell_parse_argv(command).unwrap_or_default();
        words.first().is_none_or(|program| program.to_string_lossy().starts_with('/') && !PathBuf::from(program).exists())
    };
    if let Some(keys) = media_keys() {
        let paths = paths(&keys);
        for (command, _, _) in SHORTCUTS {
            let path = path(command);
            if paths.contains(&path) && is_gone(&custom(&path).string("command")) {
                _ = set_shortcut(command, &custom(&path).string("binding"));
            }
        }
    }
    if opens_at_login() && login_entry().is_some_and(|entry| is_gone(&entry.string("Desktop Entry", "Exec").unwrap_or_default()))
    {
        _ = set_opens_at_login(true);
    }
}

fn login_file() -> PathBuf {
    glib::user_config_dir().join("autostart/com.tiencheng.kandong.desktop")
}

fn login_entry() -> Option<glib::KeyFile> {
    let entry = glib::KeyFile::new();
    entry.load_from_file(login_file(), glib::KeyFileFlags::NONE).ok()?;
    Some(entry)
}

pub fn opens_at_login() -> bool {
    // Desktops turn an entry off with one of these rather than deleting it.
    login_entry().is_some_and(|entry| {
        !entry.boolean("Desktop Entry", "Hidden").unwrap_or(false)
            && entry.boolean("Desktop Entry", "X-GNOME-Autostart-enabled").unwrap_or(true)
    })
}

pub fn set_opens_at_login(opens: bool) -> Result<(), String> {
    let file = login_file();
    let result = if opens {
        // Quoted as the Desktop Entry Specification asks.
        let program = program().replace('\\', "\\\\").replace(['"', '`', '$'], "").replace('%', "%%");
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Kandong\nComment=Read the Chinese you have highlighted\nExec=\"{program}\" background\nIcon=com.tiencheng.kandong\n"
        );
        file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, entry))
    } else if file.exists() {
        std::fs::remove_file(&file)
    } else {
        Ok(())
    };
    result.map_err(|e| format!("Opening at login couldn't be changed: {e}"))
}

/// A newer version on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    pub url: String,
}

/// Blocks. `None` when this is the newest.
pub fn check_for_update() -> Result<Option<Update>, String> {
    let url = format!("{}/releases?per_page=50", REPOSITORY.replace("https://github.com/", "https://api.github.com/repos/"));
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).user_agent("Kandong").build().into();
    let text = agent.get(url).call().and_then(|mut answer| answer.body_mut().read_to_string());
    let text = text.map_err(|e| format!("GitHub couldn't be asked about updates: {e}"))?;
    let releases = serde_json::from_str(&text).map_err(|_| "GitHub's answer about updates couldn't be read.")?;
    Ok(newest(&releases, env!("CARGO_PKG_VERSION")))
}

/// Linux versions are tagged `linux-v1.2.3`, among the other apps' releases.
fn newest(releases: &serde_json::Value, current: &str) -> Option<Update> {
    let numbers = |version: &str| version.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>();
    let version = |release: &serde_json::Value| numbers(release["tag_name"].as_str()?.strip_prefix("linux-v")?);
    let public = releases.as_array()?.iter().filter(|r| r["draft"] != true && r["prerelease"] != true);
    let (newest, release) = public.filter_map(|r| Some((version(r)?, r))).max_by(|a, b| a.0.cmp(&b.0))?;
    let url = release["html_url"].as_str().filter(|url| url.starts_with(REPOSITORY))?;
    let version = newest.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
    (newest > numbers(current)?).then(|| Update { version, url: url.to_owned() })
}

/// A new issue on GitHub for the user to read, finish and send. `about` is what went wrong, if anything
/// did. It never has text that was looked up.
pub fn feedback_url(about: Option<&str>) -> String {
    let system = glib::os_info("PRETTY_NAME").unwrap_or_else(|| "Linux".into());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let about = about.map(|about| format!("```\n{about}\n```\n\n")).unwrap_or_default();
    let body = format!("\n\n\n{about}Kandong for Linux {} on {system} ({desktop}, {session})\n", env!("CARGO_PKG_VERSION"));
    format!("{REPOSITORY}/issues/new?title=Linux%3A%20&body={}", glib::Uri::escape_string(&body, None, false))
}

fn crash_file() -> PathBuf {
    glib::user_data_dir().join("kandong/crash.txt")
}

/// Notes where Kandong fails, to offer to report it next time. Only the place in the code: a panic's
/// message can quote the text being read.
// ponytail: panics only; a crash inside GTK itself goes to the system's own crash reporter.
pub fn note_crashes() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        if let Some(place) = panic.location() {
            let file = crash_file();
            _ = file.parent().map(std::fs::create_dir_all);
            _ = std::fs::write(file, format!("Failed at {place}"));
        }
        usual(panic);
    }));
}

/// Where Kandong failed since this was last asked.
pub fn take_crash() -> Option<String> {
    let place = std::fs::read_to_string(crash_file()).ok()?;
    _ = std::fs::remove_file(crash_file());
    Some(place)
}

/// Says Chinese with the desktop's speech service, stopping what it was saying.
pub fn say(text: &str) -> Result<(), String> {
    let run = |arguments: &[&str]| {
        let command: Vec<_> = ["spd-say"].iter().chain(arguments).map(std::ffi::OsStr::new).collect();
        gtk::gio::Subprocess::newv(&command, gtk::gio::SubprocessFlags::STDERR_SILENCE)
    };
    run(&["--cancel"])
        .and_then(|_| run(&["--language", "cmn", "--", text]))
        .map(|_| ())
        .map_err(|_| "Speech needs: sudo apt install speech-dispatcher".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_newest_linux_version() {
        let release = |tag: &str, draft| serde_json::json!({"tag_name": tag, "draft": draft, "html_url": format!("{REPOSITORY}/releases/tag/{tag}")});
        let releases = serde_json::json!([
            release("v9.0.0", false),
            release("linux-v0.9.0", false),
            release("linux-v0.10.0", false),
            release("linux-v0.11.0", true),
            release("linux-vnext", false)
        ]);
        let update = newest(&releases, "0.9.1").unwrap();
        assert_eq!((update.version.as_str(), update.url.ends_with("/linux-v0.10.0")), ("0.10.0", true));
        assert_eq!(newest(&releases, "0.10.0"), None);
        assert_eq!(newest(&serde_json::json!([]), "0.1.0"), None);
        assert_eq!(newest(&serde_json::json!({"message": "rate limited"}), "0.1.0"), None);
    }

    #[test]
    fn writes_shortcut_paths() {
        assert!(path("selection").ends_with("/kandong-selection/"));
        assert!(path("selection --local").ends_with("/kandong-selection-local/"));
    }
}
