//! AI: which Backend answers, and every Backend's status. Each has a page of its own: `backend_page`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use gtk::glib::clone;

use super::backend_page::BackendPage;
use super::widgets::Choice;
use super::{Shell, off_main, spawn, widgets};
use crate::ai::chatgpt::{self, Account};
use crate::ai::{self, Cancel, Fix, Model, Status, acp, openrouter};
use crate::app::{self, open_url};
use crate::secrets;
use crate::settings::{AcpPreset, BackendConfig, CHATGPT, Kind, OpenAiPreset};

pub const USAGE: &str = "https://chatgpt.com/settings/usage";

/// A recommended model on its way into LM Studio, or Offline Translate's files.
pub enum Download {
    /// How much of it is there, from 0 to 1.
    Under(f64, Cancel),
    Failed(String),
}

pub struct Ai {
    pub shell: Rc<Shell>,
    pub nav: adw::NavigationView,
    default: Rc<Choice<String>>,
    local: Rc<Choice<String>>,
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<(String, adw::ActionRow, gtk::Image)>>,
    open_page: RefCell<Option<Rc<BackendPage>>>,
    /// As they were when last drawn, to see which changed.
    configs: RefCell<Vec<BackendConfig>>,
    statuses: RefCell<HashMap<String, Status>>,
    /// The latest check of each, so that a slower earlier one is dropped.
    checks: RefCell<HashMap<String, u64>>,
    installed: RefCell<Vec<AcpPreset>>,
    pub accounts: RefCell<Vec<Account>>,
    /// The Backend being signed in to through the browser. One at a time.
    pub signing_in: RefCell<Option<(String, Cancel)>>,
    /// What the last sign-in or sign-out said, by Backend.
    pub messages: RefCell<HashMap<String, String>>,
    pub downloads: RefCell<HashMap<String, Download>>,
}

impl Ai {
    pub fn new(shell: &Rc<Shell>) -> Rc<Self> {
        let default = Choice::new("Default Backend", "Answers Lookups");
        let local = Choice::new("Local Backend", "Answers those made with ⇧ or --local");
        let roles = adw::PreferencesGroup::builder()
            .description("The Local Backend is for text you’d rather keep on this computer, such as private messages. Only one that runs on this computer can be it.")
            .build();
        roles.add(&default.row);
        roles.add(&local.row);
        let add = gtk::Button::builder().css_classes(["flat"]).valign(gtk::Align::Center).build();
        add.set_child(Some(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label("Add…").build()));
        add.set_tooltip_text(Some("Add a Backend"));
        let group = adw::PreferencesGroup::builder().title("Backends").header_suffix(&add).build();
        let content = adw::PreferencesPage::new();
        content.add(&roles);
        content.add(&group);
        let nav = adw::NavigationView::new();
        nav.push(&widgets::page("AI", &adw::HeaderBar::new(), &content));

        let this = Rc::new(Self {
            shell: Rc::clone(shell),
            nav,
            default,
            local,
            group,
            rows: RefCell::default(),
            open_page: RefCell::default(),
            configs: RefCell::default(),
            statuses: RefCell::default(),
            checks: RefCell::default(),
            installed: RefCell::default(),
            accounts: RefCell::default(),
            signing_in: RefCell::default(),
            messages: RefCell::default(),
            downloads: RefCell::default(),
        });
        let app = Rc::clone(&shell.app);
        this.default.connect_picked(move |id| app.update_settings(|settings| settings.default_backend = id));
        let app = Rc::clone(&shell.app);
        this.local.connect_picked(move |id| app.update_settings(|settings| settings.local_backend = id));
        add.connect_clicked(clone!(
            #[weak]
            this,
            move |_| this.add()
        ));
        this.nav.connect_popped(clone!(
            #[weak]
            this,
            move |_, page| {
                let page = page.clone();
                // Not while GTK is still using it.
                glib::idle_add_local_once(move || {
                    let gone = this.open_page.borrow_mut().take_if(|open| open.nav == page);
                    drop(gone);
                });
            }
        ));
        this
    }

    pub fn config(&self, id: &str) -> Option<BackendConfig> {
        self.shell.app.settings().backend(id).cloned()
    }

    /// Changes one Backend's settings.
    pub fn edit(&self, id: &str, edit: impl FnOnce(&mut BackendConfig)) {
        self.shell.app.update_settings(|settings| {
            if let Some(config) = settings.backends.iter_mut().find(|b| b.id == id) {
                edit(config);
            }
        });
    }

