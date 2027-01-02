//! Settings, other than the Backends'.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::clone;
use gtk::{gio, glib};

use super::vocabulary::level_name;
use super::widgets::Choice;
use super::{Shell, about, off_main, shortcut, spawn, widgets};
use crate::app::{Change, open_url};
use crate::dictionaries::{self, Installed};
use crate::grammar;
use crate::settings::Typeface;
use crate::system::{self, Shortcut, Update};

/// What to bind by hand where Kandong can't: the command, and what it does.
const COMMANDS: [(&str, &str); 3] = [
    ("kandong selection", "Looks up the highlighted text"),
    ("kandong capture", "Captures a region of the screen"),
    ("kandong clipboard", "Looks up the clipboard"),
];

pub struct SettingsPage {
    shell: Rc<Shell>,
    pub page: adw::ToolbarView,
    login: adw::SwitchRow,
    /// The switch is being set to what the desktop has, not by the user.
    loading_login: Cell<bool>,
    shortcuts: adw::PreferencesGroup,
    shortcut_rows: RefCell<Vec<adw::ActionRow>>,
    shown_shortcuts: RefCell<Option<Option<Vec<Shortcut>>>>,
    restore: gtk::Button,
    level: Rc<Choice<u8>>,
    unknown_only: adw::SwitchRow,
    typeface: Rc<Choice<Typeface>>,
    explain: adw::SwitchRow,
    /// A switch for each of `grammar::PACKS`, and whether it is being downloaded.
    grammar: Vec<(adw::SwitchRow, Cell<bool>)>,
    folder: adw::ActionRow,
    dictionaries: adw::PreferencesGroup,
    dictionary_rows: RefCell<Vec<adw::ActionRow>>,
    technical: adw::ActionRow,
    download: gtk::Button,
    downloading: Cell<bool>,
    days: Rc<Choice<u32>>,
    updates: adw::SwitchRow,
    update: RefCell<Option<Update>>,
}

fn group(content: &adw::PreferencesPage, title: &str, about: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(title).description(about).build();
    content.add(&group);
    group
}

fn switch(group: &adw::PreferencesGroup, title: &str, subtitle: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).build();
    group.add(&row);
    row
}

/// A row that does something in another app.
fn open_row(group: &adw::PreferencesGroup, title: &str, subtitle: &str, open: impl Fn() + 'static) {
    let row = widgets::link_row(title, subtitle);
    row.connect_activated(move |_| open());
    group.add(&row);
}

