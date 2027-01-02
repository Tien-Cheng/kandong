//! One Backend's page: whether it is ready, how to sign in, and its settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::glib;
use gtk::glib::BoxedAnyObject;
use gtk::glib::clone;
use kandong_core::request::Direction;

use super::ai::{self as section, Ai, USAGE};
use super::widgets::Choice;
use super::{lmstudio, off_main, offline, spawn, widgets};
use crate::ai::{self, Cancel, Fix, Model, Request, Status};
use crate::app::open_url;
use crate::secrets;
use crate::settings::{AcpPreset, BackendConfig, Kind, OpenAiPreset, ReadingMode, Task, Thinking, Vision, origin};

type Sync = Box<dyn Fn(&BackendPage, &BackendConfig)>;

pub struct BackendPage {
    ai: Rc<Ai>,
    pub id: String,
    pub nav: adw::NavigationPage,
    content: adw::PreferencesPage,
    /// What the Backend offers; `None` until it has answered.
    pub models: RefCell<Option<Result<Vec<Model>, String>>>,
    turn: Cell<u64>,
    /// Whether a typed key, and one from signing in to OpenRouter, are in the keyring.
    keys: Cell<Option<(bool, bool)>>,
    key_row: RefCell<Option<adw::PasswordEntryRow>>,
    /// Each part's own way to show the settings as they are now.
    syncs: RefCell<Vec<Sync>>,
    /// Draws the list of models again, while it is open.
    picker: RefCell<Option<Rc<dyn Fn()>>>,
}

impl BackendPage {
    pub fn new(ai: &Rc<Ai>, config: &BackendConfig) -> Rc<Self> {
        let content = adw::PreferencesPage::new();
        let this = Rc::new(Self {
            ai: Rc::clone(ai),
            id: config.id.clone(),
            nav: widgets::page(&config.name, &adw::HeaderBar::new(), &content),
            content,
            models: RefCell::default(),
            turn: Cell::default(),
            keys: Cell::default(),
            key_row: RefCell::default(),
            syncs: RefCell::default(),
            picker: RefCell::default(),
        });
        this.on_sync(|this, config| this.nav.set_title(&config.name));
        this.add_status(config);
        match &config.kind {
            Kind::ChatGpt { .. } => this.add_accounts(),
            Kind::OpenAi { preset: OpenAiPreset::OpenRouter, .. } => this.add_openrouter(),
            Kind::OpenAi { preset: OpenAiPreset::LmStudio, .. } => {
                let row = lmstudio::Row::new(ai, &config.id);
                this.content.add(&row.group);
                this.on_sync(move |this, config| {
                    let models = this.models.borrow();
                    row.sync(&this.ai, config, models.as_ref().and_then(|m| m.as_ref().ok()).map(Vec::as_slice));
                });
            }
            Kind::Offline => {
                let row = offline::Row::new(ai, &config.id);
                this.content.add(&row.group);
                this.on_sync(move |this, _| row.sync(&this.ai, &this.id));
            }
            _ => {}
        }
        if !config.is_built_in() {
            this.add_connection(config);
        }
        if config.can_explain() {
            this.add_answers();
        }
        this.add_roles(config);
        this
    }

    fn on_sync(&self, sync: impl Fn(&Self, &BackendConfig) + 'static) {
        self.syncs.borrow_mut().push(Box::new(sync));
    }

    pub fn sync(&self) {
        let Some(config) = self.ai.config(&self.id) else { return };
        self.syncs.borrow().iter().for_each(|sync| sync(self, &config));
        let picker = self.picker.borrow().clone();
        if let Some(show) = picker {
            show();
        }
    }

    /// Asks the keyring, the Backend's status and its models again.
    pub fn reload(self: &Rc<Self>) {
        self.ai.check(&self.id);
        self.turn.set(self.turn.get() + 1);
        let Some(config) = self.ai.config(&self.id) else { return };
        let (this, turn) = (Rc::clone(self), self.turn.get());
        spawn(async move {
            let (typed, signed_in) = (config.key_account(), config.openrouter_account());
            // Only whether there is one: a key never comes to the window.
            let keys = off_main(move || (secrets::get(&typed).is_some(), secrets::get(&signed_in).is_some())).await;
            if this.turn.get() == turn {
                this.keys.set(keys);
                this.sync();
            } else {
                // The URL may have changed since, and this is for the old one.
                return;
            }
            let models = off_main(move || ai::backend(&config).models().map_err(|e| e.to_string())).await;
            if this.turn.get() == turn {
                *this.models.borrow_mut() = Some(models.unwrap_or_else(|| Err("Something went wrong while asking.".into())));
                this.sync();
            }
        });
    }

