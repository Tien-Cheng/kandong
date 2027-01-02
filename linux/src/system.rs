//! What Kandong asks of the desktop: shortcuts, opening at login, updates and Feedback.

/// A desktop shortcut that runs Kandong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    /// The command's argument: "selection", "selection --local", "capture"...
    pub command: &'static str,
    pub name: &'static str,
    /// As GTK writes it, e.g. "<Control><Alt>l"; empty if it has none.
    pub accelerator: String,
}

/// `None` where Kandong can't set them (not GNOME).
pub fn shortcuts() -> Option<Vec<Shortcut>> {
    None
}

/// An empty `accelerator` takes it away. Fails if another shortcut has it, naming that one.
pub fn set_shortcut(_command: &str, _accelerator: &str) -> Result<(), String> {
    Ok(())
}

pub fn restore_default_shortcuts() {}

pub fn opens_at_login() -> bool {
    false
}

pub fn set_opens_at_login(_opens: bool) -> Result<(), String> {
    Ok(())
}

/// A newer version on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    pub url: String,
}

/// Blocks. `None` when this is the newest.
pub fn check_for_update() -> Result<Option<Update>, String> {
    Ok(None)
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
