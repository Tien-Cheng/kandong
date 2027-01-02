//! Recording a shortcut's keys.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk::{self, Key, ModifierType};
use gtk::glib;
use gtk::glib::clone;

use super::{Shell, off_main, spawn};
use crate::system::{self, Shortcut};

/// The keys as they are written for people, e.g. "Ctrl+Alt+L"; `None` if there are none.
pub fn label(accelerator: &str) -> Option<String> {
    // GTK reads "" as a key that is nothing.
    let (key, held) = gtk::accelerator_parse(accelerator).filter(|_| !accelerator.is_empty())?;
    (key != Key::VoidSymbol).then(|| gtk::accelerator_get_label(key, held).into())
}

/// Asks for new keys for `shortcut`, and calls `done` if they were kept.
pub fn record(shell: &Rc<Shell>, shortcut: &Shortcut, done: impl Fn() + 'static) {
    let name = shortcut.name;
    let heading = gtk::Label::builder().label(format!("Press the keys for “{name}”")).wrap(true).css_classes(["title-3"]).build();
    heading.set_justify(gtk::Justification::Center);
    let now = gtk::ShortcutLabel::builder().accelerator(&shortcut.accelerator).halign(gtk::Align::Center).build();
    now.set_visible(!shortcut.accelerator.is_empty());
    let hint = gtk::Label::builder().label("Esc cancels, and Backspace leaves it without any").wrap(true).build();
    hint.set_justify(gtk::Justification::Center);
    hint.set_css_classes(&["dim-label"]);
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).valign(gtk::Align::Center).build();
    content.set_margin_start(24);
    content.set_margin_end(24);
    content.set_margin_top(12);
    content.set_margin_bottom(36);
    content.append(&heading);
    content.append(&now);
    content.append(&hint);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&content));
    let dialog = adw::Dialog::builder().title("Set Shortcut").content_width(400).child(&view).build();

    // While this is open, keys that already do something come here instead. GNOME may ask the user first.
    let toplevel = shell.window.surface().and_downcast::<gdk::Toplevel>();
    if let Some(toplevel) = &toplevel {
        toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
    }
    dialog.connect_closed(move |_| _ = toplevel.as_ref().map(ToplevelExt::restore_system_shortcuts));

    let (command, done) = (shortcut.command, Rc::new(done));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(clone!(
        #[weak]
        dialog,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |keys, key, code, state| {
            let held = state & gtk::accelerator_get_default_mod_mask();
            let keys = match accelerator(unshifted(keys, key, code), held) {
                Pressed::Cancel => {
                    dialog.close();
                    return glib::Propagation::Stop;
                }
                Pressed::Nothing => return glib::Propagation::Stop,
                Pressed::Plain => {
                    say(&hint, "Hold Ctrl, Alt or Super as well, so that typing doesn’t set it off");
                    return glib::Propagation::Stop;
                }
                Pressed::Keys(keys) => keys.map(|(key, held)| gtk::accelerator_name(key, held).to_string()).unwrap_or_default(),
            };
            now.set_accelerator(&keys);
            now.set_visible(!keys.is_empty());
            let (hint, done) = (hint.clone(), Rc::clone(&done));
            spawn(async move {
                match off_main(move || system::set_shortcut(command, &keys)).await {
                    Some(Ok(())) => {
                        dialog.close();
                        done();
                    }
                    Some(Err(error)) => say(&hint, &format!("{error} Try others.")),
                    None => say(&hint, "The shortcut wasn’t kept."),
                }
            });
            glib::Propagation::Stop
        }
    ));
    dialog.add_controller(keys);
    content.set_focusable(true);
    dialog.set_focus(Some(&content));
    dialog.present(Some(&shell.window));
}

fn say(hint: &gtk::Label, problem: &str) {
    hint.set_label(problem);
    hint.set_css_classes(&["error"]);
    // A screen reader doesn't notice a label that changes.
    hint.announce(problem, gtk::AccessibleAnnouncementPriority::High);
}

#[derive(Debug, PartialEq)]
enum Pressed {
    Cancel,
    /// A modifier on its own, so far.
    Nothing,
    /// A key that is used for typing.
    Plain,
    /// `None` takes the shortcut's keys away.
    Keys(Option<(Key, ModifierType)>),
}

fn accelerator(key: Key, held: ModifierType) -> Pressed {
    let is_modifier = key.name().is_some_and(|name| {
        ["Shift_", "Control_", "Alt_", "Meta_", "Super_", "Hyper_", "ISO_"].iter().any(|start| name.starts_with(start))
            || ["Caps_Lock", "Num_Lock", "VoidSymbol"].contains(&name.as_str())
    });
    let is_function = key.name().is_some_and(|name| name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok()));
    match key {
        Key::Escape if held.is_empty() => Pressed::Cancel,
        Key::BackSpace if held.is_empty() => Pressed::Keys(None),
        _ if is_modifier => Pressed::Nothing,
        _ if (held - ModifierType::SHIFT_MASK).is_empty() && !is_function => Pressed::Plain,
        _ => Pressed::Keys(Some((key.to_lower(), held))),
    }
}

/// The key as it is without Shift, which is how shortcuts are written: 1, not !.
fn unshifted(keys: &gtk::EventControllerKey, key: Key, code: u32) -> Key {
    let Some(display) = keys.widget().map(|widget| widget.display()) else { return key };
    let found = display.map_keycode(code).unwrap_or_default();
    found.into_iter().find(|(at, _)| at.group() == keys.group() as i32 && at.level() == 0).map_or(key, |(_, plain)| plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_keys() {
        let (ctrl, alt, shift) = (ModifierType::CONTROL_MASK, ModifierType::ALT_MASK, ModifierType::SHIFT_MASK);
        let none = ModifierType::empty();
        assert_eq!(accelerator(Key::L, ctrl | alt | shift), Pressed::Keys(Some((Key::l, ctrl | alt | shift))));
        assert_eq!(accelerator(Key::F9, none), Pressed::Keys(Some((Key::F9, none))));
        assert_eq!(accelerator(Key::BackSpace, none), Pressed::Keys(None));
        assert_eq!(accelerator(Key::Escape, none), Pressed::Cancel);
        assert_eq!(accelerator(Key::Control_L, ctrl), Pressed::Nothing);
        assert_eq!(accelerator(Key::l, shift), Pressed::Plain);
        // Letters that start as the function keys do.
        assert_eq!(accelerator(Key::f, none), Pressed::Plain);
    }
}
