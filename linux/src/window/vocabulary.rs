//! Vocabulary: the words being learnt, as a table.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::glib::BoxedAnyObject;
use gtk::glib::clone;
use gtk::{gio, glib};
use kandong_core::pinyin::{Syllable, folded};

use super::widgets::Removals;
use super::{Shell, is_delete, off_main, spawn, widgets};
use crate::app::Change;
use crate::reading::Palette;
use crate::store::Source;
use crate::system;
use crate::workspace::Word;

#[derive(Clone, Debug, PartialEq)]
struct Row {
    word: Word,
    /// Its place in the file: words added on the same day are in that order.
    at: usize,
    /// Encounters.
    seen: u32,
    level: Option<u8>,
}

pub struct Vocabulary {
    shell: Rc<Shell>,
    pub page: adw::ToolbarView,
    title: adw::WindowTitle,
    pub search: gtk::SearchEntry,
    list: gio::ListStore,
    selection: gtk::MultiSelection,
    view: gtk::ColumnView,
    /// HSK, Seen, Found in and Added, which a narrow window has no room for.
    extra: [gtk::ColumnViewColumn; 4],
    stack: gtk::Stack,
    empty: adw::StatusPage,
    rows: RefCell<Vec<Row>>,
    levels: RefCell<HashMap<String, Option<u8>>>,
    pub removals: Rc<Removals>,
    turn: Cell<u64>,
}

