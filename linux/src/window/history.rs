//! History: every Lookup, newest first.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::glib::BoxedAnyObject;
use gtk::glib::clone;
use gtk::{gio, glib};

use super::{Shell, is_delete, off_main, spawn, widgets};
use crate::app::Change;
use crate::store::{Entry, Source};
use crate::system;

/// More can be found by searching.
const LIMIT: usize = 500;

pub struct History {
    shell: Rc<Shell>,
    pub page: adw::NavigationPage,
    title: adw::WindowTitle,
    pub search: gtk::SearchEntry,
    list: gio::ListStore,
    view: gtk::ListView,
    stack: gtk::Stack,
    empty: adw::StatusPage,
    clear: gtk::Button,
    /// The latest search, so that a slower earlier one is dropped.
    turn: Cell<u64>,
}

impl History {
    pub fn new(shell: &Rc<Shell>) -> Rc<Self> {
        let search = gtk::SearchEntry::builder().placeholder_text("Search History").hexpand(true).build();
        let clear = widgets::icon_button("user-trash-symbolic", "Clear History…");
        let title = adw::WindowTitle::new("History", "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_end(&clear);
        let list = gio::ListStore::new::<BoxedAnyObject>();
        let app = Rc::clone(&shell.app);
        let (view, scroller) = widgets::list_view(&list, move |entry| row(entry, &app));
        let empty = adw::StatusPage::new();
        let stack = gtk::Stack::builder().vexpand(true).build();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&scroller, Some("list"));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&widgets::search_bar(&search));
        content.append(&stack);

        let page = widgets::page("History", &header, &content);
        let (shell, turn) = (Rc::clone(shell), Cell::default());
        let this = Rc::new(Self { shell, page, title, search, list, view, stack, empty, clear, turn });
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        self.search.connect_search_changed(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.refresh()
        ));
        self.clear.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| spawn(async move { this.clear().await })
        ));
        self.view.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, at| {
                if let Some(entry) = this.list.item(at).and_then(|object| widgets::item(&object)) {
                    this.shell.app.panel().reopen(&entry);
                }
            }
        ));
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, held| {
                let Some(row) = widgets::focused(&this.view) else { return glib::Propagation::Proceed };
                if is_delete(key, held) {
                    _ = row.activate_action(
                        "history.delete",
                        Some(&row.widget_name().parse::<i64>().unwrap_or_default().to_variant()),
                    );
                    return glib::Propagation::Stop;
                }
                widgets::open_menu(&row, key, held)
            }
        ));
        self.view.add_controller(keys);

        let actions = gio::SimpleActionGroup::new();
        let on = |name: &str, run: fn(&Rc<Self>, Entry)| {
            let this = Rc::downgrade(self);
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
            action.connect_activate(move |_, id| {
                let Some(this) = this.upgrade() else { return };
                if let Some(entry) = id.and_then(glib::Variant::get).and_then(|id| this.entry(id)) {
                    run(&this, entry);
                }
            });
            actions.add_action(&action);
        };
        on("open", |this, entry| this.shell.app.panel().reopen(&entry));
        on("copy", |this, entry| this.shell.copy(&entry.text));
        on("copy-translation", |this, entry| this.shell.copy(&entry.translation));
        on("delete", |this, entry| {
            let app = Rc::clone(&this.shell.app);
            let store = Arc::clone(&app.store);
            spawn(async move {
                off_main(move || store.delete(entry.id)).await;
                app.changed(Change::History);
            });
        });
        let again = gio::SimpleAction::new("again", Some(&<(i64, String)>::static_variant_type()));
        again.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, target| {
                let Some((id, backend)) = target.and_then(glib::Variant::get::<(i64, String)>) else { return };
                if let Some(entry) = this.entry(id) {
                    this.shell.app.panel().look_up_text(&entry.text, Source::History, Some(&backend));
                }
            }
        ));
        actions.add_action(&again);
        self.page.insert_action_group("history", Some(&actions));
    }

    fn entry(&self, id: i64) -> Option<Entry> {
        self.list.iter::<glib::Object>().filter_map(|object| widgets::item(&object.ok()?)).find(|entry: &Entry| entry.id == id)
    }

    pub fn refresh(self: &Rc<Self>) {
        self.turn.set(self.turn.get() + 1);
        let (this, turn, store) = (Rc::clone(self), self.turn.get(), Arc::clone(&self.shell.app.store));
        let search = self.search.text().trim().to_owned();
        spawn(async move {
            let wanted = search.clone();
            let entries = off_main(move || store.recent(LIMIT, &wanted)).await.unwrap_or_default();
            let shortcut = if entries.is_empty() { off_main(|| system::shortcuts().unwrap_or_default()).await } else { None };
            if this.turn.get() != turn {
                return;
            }
            this.title.set_subtitle(&if entries.len() == LIMIT { format!("The latest {LIMIT}") } else { String::new() });
            this.clear.set_sensitive(!entries.is_empty() || !search.is_empty());
            if entries.is_empty() && search.is_empty() {
                this.empty.set_icon_name(Some("document-open-recent-symbolic"));
                this.empty.set_title("No Lookups Yet");
                let keys = shortcut.unwrap_or_default().into_iter().find(|s| s.command == "selection").map(|s| s.accelerator);
                let keys = keys.and_then(gtk::accelerator_parse).filter(|(key, _)| *key != gtk::gdk::Key::VoidSymbol);
                this.empty.set_description(Some(&match keys {
                    Some((key, held)) => format!(
                        "Highlight Chinese in any app and press {}.",
                        glib::markup_escape_text(&gtk::accelerator_get_label(key, held))
                    ),
                    None => "Highlight Chinese in any app and look it up with a shortcut. Settings → Shortcuts has them.".into(),
                }));
            } else if entries.is_empty() {
                this.empty.set_icon_name(Some("edit-find-symbolic"));
                this.empty.set_title("No Results Found");
                this.empty.set_description(Some("Try another word, in Chinese or English."));
            }
            this.stack.set_visible_child_name(if entries.is_empty() { "empty" } else { "list" });
            widgets::update(&this.list, entries);
        });
    }

    async fn clear(&self) {
        let body = "Every Lookup and the AI’s answers about them will be deleted from this computer. Your Vocabulary is kept.";
        if self.shell.confirm("Clear All of History?", body, "Cl_ear History").await {
            let store = Arc::clone(&self.shell.app.store);
            off_main(move || store.clear()).await;
            self.search.set_text("");
            self.shell.app.changed(Change::History);
        }
    }
}