    pub fn status(&self, id: &str) -> Option<Status> {
        self.statuses.borrow().get(id).cloned()
    }

    fn open_page(&self) -> Option<Rc<BackendPage>> {
        self.open_page.borrow().clone()
    }

    /// Draws the open Backend's page again.
    pub fn sync_page(&self) {
        if let Some(page) = self.open_page() {
            page.sync();
        }
    }

    pub fn page_models(&self, id: &str) -> Option<Vec<Model>> {
        self.open_page().filter(|page| page.id == id)?.models.borrow().as_ref()?.as_ref().ok().cloned()
    }

    /// Asks again what a Backend offers and whether it is ready.
    pub fn reload_page(self: &Rc<Self>, id: &str) {
        match self.open_page().filter(|page| page.id == id) {
            Some(page) => page.reload(),
            None => self.check(id),
        }
    }

    /// Opens a Backend's page, or the list.
    pub fn open(self: &Rc<Self>, id: Option<&str>) {
        if let Some(open) = self.open_page() {
            if Some(open.id.as_str()) == id {
                return;
            }
            self.nav.pop();
            *self.open_page.borrow_mut() = None;
        }
        if let Some(config) = id.and_then(|id| self.config(id)) {
            let page = BackendPage::new(self, &config);
            *self.open_page.borrow_mut() = Some(Rc::clone(&page));
            page.sync();
            page.reload();
            self.nav.push(&page.nav);
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        self.sync();
        for config in self.shell.app.settings().backends {
            self.check(&config.id);
        }
        self.load_accounts();
        let this = Rc::clone(self);
        spawn(async move {
            let installed = off_main(acp::installed).await.unwrap_or_default();
            *this.installed.borrow_mut() = installed;
        });
    }

    /// Checks again those that couldn't answer.
    pub fn check_unready(self: &Rc<Self>) {
        let unready: Vec<_> = self.statuses.borrow().iter().filter(|(_, s)| !s.is_ready()).map(|(id, _)| id.clone()).collect();
        for id in unready {
            // Its models come with it: a server that was off may be on.
            self.reload_page(&id);
        }
    }

    pub fn settings_changed(self: &Rc<Self>) {
        let (before, now) = (self.configs.borrow().clone(), self.shell.app.settings().backends);
        self.sync();
        for config in &now {
            let old = before.iter().find(|old| old.id == config.id);
            let moved = old.is_none_or(|old| old.kind != config.kind);
            if moved {
                // A download is for one server.
                if let Some(Download::Under(_, cancel)) = self.downloads.borrow().get(&config.id) {
                    cancel.cancel();
                }
                self.reload_page(&config.id);
            } else if old.is_some_and(|old| old.model != config.model) {
                self.check(&config.id);
            }
        }
        let is_agent = |config: &&BackendConfig| matches!(config.kind, Kind::Acp { .. });
        if before.iter().filter(is_agent).any(|old| !now.iter().any(|config| config.id == old.id && config.kind == old.kind)) {
            spawn(async { _ = off_main(acp::stop_all).await });
        }
    }

    /// Asks whether a Backend can answer.
    pub fn check(self: &Rc<Self>, id: &str) {
        let Some(config) = self.config(id) else { return };
        let check = {
            let mut checks = self.checks.borrow_mut();
            let check = checks.entry(id.to_owned()).or_default();
            *check += 1;
            *check
        };
        let (this, id) = (Rc::clone(self), id.to_owned());
        spawn(async move {
            // Several changes at once are one check.
            glib::timeout_future(Duration::from_millis(150)).await;
            if this.checks.borrow().get(&id) != Some(&check) {
                return;
            }
            let status = off_main(move || ai::backend(&config).status()).await;
            if this.checks.borrow().get(&id) == Some(&check) {
                let status = status.unwrap_or(Status::Unavailable("Something went wrong while checking it.".into()));
                this.statuses.borrow_mut().insert(id, status);
                this.sync();
            }
        });
    }

    pub fn load_accounts(self: &Rc<Self>) {
        let this = Rc::clone(self);
        spawn(async move {
            let accounts = off_main(chatgpt::accounts).await.unwrap_or_default();
            *this.accounts.borrow_mut() = accounts;
            this.sync_page();
        });
    }

    fn sync(self: &Rc<Self>) {
        let settings = self.shell.app.settings();
        let choices = |wanted: fn(&BackendConfig) -> bool| {
            let some = settings.backends.iter().filter(|b| wanted(b)).map(|b| (b.id.clone(), b.name.clone()));
            std::iter::once((String::new(), "None".to_owned())).chain(some).collect::<Vec<_>>()
        };
        self.default.set(choices(|_| true), &settings.default_backend);
        let has_default = settings.backend(&settings.default_backend).is_some();
        self.default.row.set_subtitle(if has_default { "Answers Lookups" } else { "Choose or add one to have text translated" });
        let local = choices(BackendConfig::is_on_device);
        self.local.row.set_sensitive(local.len() > 1);
        self.local.set(local, &settings.local_backend);

        let is_same = {
            let rows = self.rows.borrow();
            rows.len() == settings.backends.len() && rows.iter().zip(&settings.backends).all(|(row, b)| row.0 == b.id)
        };
        if !is_same {
            self.rows.borrow_mut().drain(..).for_each(|(_, row, _)| self.group.remove(&row));
            let rows = settings.backends.iter().map(|config| {
                let icon = gtk::Image::new();
                let row = adw::ActionRow::builder().activatable(true).use_markup(false).subtitle_lines(4).build();
                row.add_prefix(&icon);
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                row.connect_activated(clone!(
                    #[weak(rename_to = this)]
                    self,
                    #[strong(rename_to = id)]
                    config.id,
                    move |_| this.open(Some(&id))
                ));
                self.group.add(&row);
                (config.id.clone(), row, icon)
            });
            *self.rows.borrow_mut() = rows.collect();
        }
        let statuses = self.statuses.borrow();
        for ((_, row, icon), config) in self.rows.borrow().iter().zip(&settings.backends) {
            let status = statuses.get(&config.id);
            show_status(icon, status);
            let mut roles = vec![];
            roles.extend((settings.default_backend == config.id).then_some("Default Backend"));
            roles.extend((settings.local_backend == config.id).then_some("Local Backend"));
            let lines = [roles.join(" · "), message(status).into(), place(config)];
            row.set_title(&config.name);
            row.set_subtitle(&lines.into_iter().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n"));
        }
        drop(statuses);
        *self.configs.borrow_mut() = settings.backends;
        self.sync_page();
    }

    fn add(self: &Rc<Self>) {
        let content = adw::PreferencesPage::new();
        let dialog = adw::Dialog::builder().title("Add a Backend").content_width(480).content_height(640).build();
        let installed = self.installed.borrow().clone();
        let new = |config: BackendConfig, about: &str| (config, about.to_owned());
        let server = |preset, about| new(BackendConfig::openai(preset), about);
        let agent = |preset| {
            let is_installed = installed.contains(&preset);
            let about = if is_installed { "Installed on this computer" } else { "Not found on this computer" };
            new(
                BackendConfig::acp(preset),
                if preset == AcpPreset::Other { "Any program that speaks the Agent Client Protocol" } else { about },
            )
        };
        let groups = [
            (
                "On This Computer",
                "Free and private, and needs a computer with enough memory.",
                vec![
                    server(OpenAiPreset::LmStudio, "Kandong can download a model that suits this computer"),
                    server(OpenAiPreset::Ollama, "For models you have pulled"),
                ],
            ),
            (
                "Online Services",
                "Text you look up is sent to them.",
                vec![
                    new(BackendConfig::anthropic(), "Anthropic’s API, with a key"),
                    server(OpenAiPreset::OpenRouter, "Claude, Gemini, Qwen, DeepSeek and more, with a browser sign-in or a key"),
                    server(OpenAiPreset::OpenAi, "OpenAI’s API, with a key. For a ChatGPT plan, use the ChatGPT Backend"),
                    new(BackendConfig::google(), "Translation only, with a Google Cloud key"),
                ],
            ),
            ("Coding Agents", "Programs you have signed in to in a terminal. They may send text over the internet.", {
                AcpPreset::ALL.map(agent).into()
            }),
            ("Something Else", "", vec![server(OpenAiPreset::Other, "Any server with OpenAI’s chat completions API")]),
        ];
        for (title, about, choices) in groups {
            let group = adw::PreferencesGroup::builder().title(title).description(about).build();
            for (config, about) in choices {
                let row = widgets::row(&config.name, &about);
                row.set_activatable(true);
                row.add_suffix(&gtk::Image::from_icon_name("list-add-symbolic"));
                row.connect_activated(clone!(
                    #[weak(rename_to = this)]
                    self,
                    #[weak]
                    dialog,
                    move |_| {
                        dialog.close();
                        let id = config.id.clone();
                        // Two quick clicks are one Backend.
                        if this.config(&id).is_none() {
                            this.shell.app.update_settings(|settings| settings.backends.push(config.clone()));
                            this.open(Some(&id));
                        }
                    }
                ));
                group.add(&row);
            }
            content.add(&group);
        }
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&content));
        dialog.set_child(Some(&view));
        dialog.present(Some(&self.shell.window));
    }