impl Vocabulary {
    pub fn new(shell: &Rc<Shell>) -> Rc<Self> {
        let search = gtk::SearchEntry::builder().placeholder_text("Search words, pinyin or meaning").hexpand(true).build();
        let list = gio::ListStore::new::<BoxedAnyObject>();
        let view = gtk::ColumnView::builder().show_row_separators(true).css_classes(["rich-list"]).build();
        let selection = gtk::MultiSelection::new(Some(gtk::SortListModel::new(Some(list.clone()), view.sorter())));
        view.set_model(Some(&selection));
        let names = gtk::SignalListItemFactory::new();
        names.connect_bind(|_, object| {
            let Some(row) = object.downcast_ref::<gtk::ColumnViewRow>() else { return };
            if let Some(item) = row.item().and_then(|object| widgets::item::<Row>(&object)) {
                row.set_accessible_label(&item.word.simplified);
            }
        });
        view.set_row_factory(Some(&names));

        let word = column(&view, "Word", word_cell, |a, b| a.word.simplified.cmp(&b.word.simplified));
        let pinyin = column(&view, "Pinyin", pinyin_cell, |a, b| folded(&a.word.pinyin).cmp(&folded(&b.word.pinyin)));
        let meaning = |row: &Row| tipped(&row.word.gloss, 2, &[]);
        let meaning = column(&view, "Meaning", meaning, |a, b| a.word.gloss.to_lowercase().cmp(&b.word.gloss.to_lowercase()));
        meaning.set_expand(true);
        let level = |row: &Row| widgets::text(&row.level.map(level_name).unwrap_or_default(), 1, &["dim-label"]).upcast();
        // Words in no list come after those in the last one.
        let level = column(&view, "HSK", level, |a, b| a.level.unwrap_or(u8::MAX).cmp(&b.level.unwrap_or(u8::MAX)));
        let seen = |row: &Row| widgets::text(&format!("{}×", row.seen), 1, &["dim-label", "numeric"]).upcast();
        let seen = column(&view, "Seen", seen, |a, b| a.seen.cmp(&b.seen));
        let found =
            column(&view, "Found in", |row| tipped(&row.word.sentence, 2, &[]), |a, b| a.word.sentence.cmp(&b.word.sentence));
        found.set_expand(true);
        let added = |row: &Row| widgets::text(&row.word.added, 1, &["dim-label", "numeric"]).upcast();
        let added = column(&view, "Added", added, |a, b| (&a.word.added, a.at).cmp(&(&b.word.added, b.at)));
        view.append_column(&gtk::ColumnViewColumn::new(None, Some(widgets::factory(menu_cell))));
        view.sort_by_column(Some(&added), gtk::SortType::Descending);

        // The headers sort by click alone, and not all of them show in a narrow window.
        let sort = gio::Menu::new();
        let columns = [&word, &pinyin, &meaning, &level, &seen, &found, &added].map(Clone::clone);
        for (at, column) in columns.iter().enumerate() {
            let name = column.title().unwrap_or_default();
            sort.append(Some(&name), Some(&format!("vocabulary.sort({at})")));
        }
        let files = gio::Menu::new();
        files.append(Some("Open _vocabulary.csv"), Some("vocabulary.file"));
        files.append(Some("Show in _Files"), Some("vocabulary.folder"));
        let menu = gio::Menu::new();
        menu.append_submenu(Some("_Sort By"), &sort);
        menu.append_section(None, &files);
        let title = adw::WindowTitle::new("Vocabulary", "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_end(&widgets::menu_button("view-more-symbolic", "Sort and open the file", &menu));

        let empty = adw::StatusPage::new();
        let stack = gtk::Stack::builder().vexpand(true).build();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&gtk::ScrolledWindow::builder().child(&view).build(), Some("list"));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&widgets::search_bar(&search));
        content.append(&stack);
        let this = Rc::new(Self {
            shell: Rc::clone(shell),
            page: widgets::section(&header, &content),
            title,
            search,
            list,
            selection,
            view,
            extra: [level, seen, found, added],
            stack,
            empty,
            rows: RefCell::default(),
            levels: RefCell::default(),
            removals: Rc::default(),
            turn: Cell::default(),
        });
        this.connect(columns.into());
        this
    }

    fn connect(self: &Rc<Self>, columns: Vec<gtk::ColumnViewColumn>) {
        self.search.connect_search_changed(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.show()
        ));
        self.view.connect_activate(clone!(
            #[weak(rename_to = this)]
            self,
            move |_, at| {
                if let Some(row) = this.selection.item(at).and_then(|object| widgets::item::<Row>(&object)) {
                    this.look_up(&row.word);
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
                if !is_delete(key, held) {
                    let row = gtk::prelude::GtkWindowExt::focus(&this.shell.window);
                    return row.map_or(glib::Propagation::Proceed, |row| widgets::open_menu(&row, key, held));
                }
                let chosen = this.selection.selection();
                let chosen = (0..chosen.size() as u32).filter_map(|at| this.selection.item(chosen.nth(at)));
                this.remove(chosen.filter_map(|object| Some(widgets::item::<Row>(&object)?.word.simplified)).collect());
                glib::Propagation::Stop
            }
        ));
        self.view.add_controller(keys);

        let actions = gio::SimpleActionGroup::new();
        let on = |name: &str, run: fn(&Rc<Self>, &Word)| {
            let this = Rc::downgrade(self);
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            action.connect_activate(move |_, word| {
                let Some((this, word)) = this.upgrade().zip(word.and_then(glib::Variant::get::<String>)) else { return };
                let found = this.rows.borrow().iter().find(|row| row.word.simplified == word).map(|row| row.word.clone());
                if let Some(word) = found {
                    run(&this, &word);
                }
            });
            actions.add_action(&action);
        };
        on("say", |this, word| {
            let (shell, word) = (Rc::clone(&this.shell), word.simplified.clone());
            spawn(async move {
                if let Some(Err(error)) = off_main(move || system::say(&word)).await {
                    shell.toast(&error);
                }
            });
        });
        on("look-up", |this, word| this.look_up(word));
        on("copy", |this, word| this.shell.copy(&word.simplified));
        on("remove", |this, word| this.remove(vec![word.simplified.clone()]));
        let on = |name: &str, run: fn(&Rc<Shell>, &std::path::Path)| {
            let shell = Rc::downgrade(&self.shell);
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| {
                if let Some(shell) = shell.upgrade() {
                    run(&shell, &shell.app.workspace().folder().join("vocabulary.csv"));
                }
            });
            actions.add_action(&action);
        };
        on("file", Shell::launch);
        on("folder", Shell::show_in_files);
        let sort = gio::SimpleAction::new("sort", Some(glib::VariantTy::INT32));
        let view = self.view.downgrade();
        sort.connect_activate(move |_, at| {
            let Some((view, at)) = view.upgrade().zip(at.and_then(glib::Variant::get::<i32>)) else { return };
            let Some(column) = columns.get(at as usize) else { return };
            // Again turns it round, as a click on the header does; dates and counts start with the most.
            let sorter = view.sorter().and_downcast::<gtk::ColumnViewSorter>();
            let now = sorter.and_then(|s| Some((s.primary_sort_column()? == *column).then(|| s.primary_sort_order()))).flatten();
            let first = if [4, 6].contains(&at) { gtk::SortType::Descending } else { gtk::SortType::Ascending };
            view.sort_by_column(
                Some(column),
                match now {
                    Some(gtk::SortType::Ascending) => gtk::SortType::Descending,
                    Some(_) => gtk::SortType::Ascending,
                    None => first,
                },
            );
        });
        actions.add_action(&sort);
        self.page.insert_action_group("vocabulary", Some(&actions));

        self.removals.connect_remove(clone!(
            #[weak(rename_to = this)]
            self,
            move |words| {
                let workspace = this.shell.app.workspace();
                spawn(async move {
                    let gone = words.clone();
                    let failed = off_main(move || workspace.remove_words(&gone).map_err(|e| e.to_string())).await;
                    match failed {
                        Some(Err(error)) => this.shell.toast(&format!("vocabulary.csv wasn’t changed: {error}")),
                        // Or they would seem to be back until the file has been read again.
                        _ => this.rows.borrow_mut().retain(|row| !words.contains(&row.word.simplified)),
                    }
                    this.removals.done(&words);
                    this.shell.app.changed(Change::Workspace);
                });
            }
        ));
        adw::StyleManager::default().connect_dark_notify(clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                // The tones' colours are in the cells.
                this.list.remove_all();
                this.show();
            }
        ));
    }

    pub fn hide_columns(&self, breakpoint: &adw::Breakpoint, narrow: bool) {
        let found = self.extra.iter().enumerate().filter(|(at, _)| narrow || *at == 2);
        found.for_each(|(_, column)| breakpoint.add_setter(column, "visible", Some(&false.to_value())));
    }

    fn look_up(&self, word: &Word) {
        let text = if word.sentence.trim().is_empty() { &word.simplified } else { &word.sentence };
        self.shell.app.panel().look_up_text(text, Source::Vocabulary, None);
    }

    fn remove(self: &Rc<Self>, words: Vec<String>) {
        let title = match words.as_slice() {
            [] => return,
            [word] => format!("Removed {word}"),
            words => format!("Removed {} words", words.len()),
        };
        let this = Rc::downgrade(self);
        self.removals.add(&self.shell, words, &title, move || _ = this.upgrade().map(|this| this.show()));
    }

    pub fn refresh(self: &Rc<Self>) {
        self.turn.set(self.turn.get() + 1);
        let (this, turn) = (Rc::clone(self), self.turn.get());
        spawn(async move {
            let (workspace, store) = (this.shell.app.workspace(), Arc::clone(&this.shell.app.store));
            let read = off_main(move || (workspace.vocabulary().map_err(|e| e.to_string()), store.encounters())).await;
            if this.turn.get() != turn {
                return;
            }
            let (words, seen) = match read {
                Some((Ok(words), seen)) => (words, seen),
                Some((Err(error), _)) => return this.fail(&error),
                None => return this.fail("Something went wrong while reading it."),
            };
            this.removals.keep_only(words.iter().map(|word| word.simplified.as_str()));
            let rows = words.into_iter().enumerate().map(|(at, word)| {
                let level = this.levels.borrow().get(&word.simplified).copied().flatten();
                Row { at, seen: seen.get(&word.simplified).copied().unwrap_or(0), level, word }
            });
            let rows = rows.collect();
            *this.rows.borrow_mut() = rows;
            this.show();
            this.find_levels(turn).await;
        });
    }

    /// The HSK levels, which come later: the dictionary takes a moment to load the first time.
    async fn find_levels(self: &Rc<Self>, turn: u64) {
        let unknown: Vec<String> = {
            let (rows, levels) = (self.rows.borrow(), self.levels.borrow());
            let words = rows.iter().map(|row| &row.word.simplified);
            words.filter(|word| !levels.contains_key(*word)).cloned().collect()
        };
        if unknown.is_empty() {
            return;
        }
        let Ok(engine) = self.shell.app.engine().await else { return };
        let found = off_main(move || {
            let level = |word: &str| match engine.analyzer.analyze(word).segments.as_slice() {
                [only] => only.hsk_level,
                // Read as several words, so it isn't in the list as one.
                _ => None,
            };
            unknown
                .into_iter()
                .map(|word| {
                    let level = level(&word);
                    (word, level)
                })
                .collect::<Vec<_>>()
        });
        let found = found.await.unwrap_or_default();
        self.levels.borrow_mut().extend(found);
        if self.turn.get() == turn {
            for row in self.rows.borrow_mut().iter_mut() {
                row.level = self.levels.borrow().get(&row.word.simplified).copied().flatten();
            }
            self.show();
        }
    }

    fn show(&self) {
        let search = self.search.text();
        let hidden = self.removals.hidden.borrow();
        let kept = self.rows.borrow().iter().filter(|row| !hidden.contains(&row.word.simplified)).cloned().collect::<Vec<_>>();
        let count = kept.len();
        let found: Vec<Row> = kept.into_iter().filter(|row| matches(&row.word, search.trim())).collect();
        self.title.set_subtitle(&match count {
            0 => String::new(),
            1 => "1 word".into(),
            _ => format!("{count} words"),
        });
        if count == 0 {
            self.empty.set_icon_name(Some("starred-symbolic"));
            self.empty.set_title("No Words Yet");
            self.empty.set_description(Some("Look something up, pick a word in it and press S to save it here."));
        } else if found.is_empty() {
            self.empty.set_icon_name(Some("edit-find-symbolic"));
            self.empty.set_title("No Results Found");
            self.empty.set_description(Some("Search by the word, its pinyin (without tones) or its meaning."));
        }
        self.stack.set_visible_child_name(if found.is_empty() { "empty" } else { "list" });
        widgets::update(&self.list, found);
    }

    fn fail(&self, error: &str) {
        self.rows.borrow_mut().clear();
        self.list.remove_all();
        self.title.set_subtitle("");
        self.empty.set_icon_name(Some("dialog-warning-symbolic"));
        self.empty.set_title("vocabulary.csv Can’t Be Read");
        let error = glib::markup_escape_text(error);
        self.empty.set_description(Some(&format!(
            "{error}\nOpen it from the menu above to put it right. Nothing in it has been changed."
        )));
        self.stack.set_visible_child_name("empty");
    }
}