impl SettingsPage {
    pub fn new(shell: &Rc<Shell>) -> Rc<Self> {
        let content = adw::PreferencesPage::new();
        let general = group(&content, "General", "");
        let login = switch(&general, "Open Kandong at Login", "It waits without a window, so the first Lookup is quick");

        let shortcuts = group(&content, "Shortcuts", "");
        let restore = widgets::button("Restore Defaults");
        restore.set_halign(gtk::Align::Start);
        restore.set_margin_top(12);
        shortcuts.add(&restore);

        let learning = group(&content, "Learning", "");
        let level = Choice::new("My Level", "Words at or below it are folded away in the list of words, so new ones stand out");
        learning.add(&level.row);
        let unknown_only = switch(&learning, "Pinyin Only Above My Level", "");
        let typeface = Choice::new("Chinese Typeface", "LXGW WenKai shows each stroke as it is written");
        learning.add(&typeface.row);
        let explain = switch(
            &learning,
            "Always Explain",
            "Asks for an Explanation with every Lookup, which takes longer and uses more of a plan or key",
        );

        let about_grammar = "The patterns Kandong points out under a Translation, such as 虽然…但是. Turn off the levels you know. Higher ones are small downloads from GitHub, which then work offline.";
        let grammar_group = group(&content, "Grammar", about_grammar);
        let packs = grammar::PACKS.map(|(_, name)| (switch(&grammar_group, name, ""), Cell::default()));

        let workspace =
            group(&content, "Workspace", "Plain files, which you or an AI agent can edit. Changes apply to the next Lookup.");
        let folder = widgets::row("Folder", "");
        folder.add_css_class("property");
        let choose = widgets::button("Choose…");
        folder.add_suffix(&choose);
        workspace.add(&folder);
        for (name, what) in [
            ("context.md", "Who you are and what you read, for the AI"),
            ("terms.csv", "How names, slang and set phrases are to be translated"),
            ("vocabulary.csv", "The words you saved, which Anki can import"),
        ] {
            let shell = Rc::clone(shell);
            open_row(&workspace, name, what, move || shell.launch(&shell.app.workspace().folder().join(name)));
        }

        let about_add_ons = "Add-on dictionaries have words the built-in one doesn’t, such as 多模态 (multimodal). Put your own, in CC-CEDICT’s format, in the Workspace’s dictionaries folder.";
        let dictionaries = group(&content, "Dictionaries", about_add_ons);
        let show = widgets::icon_button("folder-open-symbolic", "Open the Dictionaries Folder");
        dictionaries.set_header_suffix(Some(&show));
        dictionaries.add(&widgets::row("CC-CEDICT", "Built in"));
        let technical = widgets::row(
            "Technical terms",
            "About 15,000 AI, chip and science terms from the CSET-ETO Chinese Technical Glossary. CC BY-NC 4.0: for non-commercial use",
        );
        let download = widgets::button("Download");
        technical.add_suffix(&download);
        dictionaries.add(&technical);

        let history = group(
            &content,
            "History",
            "Lookups, the AI’s answers and how often you meet your Vocabulary are kept on this computer only. Deleting a Lookup deletes the answers about it.",
        );
        let days = Choice::new("Keep History For", "");
        history.add(&days.row);

        let updates_group = group(
            &content,
            "Updates",
            "Asks GitHub for the newest version and the newest Grammar patterns, and says nothing about you or this computer.",
        );
        let updates = switch(&updates_group, "Check for Updates Automatically", "");
        let version = widgets::row(&format!("Version {}", env!("CARGO_PKG_VERSION")), "");
        let check = widgets::button("Check Now");
        version.add_suffix(&check);
        updates_group.add(&version);

        let more = group(&content, "Feedback", "");
        open_row(
            &more,
            "Send Feedback…",
            "Opens a new issue on GitHub, which is public. You read it, finish it and send it yourself",
            about::send_feedback,
        );
        let credits = widgets::row("About Kandong", "Version, and the licences of its dictionary and typeface");
        credits.set_activatable(true);
        credits.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        credits.set_action_name(Some("win.about"));
        more.add(&credits);

        let this = Rc::new(Self {
            shell: Rc::clone(shell),
            page: widgets::section(&adw::HeaderBar::new(), &content),
            login,
            loading_login: Cell::default(),
            shortcuts,
            shortcut_rows: RefCell::default(),
            shown_shortcuts: RefCell::default(),
            restore,
            level,
            unknown_only,
            typeface,
            explain,
            grammar: packs.into(),
            folder,
            dictionaries,
            dictionary_rows: RefCell::default(),
            technical,
            download,
            downloading: Cell::default(),
            days,
            updates,
            update: RefCell::default(),
        });
        this.sync();
        this.connect(&choose, &show, &check, &version);
        this
    }