    /// Deletes a Backend, with its keys, once the user has agreed.
    pub fn remove(self: &Rc<Self>, config: BackendConfig) {
        let this = Rc::clone(self);
        spawn(async move {
            let heading = format!("Remove “{}”?", config.name);
            if !this.shell.confirm(&heading, "Its settings and any key saved for it will be deleted.", "_Remove").await {
                return;
            }
            this.cancel_sign_in(&config.id);
            if let Some(Download::Under(_, cancel)) = this.downloads.borrow().get(&config.id) {
                cancel.cancel();
            }
            this.open(None);
            this.shell.app.update_settings(|settings| settings.backends.retain(|b| b.id != config.id));
            this.statuses.borrow_mut().remove(&config.id);
            off_main(move || {
                secrets::delete(&config.key_account());
                secrets::delete(&config.openrouter_account());
            })
            .await;
        });
    }

    pub fn is_signing_in(&self, id: &str) -> bool {
        self.signing_in.borrow().as_ref().is_some_and(|(signing_in, _)| signing_in == id)
    }

    pub fn cancel_sign_in(&self, id: &str) {
        if let Some((_, cancel)) = self.signing_in.borrow().as_ref().filter(|(signing_in, _)| signing_in == id) {
            cancel.cancel();
        }
    }

    /// Signs in to ChatGPT or OpenRouter in the browser. `account` signs in to a saved ChatGPT one again.
    pub fn sign_in(self: &Rc<Self>, id: &str, account: Option<String>) {
        let Some(config) = self.config(id).filter(|_| self.signing_in.borrow().is_none()) else { return };
        let (this, id, cancel) = (Rc::clone(self), id.to_owned(), Cancel::default());
        *self.signing_in.borrow_mut() = Some((id.clone(), cancel.clone()));
        self.messages.borrow_mut().remove(&id);
        self.sync_page();
        spawn(async move {
            let (stop, asked) = (cancel.clone(), config.clone());
            let work = move |send: &mut dyn FnMut(String)| {
                // The browser is opened from the main thread.
                let send = RefCell::new(send);
                let open = |url: &str| (send.borrow_mut())(url.to_owned());
                match &asked.kind {
                    Kind::ChatGpt { .. } => chatgpt::sign_in(account.as_deref(), &stop, &open).map(Some),
                    _ => openrouter::sign_in(&asked, &stop, &open).map(|()| None),
                }
            };
            let result = app::run(work, |url: String| open_url(&url)).await;
            *this.signing_in.borrow_mut() = None;
            let message = match result {
                _ if cancel.is_cancelled() => "Sign-in cancelled.".to_owned(),
                Some(Ok(account)) => {
                    if this.config(&id).is_none() {
                        // Removed while the browser was open, so nothing would ever use or delete the key.
                        _ = off_main(move || openrouter::sign_out(&config)).await;
                    } else if let Some(account) = account {
                        this.signed_in_to_chatgpt(account);
                    }
                    String::new()
                }
                Some(Err(ai::Error::Cancelled)) => "Sign-in cancelled.".to_owned(),
                Some(Err(error)) => error.to_string(),
                None => "Signing in failed.".to_owned(),
            };
            this.messages.borrow_mut().insert(id.clone(), message);
            this.sync_page();
            this.reload_page(&id);
        });
    }

