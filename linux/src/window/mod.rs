//! The main window: History, Vocabulary, Terms, AI and Settings.

mod about;
mod ai;
mod backend_page;
mod history;
mod lmstudio;
mod offline;
mod settings;
mod shortcut;
mod terms;
mod vocabulary;
mod widgets;

use std::cell::Cell;
use std::future::Future;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::clone;
use gtk::{gdk, gio, glib};

use crate::app::{App, Change};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    History,
    Vocabulary,
    Terms,
    Ai,
    Settings,
}

impl Tab {
    const ALL: [Self; 5] = [Self::History, Self::Vocabulary, Self::Terms, Self::Ai, Self::Settings];

    fn title(self) -> &'static str {
        match self {
            Self::History => "History",
            Self::Vocabulary => "Vocabulary",
            Self::Terms => "Terms",
            Self::Ai => "AI",
            Self::Settings => "Settings",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::History => "document-open-recent-symbolic",
            Self::Vocabulary => "starred-symbolic",
            Self::Terms => "accessories-dictionary-symbolic",
            Self::Ai => "applications-science-symbolic",
            Self::Settings => "emblem-system-symbolic",
        }
    }
}

/// What every section needs of the window.
struct Shell {
    app: Rc<App>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
}

impl Shell {
    fn toast(&self, message: &str) {
        // Messages have names and errors in them, which aren't markup.
        self.toasts.add_toast(adw::Toast::builder().title(message).use_markup(false).build());
    }

    fn copy(&self, text: &str) {
        self.window.clipboard().set_text(text);
        self.toast("Copied");
    }

    /// Opens a file in its own app, or a folder in the file manager.
    fn launch(self: &Rc<Self>, path: &Path) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
        let (this, path) = (Rc::clone(self), path.to_owned());
        glib::spawn_future_local(async move {
            if let Err(error) = launcher.launch_future(Some(&this.window)).await
                && !error.matches(gtk::DialogError::Dismissed)
            {
                this.toast(&format!("{} didn't open: {}", path.display(), error.message()));
            }
        });
    }

    /// Opens the file manager with `path` selected.
    fn show_in_files(self: &Rc<Self>, path: &Path) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            if let Err(error) = launcher.open_containing_folder_future(Some(&this.window)).await {
                this.toast(&format!("The folder didn't open: {}", error.message()));
            }
        });
    }

    /// Asks before something that can't be undone. `yes` is its button.
    async fn confirm(&self, heading: &str, body: &str, yes: &str) -> bool {
        let dialog = adw::AlertDialog::new(Some(heading), Some(body));
        dialog.add_responses(&[("cancel", "_Cancel"), ("yes", yes)]);
        dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.choose_future(Some(&self.window)).await == "yes"
    }
}

/// Runs `work`, which blocks, on another thread. `None` if it panicked.
async fn off_main<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    gio::spawn_blocking(work).await.ok()
}

fn spawn(work: impl Future<Output = ()> + 'static) {
    glib::spawn_future_local(work);
}

type Run = Box<dyn Fn(&Rc<MainWindow>)>;

pub struct MainWindow {
    shell: Rc<Shell>,
    split: adw::NavigationSplitView,
    content: adw::NavigationPage,
    sections: gtk::Stack,
    sidebar: gtk::ListBox,
    tab: Cell<Tab>,
    history: Rc<history::History>,
    vocabulary: Rc<vocabulary::Vocabulary>,
    terms: Rc<terms::Terms>,
    ai: Rc<ai::Ai>,
    settings: Rc<settings::SettingsPage>,
}