    fn add_status(self: &Rc<Self>, config: &BackendConfig) {
        let group = adw::PreferencesGroup::builder().description(about(config)).build();
        let icon = gtk::Image::new();
        let status = widgets::row("Status", "");
        status.add_prefix(&icon);
        let again = widgets::icon_button("view-refresh-symbolic", "Check Again");
        status.add_suffix(&again);
        let place = widgets::row("", "");
        let place_icon = gtk::Image::new();
        place.add_prefix(&place_icon);
        group.add(&status);
        group.add(&place);

        let (fix, test) = (widgets::button(""), widgets::button("Test"));
        fix.add_css_class("suggested-action");
        test.set_tooltip_text(Some("Translates 你好，世界"));
        let buttons = gtk::Box::builder().spacing(8).margin_top(12).build();
        buttons.append(&fix);
        buttons.append(&test);
        group.add(&buttons);
        let outcome =
            gtk::Label::builder().wrap(true).xalign(0.0).margin_top(8).visible(false).css_classes(["dim-label"]).build();
        outcome.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        group.add(&outcome);
        self.content.add(&group);

        again.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.reload()
        ));
        fix.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                let Some(Status::NeedsSetup(_, Some(fix))) = this.ai.status(&this.id) else { return };
                if let (Fix::EnterKey, Some(row)) = (&fix, this.key_row.borrow().as_ref()) {
                    row.grab_focus();
                }
                this.ai.perform(&this.id, &fix);
            }
        ));
        test.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            outcome,
            move |test| {
                let (test, outcome) = (test.clone(), outcome.clone());
                test.set_sensitive(false);
                outcome.set_label("Testing…");
                outcome.set_visible(true);
                spawn(async move {
                    outcome.set_label(&this.test().await);
                    test.set_sensitive(true);
                    this.ai.check(&this.id);
                });
            }
        ));
        self.on_sync(move |this, config| {
            let now = this.ai.status(&this.id);
            section::show_status(&icon, now.as_ref());
            status.set_subtitle(section::message(now.as_ref()));
            place.set_title(&section::place(config));
            place_icon.set_icon_name(Some(if config.is_on_device() {
                "computer-symbolic"
            } else {
                "network-workgroup-symbolic"
            }));
            // Signing in has its own part of the page.
            let now = match &now {
                Some(Status::NeedsSetup(_, Some(now))) if !matches!(now, Fix::ConnectChatGpt | Fix::ConnectOpenRouter) => {
                    Some(now)
                }
                _ => None,
            };
            fix.set_visible(now.is_some());
            fix.set_label(now.map_or("", section::fix_label));
        });
    }

    async fn test(&self) -> String {
        let Some(config) = self.ai.config(&self.id) else { return String::new() };
        let started = Instant::now();
        let reply = off_main(move || {
            let request = Request {
                system: "Translate to English. Reply with the translation only.".into(),
                user: "你好，世界".into(),
                expected_reply_length: 12,
                ..Request::new("", "")
            };
            let backend = ai::backend(&config);
            let Some(translator) = backend.translator() else {
                return backend.ask(&request, &Cancel::default(), &mut |_| {}).map(|reply| ai::visible(&reply.text));
            };
            let mut translation = String::new();
            translator.translate(&[request.user], Direction::Learn, &Cancel::default(), &mut |_, text| translation = text)?;
            Ok(translation)
        });
        match reply.await {
            Some(Ok(reply)) => format!("It works: “{reply}” in {:.1} s", started.elapsed().as_secs_f64()),
            Some(Err(error)) => error.to_string(),
            None => "Something went wrong.".into(),
        }
    }

    /// The row shown while the user is in the browser.
    fn add_waiting(self: &Rc<Self>, outer: &adw::PreferencesGroup) {
        // A list of its own, as one whose rows are all hidden still shows an edge.
        let group = adw::PreferencesGroup::builder().margin_top(12).build();
        outer.add(&group);
        let waiting = widgets::row("Continue in your browser…", "");
        waiting.add_prefix(&gtk::Spinner::builder().spinning(true).build());
        let cancel = widgets::button("Cancel");
        waiting.add_suffix(&cancel);
        group.add(&waiting);
        cancel.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.ai.cancel_sign_in(&this.id)
        ));
        let message = widgets::row("", "");
        message.add_css_class("property");
        group.add(&message);
        self.on_sync(move |this, _| {
            let is_signing_in = this.ai.is_signing_in(&this.id);
            waiting.set_visible(is_signing_in);
            let said = this.ai.messages.borrow().get(&this.id).cloned().unwrap_or_default();
            message.set_visible(!said.is_empty());
            group.set_visible(is_signing_in || !said.is_empty());
            message.set_subtitle(&said);
        });
    }

    fn add_accounts(self: &Rc<Self>) {
        let group = adw::PreferencesGroup::builder().title("Account").build();
        let sign_in = widgets::button("Continue with ChatGPT");
        sign_in.add_css_class("suggested-action");
        let another = widgets::button("Add Another Account");
        let buttons = gtk::Box::builder().spacing(8).margin_top(12).build();
        buttons.append(&sign_in);
        buttons.append(&another);
        let list = adw::PreferencesGroup::new();
        group.add(&list);
        self.add_waiting(&group);
        group.add(&buttons);
        self.content.add(&group);
        let more = adw::PreferencesGroup::new();
        let usage = widgets::link_row("Manage Usage", "In ChatGPT’s settings");
        usage.connect_activated(|_| open_url(USAGE));
        more.add(&usage);
        self.content.add(&more);

        sign_in.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.ai.sign_in(&this.id, this.ai.account())
        ));
        another.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.ai.sign_in(&this.id, None)
        ));
        let rows: RefCell<Vec<(ai::chatgpt::Account, adw::ActionRow, gtk::CheckButton)>> = RefCell::default();
        let this = Rc::downgrade(self);
        self.on_sync(move |page, _| {
            let accounts = page.ai.accounts.borrow().clone();
            if !rows.borrow().iter().map(|row| &row.0).eq(&accounts) {
                rows.borrow_mut().drain(..).for_each(|(_, row, _)| list.remove(&row));
                // Buttons that exclude each other need one to start from.
                let first = gtk::CheckButton::new();
                for account in &accounts {
                    let row = widgets::row(&account.label, "");
                    let check = gtk::CheckButton::builder().group(&first).valign(gtk::Align::Center).build();
                    row.add_prefix(&check);
                    row.set_activatable_widget(Some(&check));
                    let out = widgets::button("Sign Out");
                    out.set_tooltip_text(Some(&format!("Sign out of {}", account.label)));
                    row.add_suffix(&out);
                    let (page, id) = (this.clone(), account.id.clone());
                    check.connect_toggled(move |check| {
                        let Some(page) =
                            page.upgrade().filter(|page| check.is_active() && page.ai.account().as_ref() != Some(&id))
                        else {
                            return;
                        };
                        page.ai.choose_account(Some(id.clone()));
                    });
                    let (page, account_) = (this.clone(), account.clone());
                    out.connect_clicked(move |_| _ = page.upgrade().map(|page| page.ai.sign_out(account_.clone())));
                    list.add(&row);
                    rows.borrow_mut().push((account.clone(), row, check));
                }
            }
            let chosen = page.ai.account();
            for (account, _, check) in rows.borrow().iter() {
                check.set_active(Some(&account.id) == chosen.as_ref());
            }
            let must_sign_in = matches!(page.ai.status(&page.id), Some(Status::NeedsSetup(_, Some(Fix::ConnectChatGpt))));
            let idle = page.ai.signing_in.borrow().is_none();
            list.set_visible(!accounts.is_empty());
            sign_in.set_visible(accounts.is_empty() || must_sign_in);
            another.set_visible(!accounts.is_empty());
            buttons.set_sensitive(idle);
        });
    }

    fn add_openrouter(self: &Rc<Self>) {
        let group = adw::PreferencesGroup::builder().title("OpenRouter Account").build();
        let signed_in = widgets::row("Signed in with your browser", "");
        let out = widgets::button("Sign Out");
        signed_in.add_suffix(&out);
        group.add(&signed_in);
        self.add_waiting(&group);
        let keys = widgets::link_row("Manage Keys", "On openrouter.ai");
        keys.connect_activated(|_| open_url("https://openrouter.ai/settings/keys"));
        group.add(&keys);
        let sign_in = widgets::button("Sign In with OpenRouter");
        sign_in.add_css_class("suggested-action");
        sign_in.set_halign(gtk::Align::Start);
        sign_in.set_margin_top(12);
        group.add(&sign_in);
        self.content.add(&group);
        sign_in.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.ai.sign_in(&this.id, None)
        ));
        out.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                let Some(config) = this.ai.config(&this.id) else { return };
                spawn(async move {
                    off_main(move || ai::openrouter::sign_out(&config)).await;
                    this.ai.messages.borrow_mut().remove(&this.id);
                    this.reload();
                });
            }
        ));
        self.on_sync(move |this, config| {
            let official = origin(&url(config)) == origin(OpenAiPreset::OpenRouter.url());
            let (typed, browser) = this.keys.get().unwrap_or_default();
            signed_in.set_visible(browser);
            signed_in.set_subtitle(if official {
                ""
            } else {
                "That sign-in is only ever used at https://openrouter.ai, not at the URL below."
            });
            // With a key typed there is no need to, though one may.
            sign_in.set_visible(this.keys.get().is_some() && official && !browser);
            sign_in.set_css_classes(if typed { &[] } else { &["suggested-action"] });
            sign_in.set_sensitive(this.ai.signing_in.borrow().is_none());
        });
    }

    /// Shows a setting in a text row, unless it is the one the user is typing.
    fn show_in(&self, row: &adw::EntryRow, shown: Rc<RefCell<String>>, text: impl Fn(&BackendConfig) -> String + 'static) {
        let row = row.clone();
        self.on_sync(move |_, config| {
            let text = text(config);
            if *shown.borrow() != text {
                set_applied(&row, &text);
                *shown.borrow_mut() = text;
            }
        });
    }

    fn add_connection(self: &Rc<Self>, config: &BackendConfig) {
        let group = adw::PreferencesGroup::builder().title("Connection").build();
        self.content.add(&group);
        let name = adw::EntryRow::builder().title("Name").build();
        group.add(&name);
        let shown: Rc<RefCell<String>> = Rc::default();
        self.show_in(&name, Rc::clone(&shown), |config| config.name.clone());
        name.connect_changed(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| {
                let text = row.text().to_string();
                let is_empty = text.trim().is_empty();
                set_error(row.upcast_ref(), is_empty);
                if !is_empty && *shown.borrow() != text {
                    shown.replace(text.clone());
                    this.ai.edit(&this.id, |config| config.name = text);
                }
            }
        ));
        match &config.kind {
            Kind::Acp { preset, .. } => self.add_command(&group, *preset),
            kind @ Kind::Google { .. } => {
                self.add_key(&group, kind);
                let get =
                    widgets::link_row("Get a Key", "In Google Cloud: turn on the Cloud Translation API, then create an API key");
                get.connect_activated(|_| open_url("https://console.cloud.google.com/apis/library/translate.googleapis.com"));
                group.add(&get);
            }
            kind => {
                self.add_url(&group);
                // LM Studio and Ollama have no keys.
                if !matches!(kind, Kind::OpenAi { preset: OpenAiPreset::LmStudio | OpenAiPreset::Ollama, .. }) {
                    self.add_key(&group, kind);
                }
            }
        }
    }

    fn add_url(self: &Rc<Self>, group: &adw::PreferencesGroup) {
        let row = adw::EntryRow::builder().title("URL").show_apply_button(true).input_purpose(gtk::InputPurpose::Url).build();
        let usual = widgets::icon_button("edit-undo-symbolic", "Use the Usual URL");
        row.add_suffix(&usual);
        group.add(&row);
        self.show_in(&row, Rc::default(), url);
        // Nothing is sent to an address while it is being typed.
        row.connect_changed(|row| set_error(row.upcast_ref(), false));
        row.connect_apply(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| {
                let row = row.clone();
                spawn(async move { this.apply_url(&row, row.text().into()).await });
            }
        ));
        usual.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            row,
            move |_| {
                let Some(usual) = this.ai.config(&this.id).and_then(|config| usual_url(&config)) else { return };
                spawn(async move { this.apply_url(&row, usual).await });
            }
        ));
        self.on_sync(move |_, config| usual.set_visible(usual_url(config).is_some_and(|usual| usual != url(config))));
    }

    /// A key typed for one address isn't sent to another unless the user says so.
    async fn apply_url(self: &Rc<Self>, row: &adw::EntryRow, typed: String) {
        let Some(config) = self.ai.config(&self.id) else { return };
        let old = url(&config);
        let Some(new) = tidy_url(&typed, matches!(config.kind, Kind::Anthropic { .. })) else {
            set_applied(row, &typed);
            set_error(row.upcast_ref(), true);
            return self.ai.shell.toast("A URL starts with http:// or https://, then the server’s name.");
        };
        let mut with_key = false;
        if origin(&old) != origin(&new) && config.takes_key() {
            let account = config.key_account();
            if off_main(move || secrets::get(&account).is_some()).await != Some(false) {
                let (from, to) = (origin(&old).unwrap_or_default(), origin(&new).unwrap_or_default());
                let plain = if new.starts_with("http://") { ", without encryption" } else { "" };
                let body =
                    format!("The key saved for “{}” was for {from}. Kandong would now send it to {to}{plain}.", config.name);
                let dialog = adw::AlertDialog::new(Some("Use the Saved Key at the New URL?"), Some(&body));
                dialog.add_responses(&[("cancel", "_Cancel"), ("delete", "_Delete the Key"), ("send", "_Use It There")]);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");
                match dialog.choose_future(Some(&self.ai.shell.window)).await.as_str() {
                    "send" => with_key = true,
                    "delete" => {
                        let account = config.key_account();
                        let delete = move || {
                            secrets::delete(&account);
                            secrets::get(&account).is_some()
                        };
                        if off_main(delete).await != Some(false) {
                            self.ai.shell.toast("The key is still in your keyring. It won’t be sent to the new URL.");
                        }
                    }
                    _ => return set_applied(row, &old),
                }
            }
        }
        let app = &self.ai.shell.app;
        let was_local = app.settings().local_backend == self.id;
        self.ai.edit(&self.id, |now| {
            // Only the key that was asked about: another may have been saved meanwhile.
            let is_same = now.key == config.key && now.origin() == config.origin();
            now.move_to(&new, with_key && is_same);
        });
        // Even if only the way it was typed changed.
        set_applied(row, &new);
        if was_local && app.settings().local_backend != self.id {
            self.ai.shell.toast(&format!("{} is no longer the Local Backend, as it isn’t on this computer", config.name));
        }
    }

    fn add_key(self: &Rc<Self>, group: &adw::PreferencesGroup, kind: &Kind) {
        let row = adw::PasswordEntryRow::builder().show_apply_button(true).build();
        let delete = widgets::icon_button("user-trash-symbolic", "Delete the Saved Key");
        row.add_suffix(&delete);
        group.add(&row);
        row.connect_apply(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| {
                let (key, row) = (row.text().trim().to_owned(), row.clone());
                let Some(config) = this.ai.config(&this.id).filter(|_| !key.is_empty()) else { return };
                spawn(async move {
                    let (label, new) = (format!("Kandong: API key for {}", config.name), config.new_key());
                    let account = new.account.clone();
                    let saved = off_main(move || secrets::set(&account, &label, &key)).await;
                    match saved.unwrap_or_else(|| Err("The key wasn’t saved.".into())) {
                        Ok(()) => {
                            // If the Backend was deleted meanwhile, the new one is what nobody needs.
                            let mut unused = new.account.clone();
                            let saved = this.ai.shell.app.try_update_settings(|settings| {
                                if let Some(config) = settings.backends.iter_mut().find(|b| b.id == this.id) {
                                    unused = config.key_account();
                                    config.key = Some(new);
                                }
                            });
                            match saved {
                                Ok(()) => _ = off_main(move || secrets::delete(&unused)).await,
                                // The settings on disk still need the old one.
                                Err(error) => {
                                    this.ai.shell.toast(&format!("The new key will be forgotten when Kandong quits: {error}"));
                                }
                            }
                            set_applied(row.upcast_ref(), "");
                            this.reload();
                        }
                        Err(error) => this.ai.shell.toast(&error),
                    }
                });
            }
        ));
        delete.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                let Some(config) = this.ai.config(&this.id) else { return };
                spawn(async move {
                    off_main(move || secrets::delete(&config.key_account())).await;
                    this.reload();
                });
            }
        ));
        *self.key_row.borrow_mut() = Some(row.clone());
        let is_needed = match kind {
            Kind::OpenAi { preset, .. } => preset.needs_key(),
            _ => true,
        };
        self.on_sync(move |this, config| {
            let (is_saved, browser) = this.keys.get().unwrap_or_default();
            let elsewhere = config.key.as_ref().filter(|_| is_saved && !config.takes_key());
            let elsewhere = elsewhere.map(|key| format!("API Key (the saved one is only for {})", key.origin));
            row.set_title(match (is_saved, is_needed && !browser) {
                (true, _) => elsewhere.as_deref().unwrap_or("API Key (one is saved in your keyring)"),
                (false, true) => "API Key",
                (false, false) => "API Key (optional)",
            });
            delete.set_visible(is_saved);
        });
    }

    fn add_command(self: &Rc<Self>, group: &adw::PreferencesGroup, preset: AcpPreset) {
        // Applied when finished, as half a command could be another program.
        let title = if preset == AcpPreset::Other { "Command" } else { "Command (found by itself if empty)" };
        let row = adw::EntryRow::builder().title(title).show_apply_button(true).build();
        group.add(&row);
        self.show_in(&row, Rc::default(), |config| match &config.kind {
            Kind::Acp { command, .. } => command.clone(),
            _ => String::new(),
        });
        row.connect_apply(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| {
                let text = row.text().trim().to_owned();
                this.ai.edit(&this.id, |config| {
                    if let Kind::Acp { command, .. } = &mut config.kind {
                        *command = text;
                    }
                });
            }
        ));
        if preset != AcpPreset::Other {
            return;
        }
        let row = adw::EntryRow::builder().title("Arguments").show_apply_button(true).build();
        group.add(&row);
        self.show_in(&row, Rc::default(), |config| match &config.kind {
            Kind::Acp { arguments, .. } => join_words(arguments),
            _ => String::new(),
        });
        row.connect_changed(|row| set_error(row.upcast_ref(), false));
        row.connect_apply(clone!(
            #[weak(rename_to = this)]
            self,
            move |row| match split_words(&row.text()) {
                Some(words) => this.ai.edit(&this.id, |config| {
                    if let Kind::Acp { arguments, .. } = &mut config.kind {
                        *arguments = words;
                    }
                }),
                None => {
                    set_error(row.upcast_ref(), true);
                    this.ai.shell.toast("A quotation mark isn’t closed");
                }
            }
        ));
    }

    /// The model the Backend answers with, if it is known.
    fn model(&self, config: &BackendConfig) -> Option<Model> {
        let models = self.models.borrow();
        let models = models.as_ref()?.as_ref().ok()?;
        if config.model.is_empty() { models.first() } else { models.iter().find(|model| model.id == config.model) }.cloned()
    }

    fn add_answers(self: &Rc<Self>) {
        let group = adw::PreferencesGroup::builder().title("Answers").build();
        let model = widgets::row("Model", "");
        model.set_activatable(true);
        model.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        group.add(&model);
        model.connect_activated(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.pick_model()
        ));
        self.on_sync(move |this, config| {
            let known = this.model(config);
            model.set_subtitle(&match (config.model.as_str(), known) {
                ("", Some(first)) => format!("The first one offered: {}", first.name),
                ("", None) => "The first one offered".into(),
                (_, Some(known)) => known.name,
                (id, None) => id.to_owned(),
            });
        });

        for (title, task) in [("Thinking When Translating", Task::Translate), ("Thinking When Explaining", Task::Explain)] {
            let choice = Choice::<String>::new(title, "");
            group.add(&choice.row);
            choice.connect_picked(clone!(
                #[weak(rename_to = this)]
                self,
                move |level| this.ai.edit(&this.id, |config| {
                    let mut thinking = config.thinking();
                    match task {
                        Task::Translate => thinking.translate = level,
                        Task::Explain => thinking.explain = level,
                    }
                    // The default may change in a later version, so it is kept as "no choice".
                    let default = BackendConfig { thinking: None, ..config.clone() }.thinking();
                    config.thinking = Some(thinking).filter(|thinking: &Thinking| *thinking != default);
                })
            ));
            self.on_sync(move |this, config| {
                let now = config.thinking().of(task).to_owned();
                let offered = this.model(config).map(|model| model.thinking_levels).unwrap_or_default();
                let usual: &[&str] = match &config.kind {
                    Kind::Anthropic { .. } => &["off", "low", "medium", "high", "max"],
                    Kind::Acp { .. } => &["off", "low", "medium", "high", "xhigh"],
                    _ => &["off", "minimal", "low", "medium", "high"],
                };
                let offered = if offered.is_empty() { usual.iter().map(ToString::to_string).collect() } else { offered };
                let mut levels = vec![(String::new(), "Model default".to_owned())];
                levels.extend(offered.iter().filter(|level| !level.is_empty()).map(|level| (level.clone(), level_name(level))));
                let is_offered = levels.iter().any(|(level, _)| *level == now);
                if !is_offered {
                    levels.push((now.clone(), level_name(&now)));
                }
                choice.row.set_subtitle(if is_offered { "" } else { "This model doesn’t offer it, so the nearest is used" });
                choice.set(levels, &now);
            });
        }

        let images = Choice::new("Reads Images", "");
        group.add(&images.row);
        images.connect_picked(clone!(
            #[weak(rename_to = this)]
            self,
            move |vision| this.ai.edit(&this.id, |config| config.vision = vision)
        ));
        self.on_sync(move |this, config| {
            let on_this_computer = "Kandong reads the text in pictures on this computer, and sends only that";
            images.row.set_subtitle(match (config.vision, this.model(config).and_then(|model| model.reads_images)) {
                (Vision::Yes, _) | (Vision::Auto, Some(true)) => "Pictures you look up are sent to the model",
                (Vision::Auto, None) => "Pictures are sent only to a model known to read them",
                _ => on_this_computer,
            });
            images.set([(Vision::Auto, "Detect"), (Vision::Yes, "Yes"), (Vision::No, "No")], &config.vision);
        });

        let reading = Choice::new("Reading Corrections", "");
        group.add(&reading.row);
        reading.connect_picked(clone!(
            #[weak(rename_to = this)]
            self,
            move |mode| this.ai.edit(&this.id, |config| config.reading_mode = mode)
        ));
        self.on_sync(move |_, config| {
            let all = [(ReadingMode::Off, "Off"), (ReadingMode::Choose, "Choose"), (ReadingMode::Free, "Correct freely")];
            let all = all.map(|(mode, name)| (Some(mode), name));
            let recommended = (None, "Recommended");
            reading.row.set_subtitle(match config.reading_mode() {
                ReadingMode::Off => "The dictionary’s pinyin is kept as it is",
                ReadingMode::Choose => "It chooses among the dictionary’s pinyin for the context, as with 还 hái or huán",
                ReadingMode::Free => "It may change the dictionary’s pinyin for the context, as with 还 hái or huán",
            });
            reading.set(std::iter::once(recommended).chain(all), &config.reading_mode);
        });
        self.content.add(&group);
    }

    fn add_roles(self: &Rc<Self>, config: &BackendConfig) {
        let group = adw::PreferencesGroup::builder().title("Use").build();
        let role = |title: &str, subtitle: &str, set: fn(&mut crate::settings::Settings) -> &mut String| {
            let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).build();
            group.add(&row);
            row.connect_active_notify(clone!(
                #[weak(rename_to = this)]
                self,
                move |row| this.ai.shell.app.update_settings(|settings| {
                    let role = set(settings);
                    if row.is_active() {
                        role.clone_from(&this.id);
                    } else if *role == this.id {
                        role.clear();
                    }
                })
            ));
            row
        };
        let default = role("Default Backend", "Answers Lookups", |settings| &mut settings.default_backend);
        let local = role("Local Backend", "Answers those made with ⇧ or --local", |settings| &mut settings.local_backend);
        self.on_sync(move |this, config| {
            let settings = this.ai.shell.app.settings();
            default.set_active(settings.default_backend == this.id);
            local.set_active(settings.local_backend == this.id);
            local.set_visible(config.is_on_device());
        });
        self.content.add(&group);
        if config.is_built_in() {
            return;
        }
        let remove =
            gtk::Button::builder().label("Remove…").halign(gtk::Align::Start).css_classes(["destructive-action"]).build();
        remove.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| _ = this.ai.config(&this.id).map(|config| this.ai.remove(config))
        ));
        let group = adw::PreferencesGroup::new();
        group.add(&remove);
        self.content.add(&group);
    }

    /// Picks from what the Backend offers, or takes a name typed.
    fn pick_model(self: &Rc<Self>) {
        let search = gtk::SearchEntry::builder().placeholder_text("Search, or type a model’s name").hexpand(true).build();
        let list = gtk::gio::ListStore::new::<BoxedAnyObject>();
        let (view, scroller) = widgets::list_view(
            &list,
            |model: &Model| &model.name,
            |model| {
                let row = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
                row.append(&widgets::text(&model.name, 2, &[]));
                let images = (model.reads_images == Some(true)).then_some("Reads images");
                let id = (model.id != model.name).then_some(model.id.as_str());
                let about: Vec<&str> = id.into_iter().chain(images).filter(|part| !part.is_empty()).collect();
                if !about.is_empty() {
                    row.append(&widgets::text(&about.join(" · "), 1, &["caption", "dim-label"]));
                }
                row.upcast()
            },
        );
        let said = gtk::Label::builder().wrap(true).xalign(0.0).margin_start(18).margin_end(18).margin_bottom(6).build();
        said.set_css_classes(&["dim-label"]);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&widgets::search_bar(&search));
        content.append(&said);
        content.append(&scroller);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        let dialog = adw::Dialog::builder().title("Model").content_width(460).content_height(560).child(&toolbar).build();

        let show: Rc<dyn Fn()> = Rc::new(clone!(
            #[weak(rename_to = this)]
            self,
            #[strong]
            list,
            #[weak]
            search,
            move || {
                let typed = search.text().trim().to_owned();
                let models = this.models.borrow();
                said.set_visible(!matches!(&*models, Some(Ok(_))));
                said.set_label(match &*models {
                    None => "Asking what it offers…",
                    Some(Ok(_)) => "",
                    Some(Err(error)) => error,
                });
                let offered = models.as_ref().and_then(|models| models.as_ref().ok()).map(Vec::as_slice).unwrap_or_default();
                let wanted = typed.to_lowercase();
                let found =
                    offered.iter().filter(|m| m.id.to_lowercase().contains(&wanted) || m.name.to_lowercase().contains(&wanted));
                let named = |id: &str, name: String| Model { id: id.into(), name, ..Model::default() };
                let first = typed.is_empty().then(|| named("", "The first one offered".into()));
                let other = (!typed.is_empty() && !offered.iter().any(|model| model.id == typed))
                    .then(|| named(&typed, format!("Use “{typed}”")));
                widgets::update(&list, first.into_iter().chain(found.cloned()).chain(other).collect());
            }
        ));
        show();
        *self.picker.borrow_mut() = Some(Rc::clone(&show));
        search.connect_search_changed(move |_| show());
        let pick = clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            dialog,
            #[strong]
            list,
            move |at: u32| {
                if let Some(model) = list.item(at).and_then(|object| widgets::item::<Model>(&object)) {
                    this.ai.edit(&this.id, |config| config.model = model.id);
                    dialog.close();
                }
            }
        );
        // Enter in the search takes the first one found.
        search.connect_activate(clone!(
            #[strong]
            pick,
            move |_| pick(0)
        ));
        view.connect_activate(move |_, at| pick(at));
        dialog.connect_closed(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| _ = this.picker.take()
        ));
        dialog.set_focus(Some(&search));
        dialog.present(Some(&self.ai.shell.window));
    }
}