    fn signed_in_to_chatgpt(self: &Rc<Self>, account: Account) {
        let is_new = !self.accounts.borrow().iter().any(|saved| saved.id == account.id);
        self.load_accounts();
        self.choose_account(Some(account.id));
        if !is_new || self.shell.app.settings().default_backend == CHATGPT {
            return;
        }
        let this = Rc::clone(self);
        spawn(async move {
            let body = "Kandong’s requests to ChatGPT use your plan. You can see its usage, and take away Kandong’s access, in ChatGPT’s settings.\n\nAnother Backend, or none, answers Lookups until you choose ChatGPT.";
            let dialog = adw::AlertDialog::new(Some("You’re Using Your ChatGPT Plan"), Some(body));
            dialog.add_responses(&[("close", "_Not Now"), ("default", "_Use by Default")]);
            dialog.set_response_appearance("default", adw::ResponseAppearance::Suggested);
            dialog.set_close_response("close");
            if dialog.choose_future(Some(&this.shell.window)).await == "default" {
                this.shell.app.update_settings(|settings| settings.default_backend = CHATGPT.into());
            }
        });
    }

    /// Another account may not have the same models.
    pub fn choose_account(&self, account: Option<String>) {
        self.edit(CHATGPT, |config| {
            if config.kind != (Kind::ChatGpt { account: account.clone() }) {
                config.kind = Kind::ChatGpt { account };
                config.model.clear();
            }
        });
    }