impl MainWindow {
    pub fn new(app: &Rc<App>) -> Rc<Self> {
        let toasts = adw::ToastOverlay::new();
        let window = adw::ApplicationWindow::builder()
            .application(&app.gtk)
            .title("Kandong")
            .default_width(1000)
            .default_height(680)
            .width_request(360)
            .height_request(320)
            .hide_on_close(true)
            .content(&toasts)
            .build();
        let shell = Rc::new(Shell { app: Rc::clone(app), window, toasts });

        let sidebar =
            gtk::ListBox::builder().css_classes(["navigation-sidebar"]).selection_mode(gtk::SelectionMode::Single).build();
        for tab in Tab::ALL {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.append(&gtk::Image::from_icon_name(tab.icon()));
            row.append(&gtk::Label::builder().label(tab.title()).xalign(0.0).build());
            let row = gtk::ListBoxRow::builder().child(&row).build();
            row.update_property(&[gtk::accessible::Property::Label(tab.title())]);
            sidebar.append(&row);
        }
        let menu = gio::Menu::new();
        menu.append(Some("Send _Feedback…"), Some("win.feedback"));
        menu.append(Some("_About Kandong"), Some("win.about"));
        let header = adw::HeaderBar::new();
        header.pack_end(&widgets::menu_button("open-menu-symbolic", "Main menu", &menu));
        let side = widgets::page("Kandong", &header, &gtk::ScrolledWindow::builder().child(&sidebar).build());
        let split = adw::NavigationSplitView::builder().sidebar(&side).min_sidebar_width(180.0).max_sidebar_width(220.0).build();
        // One page for all the sections: a split view with room for only one of its two doesn't take
        // another page in place of the one on show.
        let sections = gtk::Stack::new();
        let content = adw::NavigationPage::new(&sections, "History");
        split.set_content(Some(&content));
        shell.toasts.set_child(Some(&split));

        let this = Rc::new(Self {
            history: history::History::new(&shell),
            vocabulary: vocabulary::Vocabulary::new(&shell),
            terms: terms::Terms::new(&shell),
            ai: ai::Ai::new(&shell),
            settings: settings::SettingsPage::new(&shell),
            shell,
            split,
            content,
            sections,
            sidebar,
            tab: Cell::default(),
        });
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        for tab in Tab::ALL {
            self.sections.add_child(&self.section(tab));
        }
        let window = &self.shell.window;
        // Only one applies at a time: the last whose condition holds.
        for (condition, narrow) in [("max-width: 900sp", false), ("max-width: 640sp", true)] {
            let condition = adw::BreakpointCondition::parse(condition).expect("a condition that parses");
            let breakpoint = adw::Breakpoint::new(condition);
            if narrow {
                breakpoint.add_setter(&self.split, "collapsed", Some(&true.to_value()));
            }
            self.vocabulary.hide_columns(&breakpoint, narrow);
            window.add_breakpoint(breakpoint);
        }
        self.sidebar.connect_row_activated(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, row| this.open(Tab::ALL[row.index().max(0) as usize])
        ));
        // Arrow keys in the sidebar move through the sections, as a click does; when there is room for
        // only one of the two, they don't leave the list.
        self.sidebar.connect_row_selected(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, row| {
                let Some(row) = row else { return };
                let tab = Tab::ALL[row.index().max(0) as usize];
                if tab != this.tab.get() {
                    this.select(tab);
                }
            }
        ));
        self.shell.app.connect_changed(clone!(
            #[weak(rename_to = this)]
            self,
            move |change| this.changed(change)
        ));
        let action = |name: &str, run: fn(&Rc<Shell>)| {
            let action = gio::SimpleAction::new(name, None);
            let shell = Rc::downgrade(&self.shell);
            action.connect_activate(move |_, _| _ = shell.upgrade().map(|shell| run(&shell)));
            window.add_action(&action);
        };
        action("feedback", |_| about::send_feedback());
        action("about", about::show);
        action("close", |shell| shell.window.close());

        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        let on = |trigger: &str, run: Run| {
            let this = Rc::downgrade(self);
            let run = gtk::CallbackAction::new(move |_, _| {
                _ = this.upgrade().map(|this| run(&this));
                glib::Propagation::Stop
            });
            keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(trigger), Some(run)));
        };
        on("<Control>w", Box::new(|this| this.shell.window.close()));
        on("<Control>f", Box::new(|this| this.search()));
        on("<Control>comma", Box::new(|this| this.open(Tab::Settings)));
        for (at, tab) in Tab::ALL.into_iter().enumerate() {
            on(&format!("<Alt>{}", at + 1), Box::new(move |this| this.open(tab)));
        }
        window.add_controller(keys);
        // A removal that can still be undone is done for good when the window goes.
        window.connect_visible_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |window| {
                if !window.is_visible() {
                    this.vocabulary.removals.finish();
                    this.terms.removals.finish();
                }
            }
        ));
        // What a Backend needed may have been done in the browser or a terminal.
        window.connect_is_active_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |window| {
                if window.is_active() && this.tab.get() == Tab::Ai {
                    this.ai.check_unready();
                }
            }
        ));
    }

    /// Opens the window, or brings it to the front, at a tab. `backend` opens that Backend's page in AI.
    pub fn show(self: &Rc<Self>, tab: Tab, backend: Option<&str>) {
        let opening = !self.shell.window.is_visible();
        if opening || tab != self.tab.get() {
            // A section gives the keyboard back to what last had it, and a text field then selects its
            // text, over what the user has selected in another app.
            gtk::prelude::GtkWindowExt::set_focus(&self.shell.window, gtk::Widget::NONE);
        }
        self.open(tab);
        if tab == Tab::Ai {
            self.ai.open(backend);
        }
        if opening {
            _ = self.sidebar.selected_row().is_some_and(|row| row.grab_focus());
        }
        self.shell.window.present();
    }

    fn open(self: &Rc<Self>, tab: Tab) {
        self.select(tab);
        self.split.set_show_content(true);
    }

    fn select(self: &Rc<Self>, tab: Tab) {
        self.tab.set(tab);
        self.sidebar.select_row(self.sidebar.row_at_index(Tab::ALL.iter().position(|t| *t == tab).unwrap_or(0) as i32).as_ref());
        self.sections.set_visible_child(&self.section(tab));
        self.content.set_title(tab.title());
        self.shell.window.set_title(Some(&format!("{} – Kandong", tab.title())));
        self.refresh(tab);
    }

    fn section(&self, tab: Tab) -> gtk::Widget {
        match tab {
            Tab::History => self.history.page.clone().upcast(),
            Tab::Vocabulary => self.vocabulary.page.clone().upcast(),
            Tab::Terms => self.terms.page.clone().upcast(),
            Tab::Ai => self.ai.nav.clone().upcast(),
            Tab::Settings => self.settings.page.clone().upcast(),
        }
    }

    fn refresh(&self, tab: Tab) {
        match tab {
            Tab::History => self.history.refresh(),
            Tab::Vocabulary => self.vocabulary.refresh(),
            Tab::Terms => self.terms.refresh(),
            Tab::Ai => self.ai.refresh(),
            Tab::Settings => self.settings.refresh(),
        }
    }

    /// Draws the section on show again if the change is in it; the others are drawn when opened.
    fn changed(&self, change: Change) {
        if !self.shell.window.is_visible() {
            return;
        }
        match (change, self.tab.get()) {
            (Change::History, Tab::History | Tab::Vocabulary)
            | (Change::Workspace, Tab::Vocabulary | Tab::Terms | Tab::Settings)
            | (Change::Settings, Tab::History) => self.refresh(self.tab.get()),
            (Change::Settings, Tab::Ai) => self.ai.settings_changed(),
            (Change::Settings, Tab::Settings) => self.settings.sync(),
            _ => {}
        }
    }

    fn search(&self) {
        match self.tab.get() {
            Tab::History => _ = self.history.search.grab_focus(),
            Tab::Vocabulary => _ = self.vocabulary.search.grab_focus(),
            _ => {}
        }
    }
}

/// Whether a key, pressed with nothing held, is the one that deletes.
fn is_delete(key: gdk::Key, held: gdk::ModifierType) -> bool {
    matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete) && (held & gtk::accelerator_get_default_mod_mask()).is_empty()
}
