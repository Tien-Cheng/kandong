//! Terms: the user's fixed translations.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::BoxedAnyObject;
use gtk::glib::clone;
use gtk::{gio, glib};

use super::widgets::Removals;
use super::{Shell, is_delete, off_main, spawn, widgets};
use crate::app::Change;
use crate::workspace::Term;

pub struct Terms {
    shell: Rc<Shell>,
    pub page: adw::ToolbarView,
    add: gtk::Button,
    list: gio::ListStore,
    view: gtk::ListView,
    stack: gtk::Stack,
    empty: adw::StatusPage,
    terms: RefCell<Vec<Term>>,
    pub removals: Rc<Removals>,
    turn: Cell<u64>,
}

impl Terms {
    pub fn new(shell: &Rc<Shell>) -> Rc<Self> {
        let header = adw::HeaderBar::new();
        let add = widgets::icon_button("list-add-symbolic", "Add a Term…");
        add.set_action_name(Some("terms.add"));
        header.pack_start(&add);
        let menu = gio::Menu::new();
        menu.append(Some("Open _terms.csv"), Some("terms.file"));
        menu.append(Some("Open _context.md"), Some("terms.context"));
        menu.append(Some("Show in _Files"), Some("terms.folder"));
        header.pack_end(&widgets::menu_button("view-more-symbolic", "Open the files", &menu));

        let list = gio::ListStore::new::<BoxedAnyObject>();
        let (view, scroller) = widgets::list_view(&list, |term: &Term| &term.chinese, row);
        let about = gtk::Label::builder()
            .label("How names, slang and set phrases are to be translated. They are sent to a Backend when they are in the text, along with context.md, which says who you are and what you read.")
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();
        about.set_margin_start(12);
        about.set_margin_end(12);
        about.set_margin_top(6);
        about.set_margin_bottom(12);
        let filled = gtk::Box::new(gtk::Orientation::Vertical, 0);
        filled.append(&about);
        filled.append(&scroller);

        let empty = adw::StatusPage::new();
        let first = gtk::Button::builder().label("Add a Term…").halign(gtk::Align::Center).action_name("terms.add").build();
        first.set_css_classes(&["pill", "suggested-action"]);
        empty.set_child(Some(&first));
        let stack = gtk::Stack::new();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&filled, Some("list"));
        let this = Rc::new(Self {
            shell: Rc::clone(shell),
            page: widgets::section(&header, &stack),
            add,
            list,
            view,
            stack,
            empty,
            terms: RefCell::default(),
            removals: Rc::default(),
            turn: Cell::default(),
        });
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        self.view.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, at| this.edit(this.list.item(at).and_then(|object| widgets::item(&object)))
        ));
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, held| {
                let Some(row) = widgets::focused(&this.view).filter(|_| is_delete(key, held)) else {
                    return glib::Propagation::Proceed;
                };
                this.remove(row.widget_name().into());
                glib::Propagation::Stop
            }
        ));
        self.view.add_controller(keys);

        let actions = gio::SimpleActionGroup::new();
        let on = |name: &str, run: fn(&Rc<Self>)| {
            let this = Rc::downgrade(self);
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| _ = this.upgrade().map(|this| run(&this)));
            actions.add_action(&action);
        };
        on("add", |this| this.edit(None));
        on("file", |this| this.shell.launch(&this.shell.app.workspace().folder().join("terms.csv")));
        on("context", |this| this.shell.launch(&this.shell.app.workspace().folder().join("context.md")));
        on("folder", |this| this.shell.show_in_files(&this.shell.app.workspace().folder().join("terms.csv")));
        let remove = gio::SimpleAction::new("remove", Some(glib::VariantTy::STRING));
        remove.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, chinese| _ = chinese.and_then(glib::Variant::get).map(|chinese| this.remove(chinese))
        ));
        actions.add_action(&remove);
        self.page.insert_action_group("terms", Some(&actions));

        self.removals.connect_remove(clone!(
            #[weak(rename_to = this)]
            self,
            move |terms| {
                let workspace = this.shell.app.workspace();
                spawn(async move {
                    let gone = terms.clone();
                    let failed = off_main(move || workspace.remove_terms(&gone).map_err(|e| e.to_string())).await;
                    match failed {
                        Some(Err(error)) => this.shell.toast(&format!("terms.csv wasn’t changed: {error}")),
                        // Or they would seem to be back until the file has been read again.
                        _ => this.terms.borrow_mut().retain(|term| !terms.contains(&term.chinese)),
                    }
                    this.removals.done(&terms);
                    this.shell.app.changed(Change::Workspace);
                });
            }
        ));
    }

    fn remove(self: &Rc<Self>, chinese: String) {
        let title = format!("Deleted {chinese}");
        let this = Rc::downgrade(self);
        self.removals.add(&self.shell, vec![chinese], &title, move || _ = this.upgrade().map(|this| this.show()));
    }

    pub fn refresh(self: &Rc<Self>) {
        self.turn.set(self.turn.get() + 1);
        let (this, turn, workspace) = (Rc::clone(self), self.turn.get(), self.shell.app.workspace());
        spawn(async move {
            let terms = off_main(move || workspace.terms().map_err(|e| e.to_string())).await;
            if this.turn.get() != turn {
                return;
            }
            match terms.unwrap_or_else(|| Err("Something went wrong while reading it.".into())) {
                Ok(terms) => {
                    this.removals.keep_only(terms.iter().map(|term| term.chinese.as_str()));
                    *this.terms.borrow_mut() = terms;
                    this.show();
                }
                Err(error) => this.fail(&error),
            }
        });
    }

    fn show(&self) {
        let hidden = self.removals.hidden.borrow();
        let terms: Vec<Term> = self.terms.borrow().iter().filter(|term| !hidden.contains(&term.chinese)).cloned().collect();
        self.add.set_sensitive(true);
        if terms.is_empty() {
            self.empty.set_icon_name(Some("accessories-dictionary-symbolic"));
            self.empty.set_title("No Terms Yet");
            self.empty.set_description(Some("A Term fixes how a name, slang or a set phrase is translated."));
            _ = self.empty.child().inspect(|add| add.set_visible(true));
        }
        self.stack.set_visible_child_name(if terms.is_empty() { "empty" } else { "list" });
        widgets::update(&self.list, terms);
    }

    fn fail(&self, error: &str) {
        self.terms.borrow_mut().clear();
        self.list.remove_all();
        self.add.set_sensitive(false);
        self.empty.set_icon_name(Some("dialog-warning-symbolic"));
        self.empty.set_title("terms.csv Can’t Be Read");
        let error = glib::markup_escape_text(error);
        self.empty.set_description(Some(&format!(
            "{error}\nOpen it from the menu above to put it right. Nothing in it has been changed."
        )));
        _ = self.empty.child().inspect(|add| add.set_visible(false));
        self.stack.set_visible_child_name("empty");
    }

    /// Asks for a new Term, or for changes to `old`.
    fn edit(self: &Rc<Self>, old: Option<Term>) {
        let now = old.clone().unwrap_or_default();
        let field = |title: &str, text: &str| adw::EntryRow::builder().title(title).text(text).activates_default(true).build();
        let fields = [field("Chinese", &now.chinese), field("English", &now.english), field("Note (optional)", &now.note)];
        let group = adw::PreferencesGroup::builder().margin_start(12).margin_end(12).margin_top(6).margin_bottom(18).build();
        fields.iter().for_each(|field| group.add(field));
        let problem = gtk::Label::builder().wrap(true).xalign(0.0).margin_top(12).visible(false).css_classes(["error"]).build();
        group.add(&problem);

        let save = gtk::Button::builder().label(if old.is_some() { "_Save" } else { "_Add" }).use_underline(true).build();
        save.add_css_class("suggested-action");
        let cancel = gtk::Button::builder().label("_Cancel").use_underline(true).build();
        let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).build();
        header.pack_start(&cancel);
        header.pack_end(&save);
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        view.append(&header);
        view.append(&group);
        let title = if old.is_some() { "Edit Term" } else { "Add a Term" };
        let dialog = adw::Dialog::builder().title(title).content_width(420).child(&view).default_widget(&save).build();
        dialog.set_focus(Some(&fields[0]));
        cancel.connect_clicked(clone!(
            #[weak]
            dialog,
            move |_| _ = dialog.close()
        ));

        let old = old.map(|term| term.chinese);
        let term = {
            let fields = fields.clone();
            move || {
                let [chinese, english, note] = fields.each_ref().map(|field| field.text().trim().to_owned());
                Term { chinese, english, note }
            }
        };
        let check = clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            save,
            #[weak]
            problem,
            #[strong]
            term,
            #[strong]
            old,
            move || {
                let term = term();
                // Saving would replace the other one. One just deleted isn't there, though it can be undone.
                let is_taken = old.as_ref() != Some(&term.chinese)
                    && !this.removals.hidden.borrow().contains(&term.chinese)
                    && this.terms.borrow().iter().any(|other| other.chinese == term.chinese);
                problem.set_label(&format!("There is already a Term for {}.", term.chinese));
                problem.set_visible(is_taken);
                save.set_sensitive(!is_taken && !term.chinese.is_empty() && !term.english.is_empty());
            }
        );
        check();
        for field in &fields {
            let check = check.clone();
            field.connect_changed(move |_| check());
        }
        save.connect_clicked(clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            dialog,
            move |save| {
                let (workspace, term, old) = (this.shell.app.workspace(), term(), old.clone());
                save.set_sensitive(false);
                // Any deleted a moment ago go first, as it may be one of them that is wanted again.
                let gone = this.removals.take();
                let (save, problem) = (save.clone(), problem.clone());
                spawn(async move {
                    let saved = off_main(move || {
                        if !gone.is_empty() {
                            workspace.remove_terms(&gone).map_err(|e| e.to_string())?;
                        }
                        workspace.save_term(old.as_deref(), &term).map_err(|e| e.to_string())
                    });
                    let saved = saved.await;
                    match saved.unwrap_or_else(|| Err("something went wrong.".into())) {
                        Ok(()) => {
                            dialog.close();
                            this.shell.app.changed(Change::Workspace);
                        }
                        // Left open, so what was typed isn't lost.
                        Err(error) => {
                            problem.set_label(&format!("It wasn’t saved: {error}"));
                            problem.set_visible(true);
                            save.set_sensitive(true);
                        }
                    }
                });
            }
        ));
        dialog.present(Some(&self.shell.window));
    }
}

fn row(term: &Term) -> gtk::Widget {
    let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
    words.append(&widgets::text(&term.chinese, 2, &["heading"]));
    words.append(&widgets::text(&term.english, 2, &[]));
    if !term.note.is_empty() {
        words.append(&widgets::text(&term.note, 2, &["caption", "dim-label"]));
    }
    let delete = widgets::icon_button("user-trash-symbolic", &format!("Delete {}", term.chinese));
    delete.set_action_name(Some("terms.remove"));
    delete.set_action_target_value(Some(&term.chinese.to_variant()));
    let row = gtk::Box::builder().spacing(6).name(&term.chinese).build();
    row.append(&words);
    row.append(&delete);
    row.upcast()
}