fn set_error(row: &gtk::Widget, is_wrong: bool) {
    if is_wrong { row.add_css_class("error") } else { row.remove_css_class("error") }
}

/// Sets a text row's text as if it had been applied, so that its Apply button isn't shown.
fn set_applied(row: &adw::EntryRow, text: &str) {
    let has_button = row.shows_apply_button();
    row.set_show_apply_button(false);
    row.set_text(text);
    row.set_show_apply_button(has_button);
}

fn level_name(level: &str) -> String {
    match level {
        "xhigh" => "Extra high".into(),
        // From a server, so it may be anything.
        level => level
            .chars()
            .next()
            .map(|first| first.to_uppercase().collect::<String>() + &level[first.len_utf8()..])
            .unwrap_or_default(),
    }
}

fn url(config: &BackendConfig) -> String {
    match &config.kind {
        Kind::Anthropic { url } | Kind::OpenAi { url, .. } => url.clone(),
        _ => String::new(),
    }
}

fn usual_url(config: &BackendConfig) -> Option<String> {
    match &config.kind {
        Kind::OpenAi { preset: OpenAiPreset::Other, .. } => None,
        Kind::OpenAi { preset, .. } => Some(preset.url().into()),
        Kind::Anthropic { .. } => Some(url(&BackendConfig::anthropic())),
        _ => None,
    }
}