/// Without regard to tones or case, so "hao" finds hǎo, and "ni hao" or "nihao" finds nǐ hǎo.
fn matches(word: &Word, search: &str) -> bool {
    let (plain, letters) = (search.to_lowercase(), folded(search));
    [&word.simplified, &word.traditional, &word.pinyin, &word.gloss]
        .into_iter()
        .any(|field| field.to_lowercase().contains(&plain) || !letters.is_empty() && folded(field).contains(&letters))
}

pub fn level_name(level: u8) -> String {
    if level >= 7 { "7–9".into() } else { level.to_string() }
}

fn column(
    view: &gtk::ColumnView,
    title: &str,
    cell: impl Fn(&Row) -> gtk::Widget + 'static,
    order: impl Fn(&Row, &Row) -> Ordering + 'static,
) -> gtk::ColumnViewColumn {
    let column = gtk::ColumnViewColumn::new(Some(title), Some(widgets::factory(cell)));
    column.set_resizable(true);
    let row = |object: &glib::Object| object.downcast_ref::<BoxedAnyObject>().cloned();
    column.set_sorter(Some(&gtk::CustomSorter::new(move |a, b| match (row(a), row(b)) {
        (Some(a), Some(b)) => order(&a.borrow(), &b.borrow()).into(),
        _ => gtk::Ordering::Equal,
    })));
    view.append_column(&column);
    column
}