fn when(date: f64) -> String {
    let date = glib::DateTime::from_unix_local(date as i64).and_then(|date| date.format("%-d %b %Y, %H:%M"));
    date.map(Into::into).unwrap_or_default()
}

fn row(entry: &Entry, app: &Rc<crate::app::App>) -> gtk::Widget {
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
    words.append(&widgets::text(&entry.text, 2, &[]));
    if !entry.translation.is_empty() {
        words.append(&widgets::text(&entry.translation, 2, &["dim-label"]));
    }
    let about = [when(entry.date), entry.source.name().into(), entry.backend.clone()];
    let about: Vec<String> = about.into_iter().filter(|part| !part.is_empty()).collect();
    words.append(&widgets::text(&about.join(" · "), 1, &["caption", "dim-label"]));

    let more = widgets::row_menu_button();
    let (app, entry) = (Rc::clone(app), entry.clone());
    let (id, has_translation) = (entry.id, !entry.translation.is_empty());
    // Made when it is opened, as the Backends may have changed.
    more.set_create_popup_func(move |more| {
        let target = id.to_variant();
        let menu = gio::Menu::new();
        let add = |menu: &gio::Menu, label: &str, action: &str, target: &glib::Variant| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(target));
            menu.append_item(&item);
        };
        add(&menu, "_Open", "history.open", &target);
        let backends = gio::Menu::new();
        for backend in &app.settings().backends {
            // A lone _ marks a menu's letter.
            add(&backends, &backend.name.replace('_', "__"), "history.again", &(id, &backend.id).to_variant());
        }
        menu.append_submenu(Some("Look Up Again _With"), &backends);
        let rest = gio::Menu::new();
        add(&rest, "_Copy Text", "history.copy", &target);
        if has_translation {
            add(&rest, "Copy _Translation", "history.copy-translation", &target);
        }
        add(&rest, "_Delete", "history.delete", &target);
        menu.append_section(None, &rest);
        more.set_popover(Some(&gtk::PopoverMenu::from_model(Some(&menu))));
    });
    widgets::row_with_menu(&id.to_string(), &words, &more)
}