/// A URL as `Kind` has it, or `None` if it isn't one.
fn tidy_url(typed: &str, is_anthropic: bool) -> Option<String> {
    let url = typed.trim().trim_end_matches('/');
    let uri = glib::Uri::parse(url, glib::UriFlags::NONE).ok()?;
    if !["http", "https"].contains(&uri.scheme().to_lowercase().as_str()) || uri.host().is_none_or(|host| host.is_empty()) {
        return None;
    }
    Some(match is_anthropic {
        true => url.strip_suffix("/v1").unwrap_or(url).to_owned(),
        // Only an address with no path: some servers have their own.
        false if uri.path().is_empty() => format!("{url}/v1"),
        false => url.to_owned(),
    })
}

/// Arguments as a shell would read them, or `None` if a quotation mark isn't closed.
fn split_words(text: &str) -> Option<Vec<String>> {
    if text.trim().is_empty() {
        return Some(vec![]);
    }
    Some(glib::shell_parse_argv(text).ok()?.into_iter().map(|word| word.to_string_lossy().into_owned()).collect())
}

fn join_words(words: &[String]) -> String {
    let is_plain = |word: &str| !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || "-_=./:,@+".contains(c));
    let quoted = words
        .iter()
        .map(|word| if is_plain(word) { word.clone() } else { glib::shell_quote(word).to_string_lossy().into_owned() });
    quoted.collect::<Vec<_>>().join(" ")
}