/// The whole text is in the tooltip, as the cell may have room for only some of it.
fn tipped(text: &str, lines: i32, classes: &[&str]) -> gtk::Widget {
    let label = widgets::text(text, lines, classes);
    label.set_tooltip_text(Some(text).filter(|text| !text.is_empty()));
    label.upcast()
}

fn word_cell(row: &Row) -> gtk::Widget {
    let cell = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
    cell.append(&widgets::text(&row.word.simplified, 1, &["title-4"]));
    if !row.word.traditional.is_empty() && row.word.traditional != row.word.simplified {
        cell.append(&widgets::text(&row.word.traditional, 1, &["caption", "dim-label"]));
    }
    cell.upcast()
}

fn pinyin_cell(row: &Row) -> gtk::Widget {
    let palette = Palette { dark: adw::StyleManager::default().is_dark() };
    let label = widgets::text(&row.word.pinyin, 2, &[]);
    let (colours, text, mut at) = (gtk::pango::AttrList::new(), label.text(), 0);
    for syllable in text.split_inclusive(' ') {
        let hex = palette.tone(Syllable::marked(syllable.trim()).tone);
        // Each part is 8 bits, and Pango wants 16.
        let part = |shift: u32| u16::from((hex >> shift) as u8) * 0x101;
        let mut colour = gtk::pango::AttrColor::new_foreground(part(16), part(8), part(0));
        colour.set_start_index(at);
        at += syllable.len() as u32;
        colour.set_end_index(at);
        colours.insert(colour);
    }
    label.set_attributes(Some(&colours));
    label.upcast()
}

fn menu_cell(row: &Row) -> gtk::Widget {
    let more = widgets::row_menu_button();
    let word = row.word.simplified.to_variant();
    more.set_create_popup_func(move |more| {
        let menu = gio::Menu::new();
        for (label, action) in [
            ("_Say", "vocabulary.say"),
            ("_Look Up Its Sentence", "vocabulary.look-up"),
            ("_Copy", "vocabulary.copy"),
            ("_Remove from Vocabulary", "vocabulary.remove"),
        ] {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&word));
            menu.append_item(&item);
        }
        more.set_popover(Some(&gtk::PopoverMenu::from_model(Some(&menu))));
    });
    more.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_words() {
        let word =
            Word { simplified: "你好".into(), pinyin: "nǐ hǎo".into(), gloss: "Hello; hi (3)".into(), ..Word::default() };
        for search in ["", "你", "hao", "nǐ", "nihao", "ni hao", "hello", "HI", "(3)"] {
            assert!(matches(&word, search), "{search}");
        }
        for search in ["再", "má", "4", "bye"] {
            assert!(!matches(&word, search), "{search}");
        }
    }
}