    fn connect(self: &Rc<Self>, choose: &gtk::Button, show: &gtk::Button, check: &gtk::Button, version: &adw::ActionRow) {
        let app = &self.shell.app;
        self.login.connect_active_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| {
                if this.loading_login.get() {
                    return;
                }
                let opens = row.is_active();
                this.shell.app.update_settings(|settings| settings.has_answered_open_at_login = true);
                spawn(async move {
                    let failed = off_main(move || system::set_opens_at_login(opens)).await;
                    if let Some(Err(error)) = failed {
                        this.shell.toast(&error);
                    }
                    this.load_login().await;
                });
            }
        ));
        self.restore.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                system::restore_default_shortcuts();
                this.load_shortcuts();
            }
        ));
        let app_ = Rc::clone(app);
        self.level.connect_picked(move |level| {
            app_.update_settings(|settings| {
                settings.my_level = level;
                settings.has_chosen_level = true;
            })
        });
        let app_ = Rc::clone(app);
        self.typeface.connect_picked(move |typeface| app_.update_settings(|settings| settings.typeface = typeface));
        let switched = |row: &adw::SwitchRow, set: fn(&mut crate::settings::Settings, bool)| {
            let app = Rc::clone(app);
            row.connect_active_notify(move |row| app.update_settings(|settings| set(settings, row.is_active())));
        };
        switched(&self.unknown_only, |settings, on| settings.pinyin_for_unknown_only = on);
        switched(&self.explain, |settings, on| settings.always_explain = on);
        switched(&self.updates, |settings, on| settings.check_for_updates = on);

        for (at, (row, _)) in self.grammar.iter().enumerate() {
            row.connect_active_notify(clone!(
                #[weak(rename_to = this)]
                self,
                move |row| this.show_grammar(at, row.is_active())
            ));
        }

        choose.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| spawn(async move { this.choose_folder().await })
        ));
        show.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                let folder = this.shell.app.workspace().folder().join("dictionaries");
                match std::fs::create_dir_all(&folder) {
                    Ok(()) => this.shell.launch(&folder),
                    Err(error) => this.shell.toast(&format!("The folder can’t be made: {error}")),
                }
            }
        ));
        self.download.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.download_technical_terms()
        ));
        self.days.connect_picked(clone!(
            #[weak(rename_to = this)]
            self,
            move |days| spawn(async move { this.keep_history(days).await })
        ));
        check.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            version,
            move |check| {
                let newer = this.update.borrow().clone();
                if let Some(update) = newer {
                    return open_url(&update.url);
                }
                let check = check.clone();
                check.set_sensitive(false);
                version.set_subtitle("Checking…");
                spawn(async move {
                    let found = off_main(system::check_for_update).await;
                    check.set_sensitive(true);
                    match found.unwrap_or_else(|| Err("The check failed.".into())) {
                        Ok(None) => version.set_subtitle("This is the newest"),
                        Ok(Some(update)) => {
                            version.set_subtitle(&format!("Kandong {} is out", update.version));
                            check.set_label("See It on GitHub");
                            *this.update.borrow_mut() = Some(update);
                        }
                        Err(error) => version.set_subtitle(&error),
                    }
                });
            }
        ));
    }

    /// Shows what is in `Settings`.
    pub fn sync(&self) {
        let settings = self.shell.app.settings();
        let levels = (1..=7).map(|level| (level, format!("HSK {}", level_name(level))));
        self.level.set(std::iter::once((0, "Off".to_owned())).chain(levels), &settings.my_level);
        self.unknown_only.set_active(settings.pinyin_for_unknown_only);
        self.unknown_only.set_sensitive(settings.my_level > 0);
        self.unknown_only.set_subtitle(if settings.my_level > 0 { "" } else { "Needs My Level" });
        self.typeface.set([(Typeface::Kai, "LXGW WenKai"), (Typeface::System, "This computer’s own")], &settings.typeface);
        self.explain.set_active(settings.always_explain);
        self.sync_grammar();
        self.folder.set_subtitle(&settings.workspace);
        self.updates.set_active(settings.check_for_updates);
        // One that isn't in the list can have been set in the file.
        let mut days = vec![7, 30, 90, 180, 365, 730, settings.history_days];
        days.retain(|days| *days > 0);
        days.sort_unstable();
        days.dedup();
        let days = days.into_iter().chain([0]).map(|days| (days, duration(days)));
        self.days.set(days, &settings.history_days);
    }

    /// Everything, including what the desktop and the Workspace have.
    pub fn refresh(self: &Rc<Self>) {
        self.sync();
        self.load_shortcuts();
        let this = Rc::clone(self);
        spawn(async move {
            this.load_login().await;
            this.load_dictionaries().await;
        });
    }

    fn sync_grammar(&self) {
        let shown = self.shell.app.settings().grammar;
        for ((id, _), (row, is_downloading)) in grammar::PACKS.iter().zip(&self.grammar) {
            row.set_active(is_downloading.get() || shown.iter().any(|shown| shown == id));
            row.set_sensitive(!is_downloading.get());
            row.set_subtitle(&match grammar::count(id) {
                _ if is_downloading.get() => "Downloading…".into(),
                Some(count) => format!("{count} patterns"),
                None => "Not downloaded".into(),
            });
        }
    }

    /// Shows the patterns of a pack or not, once it has been downloaded.
    fn show_grammar(self: &Rc<Self>, at: usize, is_shown: bool) {
        let (id, is_downloading) = (grammar::PACKS[at].0, &self.grammar[at].1);
        let app = &self.shell.app;
        if is_downloading.get() || app.settings().grammar.iter().any(|shown| shown == id) == is_shown {
            return;
        }
        let set = move |app: &Rc<crate::app::App>| {
            app.update_settings(|settings| {
                settings.grammar.retain(|shown| shown != id);
                settings.grammar.extend(is_shown.then(|| id.to_owned()));
            });
        };
        if !is_shown || grammar::count(id).is_some() {
            return set(app);
        }
        is_downloading.set(true);
        self.sync_grammar();
        let this = Rc::clone(self);
        spawn(async move {
            let result = off_main(move || grammar::download(id)).await;
            this.grammar[at].1.set(false);
            match result.unwrap_or_else(|| Err("The patterns weren’t downloaded.".into())) {
                Ok(()) => set(&this.shell.app),
                Err(error) => this.shell.toast(&error),
            }
            this.sync_grammar();
        });
    }

    async fn load_login(&self) {
        if let Some(opens) = off_main(system::opens_at_login).await {
            self.loading_login.set(true);
            self.login.set_active(opens);
            self.loading_login.set(false);
        }
    }

    /// On this thread, where GTK must read the keys, and it is quick.
    fn load_shortcuts(self: &Rc<Self>) {
        let shortcuts = system::shortcuts();
        if self.shown_shortcuts.borrow().as_ref() == Some(&shortcuts) {
            return;
        }
        self.shortcut_rows.borrow_mut().drain(..).for_each(|row| self.shortcuts.remove(&row));
        self.restore.set_visible(shortcuts.is_some());
        self.shortcuts.set_description(Some(if shortcuts.is_some() {
            "They work in any app while you are logged in. Those with Shift ask the Local Backend."
        } else {
            "Kandong can’t set shortcuts on this desktop. In the desktop’s own keyboard settings, add one for each of these commands. With --local at the end, a command asks the Local Backend."
        }));
        let rows: Vec<adw::ActionRow> = match &shortcuts {
            Some(shortcuts) => shortcuts.iter().map(|shortcut| self.shortcut_row(shortcut)).collect(),
            None => COMMANDS.iter().map(|(command, what)| self.command_row(command, what)).collect(),
        };
        rows.iter().for_each(|row| self.shortcuts.add(row));
        *self.shortcut_rows.borrow_mut() = rows;
        *self.shown_shortcuts.borrow_mut() = Some(shortcuts);
    }

    fn shortcut_row(self: &Rc<Self>, shortcut: &Shortcut) -> adw::ActionRow {
        let keys = shortcut::label(&shortcut.accelerator);
        let row = widgets::row(shortcut.name, keys.as_deref().unwrap_or("None"));
        row.set_activatable(true);
        row.add_suffix(&gtk::Image::from_icon_name("document-edit-symbolic"));
        let shortcut = shortcut.clone();
        row.connect_activated(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                let page = Rc::downgrade(&this);
                shortcut::record(&this.shell, &shortcut, move || {
                    if let Some(page) = page.upgrade() {
                        page.load_shortcuts();
                    }
                });
            }
        ));
        row
    }

    fn command_row(&self, command: &'static str, what: &str) -> adw::ActionRow {
        let row = widgets::row(command, what);
        let copy = widgets::icon_button("edit-copy-symbolic", &format!("Copy “{command}”"));
        let shell = Rc::clone(&self.shell);
        copy.connect_clicked(move |_| shell.copy(command));
        row.add_suffix(&copy);
        row
    }

    async fn choose_folder(&self) {
        let now = gio::File::for_path(self.shell.app.workspace().folder());
        let dialog = gtk::FileDialog::builder().title("Choose the Workspace’s Folder").initial_folder(&now).build();
        let Ok(chosen) = dialog.select_folder_future(Some(&self.shell.window)).await else { return };
        let Some(path) = chosen.path() else { return self.shell.toast("That folder isn’t on this computer") };
        self.shell.app.update_settings(|settings| settings.workspace = with_tilde(path));
    }

    async fn load_dictionaries(self: &Rc<Self>) {
        let workspace = self.shell.app.workspace();
        let installed = off_main(move || dictionaries::installed(workspace.folder())).await.unwrap_or_default();
        self.dictionary_rows.borrow_mut().drain(..).for_each(|row| self.dictionaries.remove(&row));
        let has_technical = installed.iter().any(|dictionary| dictionary.is_technical_terms);
        self.technical.set_visible(!has_technical);
        for dictionary in installed {
            let row = self.dictionary_row(dictionary);
            self.dictionaries.add(&row);
            self.dictionary_rows.borrow_mut().push(row);
        }
    }

    fn dictionary_row(self: &Rc<Self>, dictionary: Installed) -> adw::ActionRow {
        let licence = if dictionary.is_technical_terms { ". CC BY-NC 4.0: for non-commercial use" } else { "" };
        let row = widgets::row(&dictionary.name, &format!("{}{licence}", words(dictionary.words)));
        if dictionary.is_technical_terms {
            let update = widgets::icon_button("view-refresh-symbolic", "Download the Newest");
            update.set_sensitive(!self.downloading.get());
            update.connect_clicked(clone!(
                #[weak(rename_to = this)]
                self,
                move |update| {
                    update.set_sensitive(false);
                    this.download_technical_terms();
                }
            ));
            row.add_suffix(&update);
        }
        let remove = widgets::icon_button("user-trash-symbolic", &format!("Delete {}", dictionary.name));
        remove.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                let dictionary = dictionary.clone();
                spawn(async move {
                    let heading = format!("Delete “{}”?", dictionary.name);
                    let file = dictionary.path.file_name().unwrap_or_default().to_string_lossy();
                    let body = format!("{file} will be deleted from the Workspace’s dictionaries folder.");
                    if this.shell.confirm(&heading, &body, "_Delete").await {
                        if let Some(Err(error)) = off_main(move || dictionaries::remove(&dictionary)).await {
                            this.shell.toast(&format!("It wasn’t deleted: {error}"));
                        }
                        this.shell.app.changed(Change::Workspace);
                    }
                });
            }
        ));
        row.add_suffix(&remove);
        row
    }

    fn download_technical_terms(self: &Rc<Self>) {
        if self.downloading.replace(true) {
            return;
        }
        self.download.set_sensitive(false);
        self.download.set_label("Downloading…");
        let (this, workspace) = (Rc::clone(self), self.shell.app.workspace());
        spawn(async move {
            let result = off_main(move || dictionaries::download_technical_terms(workspace.folder())).await;
            this.downloading.set(false);
            this.download.set_sensitive(true);
            this.download.set_label("Download");
            match result.unwrap_or_else(|| Err("The technical terms weren’t downloaded.".into())) {
                Ok(dictionary) => this.shell.toast(&format!("{} added", words(dictionary.words))),
                Err(error) => this.shell.toast(&error),
            }
            this.shell.app.changed(Change::Workspace);
        });
    }

    /// Asks first if it would delete some now.
    async fn keep_history(&self, days: u32) {
        let now = self.shell.app.settings().history_days;
        if days != 0 && (now == 0 || days < now) {
            let body =
                format!("Those older than {}, and the answers about them, will be deleted from this computer.", duration(days));
            if !self.shell.confirm("Delete Older Lookups?", &body, "_Delete").await {
                return self.sync();
            }
        }
        self.shell.app.update_settings(|settings| settings.history_days = days);
    }
}

fn duration(days: u32) -> String {
    match days {
        0 => "Ever".into(),
        1 => "1 day".into(),
        7 => "1 week".into(),
        30 => "1 month".into(),
        365 => "1 year".into(),
        _ if days % 365 == 0 => format!("{} years", days / 365),
        _ if days % 30 == 0 => format!("{} months", days / 30),
        _ => format!("{days} days"),
    }
}

fn words(count: usize) -> String {
    format!("{} word{}", thousands(count), if count == 1 { "" } else { "s" })
}

fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let parts: Vec<&str> = digits.as_bytes().rchunks(3).rev().map(|part| std::str::from_utf8(part).unwrap_or_default()).collect();
    parts.join(",")
}

/// A folder in the home folder is written with ~, so that the settings can be shared between computers.
fn with_tilde(path: PathBuf) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers() {
        assert_eq!([7, 90, 730, 45].map(duration), ["1 week", "3 months", "2 years", "45 days"]);
        assert_eq!([0, 999, 1000, 1_234_567].map(thousands), ["0", "999", "1,000", "1,234,567"]);
    }
}