fn about(config: &BackendConfig) -> &'static str {
    match &config.kind {
        Kind::ChatGpt { .. } => {
            "Uses an eligible ChatGPT plan, such as Plus or Pro. There is no key to copy and nothing to install."
        }
        Kind::Anthropic { .. } => "Claude, through Anthropic’s API. It needs a key, which is kept in your keyring.",
        Kind::Acp { .. } => {
            "Only use agents you trust. Kandong runs each one in an empty folder and refuses its requests to use tools, but can’t stop the program itself from doing anything else. Sign in to it in a terminal first."
        }
        Kind::Google { .. } => {
            "Translates quickly, through Google Cloud. It can’t explain, correct pinyin or use your Terms and Context. It needs a key, which is kept in your keyring, and a Google Cloud project with billing turned on: Google charges for what you translate past its free monthly amount."
        }
        Kind::Offline => {
            "Translates on this computer with the models Firefox uses for web pages: free, private and without the internet. It is less accurate than an AI, above all with slang, and can’t explain, correct pinyin or use your Terms and Context."
        }
        Kind::OpenAi { preset, .. } => match preset {
            OpenAiPreset::LmStudio => {
                "Runs models on this computer. Install LM Studio and start its server (Developer tab, or “lms server start”), then download a model. Thinking makes small models slow, so Kandong translates with it off."
            }
            OpenAiPreset::Ollama => {
                "Runs models on this computer, apart from its own cloud models. Install Ollama, then “ollama pull” a model."
            }
            OpenAiPreset::OpenRouter => {
                "One account for Claude, Gemini, Qwen, DeepSeek and more. Sign in with your browser, or type a key. Either is kept in your keyring."
            }
            OpenAiPreset::OpenAi => {
                "OpenAI’s API, which is paid for apart from a ChatGPT plan. It needs a key, which is kept in your keyring."
            }
            OpenAiPreset::Other => {
                "Any server with OpenAI’s chat completions API. If it needs a key, the key is kept in your keyring."
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidies_urls() {
        let tidy = |url| tidy_url(url, false);
        assert_eq!(tidy(" http://localhost:1234/ ").as_deref(), Some("http://localhost:1234/v1"));
        assert_eq!(tidy("https://a.example/v1/").as_deref(), Some("https://a.example/v1"));
        assert_eq!(tidy("https://a.example/v1beta/openai").as_deref(), Some("https://a.example/v1beta/openai"));
        assert_eq!(tidy_url("https://api.anthropic.com/v1/", true).as_deref(), Some("https://api.anthropic.com"));
        for wrong in ["", "localhost:1234", "file:///etc/passwd", "https://", "ftp://a.example"] {
            assert_eq!(tidy(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn splits_arguments() {
        let words = split_words(r#"acp --stdio --flag "hello world" 'single arg' escaped\ space"#).unwrap();
        assert_eq!(words, ["acp", "--stdio", "--flag", "hello world", "single arg", "escaped space"]);
        assert_eq!(split_words(&join_words(&words)).unwrap(), words);
        assert_eq!(split_words(" "), Some(vec![]));
        assert_eq!(split_words("\"open"), None);
    }
}