    pub fn sign_out(self: &Rc<Self>, account: Account) {
        let this = Rc::clone(self);
        spawn(async move {
            let id = account.id.clone();
            let result = off_main(move || chatgpt::sign_out(&id)).await;
            let message = match result {
                Some(Ok(())) => String::new(),
                Some(Err(error)) => error.to_string(),
                None => "Signing out failed.".into(),
            };
            this.messages.borrow_mut().insert(CHATGPT.into(), message);
            this.load_accounts();
            if this.config(CHATGPT).is_some_and(|c| c.kind == Kind::ChatGpt { account: Some(account.id) }) {
                this.choose_account(None);
            }
            this.reload_page(CHATGPT);
        });
    }

    /// Does what a Backend's status suggests, other than typing a key.
    pub fn perform(self: &Rc<Self>, id: &str, fix: &Fix) {
        match fix {
            Fix::ConnectChatGpt => self.sign_in(id, self.account()),
            Fix::ConnectOpenRouter => self.sign_in(id, None),
            Fix::EnterKey => {}
            Fix::OpenUrl { url, .. } => open_url(url),
            Fix::CopyCommand { command, .. } => {
                self.shell.window.clipboard().set_text(command);
                self.shell.toast("Copied. Paste it in a terminal and press Enter.");
            }
        }
    }

    /// The ChatGPT account in use.
    pub fn account(&self) -> Option<String> {
        let chosen = self.config(CHATGPT).and_then(|c| if let Kind::ChatGpt { account } = c.kind { account } else { None });
        let accounts = self.accounts.borrow();
        let chosen = accounts.iter().find(|account| Some(&account.id) == chosen.as_ref());
        chosen.or(accounts.first()).map(|account| account.id.clone())
    }
}

pub fn fix_label(fix: &Fix) -> &str {
    match fix {
        Fix::ConnectChatGpt => "Continue with ChatGPT",
        Fix::ConnectOpenRouter => "Sign In with OpenRouter",
        Fix::EnterKey => "Enter a Key",
        Fix::OpenUrl { label, .. } | Fix::CopyCommand { label, .. } => label,
    }
}

pub fn message(status: Option<&Status>) -> &str {
    match status.map(Status::message) {
        None => "Checking…",
        Some("") => "Ready",
        Some(message) => message,
    }
}

/// The shape says it as well as the colour.
pub fn show_status(icon: &gtk::Image, status: Option<&Status>) {
    let (name, class) = match status {
        None => ("content-loading-symbolic", "dim-label"),
        Some(Status::Ready(_)) => ("object-select-symbolic", "success"),
        Some(Status::NeedsSetup(..)) => ("dialog-warning-symbolic", "warning"),
        Some(Status::Unavailable(_)) => ("dialog-error-symbolic", "error"),
    };
    icon.set_icon_name(Some(name));
    icon.set_css_classes(&[class]);
}

/// Where text looked up with it goes.
pub fn place(config: &BackendConfig) -> String {
    if config.is_on_device() {
        return "Text stays on this computer".into();
    }
    match &config.kind {
        Kind::ChatGpt { .. } => "Text is sent to OpenAI".into(),
        Kind::Acp { .. } => "Text goes to the agent, which may send it over the internet".into(),
        Kind::Google { .. } => "Text is sent to Google".into(),
        Kind::Offline => String::new(),
        Kind::Anthropic { url } | Kind::OpenAi { url, .. } => {
            let host = glib::Uri::parse(url, glib::UriFlags::NONE).ok().and_then(|uri| uri.host());
            format!("Text is sent to {}", host.as_deref().unwrap_or("its server"))
        }
    }
}
