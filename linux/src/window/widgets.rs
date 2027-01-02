//! Small pieces the sections share.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::BoxedAnyObject;
use gtk::{gio, glib, pango};
use kandong_core::text::has_han;

use super::Shell;

/// A section: what is under its header bar.
pub fn section(header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> adw::ToolbarView {
    let view = adw::ToolbarView::new();
    view.add_top_bar(header);
    view.set_content(Some(content));
    view
}

/// A page that others can be opened from, and gone back to.
pub fn page(title: &str, header: &adw::HeaderBar, content: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    adw::NavigationPage::new(&section(header, content), title)
}

pub fn menu_button(icon: &str, label: &str, menu: &gio::Menu) -> gtk::MenuButton {
    gtk::MenuButton::builder().icon_name(icon).tooltip_text(label).menu_model(menu).build()
}

pub fn icon_button(icon: &str, label: &str) -> gtk::Button {
    gtk::Button::builder().icon_name(icon).tooltip_text(label).valign(gtk::Align::Center).css_classes(["flat"]).build()
}

pub fn button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).valign(gtk::Align::Center).build()
}

/// Titles here have names and paths in them, which aren't markup.
pub fn row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder().use_markup(false).title(title).subtitle(subtitle).build()
}

/// A row that opens something outside the window.
pub fn link_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = row(title, subtitle);
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    row
}

/// A label that takes at most `lines`, then an ellipsis.
pub fn text(text: &str, lines: i32, classes: &[&str]) -> gtk::Label {
    // Only the start of a long text can be seen, and laying out all of it would be slow.
    let words: Vec<&str> = text.split_whitespace().collect();
    let short: String = words.join(" ").chars().take(400).collect();
    let label = gtk::Label::builder()
        .label(&short)
        .xalign(0.0)
        .wrap(lines > 1)
        .wrap_mode(pango::WrapMode::WordChar)
        .lines(lines)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(classes.to_vec())
        .build();
    if has_han(&short) {
        // Otherwise the desktop's language picks the font, and may draw Japanese or Traditional forms.
        let language = pango::AttrList::new();
        language.insert(pango::AttrLanguage::new(&pango::Language::from_string("zh-cn")));
        label.set_attributes(Some(&language));
    }
    label
}

/// What a list row stands for.
pub fn item<T: Clone + 'static>(object: &glib::Object) -> Option<T> {
    Some(object.downcast_ref::<BoxedAnyObject>()?.borrow::<T>().clone())
}

/// Shows `new` in `list`, leaving the rows at each end that are the same, so that the keyboard and the
/// scrolling stay where they are.
pub fn update<T: PartialEq + 'static>(list: &gio::ListStore, new: Vec<T>) {
    let is_same =
        |at: usize, new: &T| list.item(at as u32).and_downcast::<BoxedAnyObject>().is_some_and(|old| *old.borrow::<T>() == *new);
    let (old, count) = (list.n_items() as usize, new.len());
    let start = new.iter().enumerate().take_while(|(at, new)| is_same(*at, new)).count();
    let room = old.min(count) - start;
    let end = new.iter().rev().take(room).enumerate().take_while(|(at, new)| is_same(old - 1 - at, new)).count();
    if (start, end) != (old, 0) || count != old {
        let middle: Vec<_> = new.into_iter().skip(start).take(count - start - end).map(BoxedAnyObject::new).collect();
        list.splice(start as u32, (old - start - end) as u32, &middle);
    }
}

/// Makes each row or cell with `build`, from scratch: only those near the visible ones exist.
pub fn factory<T: Clone + 'static>(build: impl Fn(&T) -> gtk::Widget + 'static) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(move |_, object| {
        let Some(cell) = object.downcast_ref::<gtk::ListItem>() else { return };
        cell.set_child(cell.item().and_then(|object| item::<T>(&object)).map(|item| build(&item)).as_ref());
    });
    factory.connect_unbind(|_, object| {
        if let Some(cell) = object.downcast_ref::<gtk::ListItem>() {
            cell.set_child(gtk::Widget::NONE);
        }
    });
    factory
}

/// Rows opened by a click or Enter. A row's widget name says which it is, for `focused`; `label` is
/// what a screen reader calls it.
pub fn list_view<T: Clone + 'static>(
    list: &gio::ListStore,
    label: impl Fn(&T) -> &str + 'static,
    build: impl Fn(&T) -> gtk::Widget + 'static,
) -> (gtk::ListView, gtk::ScrolledWindow) {
    let factory = factory(build);
    factory.connect_bind(move |_, object| {
        let Some(row) = object.downcast_ref::<gtk::ListItem>() else { return };
        if let Some(item) = row.item().and_then(|object| item::<T>(&object)) {
            row.set_accessible_label(label(&item));
        }
    });
    let view = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(list.clone())))
        .factory(&factory)
        .single_click_activate(true)
        .show_separators(true)
        .build();
    // Not the builder's `css_classes`, which would take away the separators' own.
    view.add_css_class("rich-list");
    (view.clone(), gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&view).build())
}

pub fn search_bar(search: &gtk::SearchEntry) -> adw::Clamp {
    let clamp = adw::Clamp::builder().maximum_size(560).child(search).build();
    clamp.set_margin_start(12);
    clamp.set_margin_end(12);
    clamp.set_margin_top(6);
    clamp.set_margin_bottom(6);
    clamp
}

pub fn row_menu_button() -> gtk::MenuButton {
    let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("More").valign(gtk::Align::Center);
    button.css_classes(["flat"]).build()
}

/// A list row with its menu at the end, also opened by a right click.
pub fn row_with_menu(name: &str, content: &impl IsA<gtk::Widget>, more: &gtk::MenuButton) -> gtk::Widget {
    let row = gtk::Box::builder().spacing(6).name(name).build();
    row.append(content);
    row.append(more);
    let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
    let more = more.downgrade();
    click.connect_pressed(move |_, _, _, _| _ = more.upgrade().map(|more| more.popup()));
    row.add_controller(click);
    row.upcast()
}

/// Opens the menu at the end of `row` if the key is one that opens menus.
pub fn open_menu(row: &gtk::Widget, key: gtk::gdk::Key, held: gtk::gdk::ModifierType) -> glib::Propagation {
    use gtk::gdk::{Key, ModifierType};
    if key != Key::Menu && !(key == Key::F10 && held.contains(ModifierType::SHIFT_MASK)) {
        return glib::Propagation::Proceed;
    }
    // In a table it is inside the last cell.
    let end = std::iter::successors(row.last_child(), |widget| widget.last_child());
    match end.filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok()).next() {
        Some(menu) => {
            menu.popup();
            glib::Propagation::Stop
        }
        None => glib::Propagation::Proceed,
    }
}

/// The widget of the row with the keyboard.
pub fn focused(view: &gtk::ListView) -> Option<gtk::Widget> {
    view.focus_child()?.first_child()
}

/// A row that picks one of some values, and hears only the user's picks.
pub struct Choice<T> {
    pub row: adw::ComboRow,
    options: RefCell<Vec<(T, String)>>,
    syncing: Cell<bool>,
}

impl<T: Clone + PartialEq + 'static> Choice<T> {
    pub fn new(title: &str, subtitle: &str) -> Rc<Self> {
        let row = adw::ComboRow::builder().title(title).subtitle(subtitle).build();
        // The row's own way to show the choice gives it only what the words beside it leave.
        row.set_list_factory(row.factory().as_ref());
        let chosen = gtk::SignalListItemFactory::new();
        chosen.connect_bind(|_, object| {
            let Some(cell) = object.downcast_ref::<gtk::ListItem>() else { return };
            let name = cell.item().and_downcast::<gtk::StringObject>().map(|name| name.string()).unwrap_or_default();
            let label = gtk::Label::builder().label(name.as_str()).ellipsize(pango::EllipsizeMode::End).xalign(1.0).build();
            // Two more, as these are of an average width.
            label.set_width_chars(name.chars().count().min(14) as i32 + 2);
            cell.set_child(Some(&label));
        });
        row.set_factory(Some(&chosen));
        Rc::new(Self { row, options: RefCell::default(), syncing: Cell::default() })
    }

    pub fn connect_picked(self: &Rc<Self>, picked: impl Fn(T) + 'static) {
        let this = Rc::downgrade(self);
        self.row.connect_selected_notify(move |row| {
            let Some(this) = this.upgrade().filter(|this| !this.syncing.get()) else { return };
            let value = this.options.borrow().get(row.selected() as usize).map(|(value, _)| value.clone());
            if let Some(value) = value {
                picked(value);
            }
        });
    }

    pub fn set<S: Into<String>>(&self, options: impl IntoIterator<Item = (T, S)>, current: &T) {
        let options: Vec<(T, String)> = options.into_iter().map(|(value, name)| (value, name.into())).collect();
        self.syncing.set(true);
        if *self.options.borrow() != options {
            let names: Vec<&str> = options.iter().map(|(_, name)| name.as_str()).collect();
            self.row.set_model(Some(&gtk::StringList::new(&names)));
            drop(names);
            *self.options.borrow_mut() = options;
        }
        let at = self.options.borrow().iter().position(|(value, _)| value == current);
        self.row.set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        self.syncing.set(false);
    }
}

type Remove = Box<dyn Fn(Vec<String>)>;

/// Removals that can be undone: the rows go at once, and the file is changed when the toast does. So
/// Undo has nothing to put back, and can't lose columns the user added.
#[derive(Default)]
pub struct Removals {
    /// Rows not to show, though they may still be in the file.
    pub hidden: RefCell<HashSet<String>>,
    waiting: RefCell<Option<(adw::Toast, Vec<String>)>>,
    remove: RefCell<Option<Remove>>,
}

impl Removals {
    /// `remove` takes them out of the file, then calls `done`.
    pub fn connect_remove(&self, remove: impl Fn(Vec<String>) + 'static) {
        *self.remove.borrow_mut() = Some(Box::new(remove));
    }

    pub fn done(&self, ids: &[String]) {
        self.hidden.borrow_mut().retain(|id| !ids.contains(id));
    }

    /// `redraw` is called now and if it is undone.
    pub fn add(self: &Rc<Self>, shell: &Shell, ids: Vec<String>, title: &str, redraw: impl Fn() + 'static) {
        // One at a time, so that Undo is always about the last one.
        self.finish();
        self.hidden.borrow_mut().extend(ids.iter().cloned());
        redraw();
        let toast = adw::Toast::builder().title(title).use_markup(false).button_label("_Undo").timeout(6).build();
        *self.waiting.borrow_mut() = Some((toast.clone(), ids));
        let this = Rc::clone(self);
        toast.connect_button_clicked(move |toast| {
            if let Some(ids) = this.taken(toast) {
                this.done(&ids);
                redraw();
            }
        });
        let this = Rc::clone(self);
        toast.connect_dismissed(move |toast| _ = this.taken(toast).map(|ids| this.commit(ids)));
        shell.toasts.add_toast(toast);
    }

    fn taken(&self, toast: &adw::Toast) -> Option<Vec<String>> {
        self.waiting.borrow_mut().take_if(|(waiting, _)| waiting == toast).map(|(_, ids)| ids)
    }

    fn commit(&self, mut ids: Vec<String>) {
        // One that left the file in the meantime and came back is wanted again.
        ids.retain(|id| self.hidden.borrow().contains(id));
        if let Some(remove) = self.remove.borrow().as_ref().filter(|_| !ids.is_empty()) {
            remove(ids);
        }
    }

    /// Makes one that is waiting final.
    pub fn finish(&self) {
        let waiting = self.waiting.take();
        if let Some((toast, ids)) = waiting {
            self.commit(ids);
            toast.dismiss();
        }
    }

    /// The same, for a caller that removes them itself, before another change to the file.
    pub fn take(&self) -> Vec<String> {
        let Some((toast, ids)) = self.waiting.take() else { return vec![] };
        self.done(&ids);
        toast.dismiss();
        ids
    }

    /// Forgets those no longer in the file.
    pub fn keep_only<'a>(&self, in_file: impl Iterator<Item = &'a str>) {
        let in_file: HashSet<&str> = in_file.collect();
        self.hidden.borrow_mut().retain(|id| in_file.contains(id.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_only_what_changed() {
        let list = gio::ListStore::new::<BoxedAnyObject>();
        let show = |new: &[i32]| {
            let changes = Rc::new(Cell::new((0, 0, 0)));
            let id = list.connect_items_changed({
                let changes = Rc::clone(&changes);
                move |_, at, removed, added| changes.set((at, removed, added))
            });
            update(&list, new.to_vec());
            list.disconnect(id);
            let shown: Vec<i32> = list.iter::<glib::Object>().filter_map(|object| item(&object.ok()?)).collect();
            assert_eq!(shown, new);
            changes.get()
        };
        assert_eq!(show(&[1, 2, 3, 4]), (0, 0, 4));
        assert_eq!(show(&[1, 2, 3, 4]), (0, 0, 0));
        assert_eq!(show(&[1, 2, 4]), (2, 1, 0));
        assert_eq!(show(&[0, 1, 2, 4]), (0, 0, 1));
        assert_eq!(show(&[0, 1, 9, 4]), (2, 1, 1));
        // The same value again at the end, where the two ends could overlap.
        assert_eq!(show(&[0, 1, 9, 4, 4]), (4, 0, 1));
        assert_eq!(show(&[0, 1, 9, 4]), (4, 1, 0));
        assert_eq!(show(&[]), (0, 4, 0));
    }
}
