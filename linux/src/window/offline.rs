//! Offline Translate's files: their download, and deleting them.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use gtk::glib::clone;

use super::ai::{Ai, Download};
use super::{off_main, spawn, widgets};
use crate::ai::{Cancel, offline};
use crate::app;

pub struct Row {
    pub group: adw::PreferencesGroup,
    row: adw::ActionRow,
    button: gtk::Button,
    progress: gtk::ProgressBar,
}

impl Row {
    /// `id` is the Backend's.
    pub fn new(ai: &Rc<Ai>, id: &str) -> Self {
        let button = widgets::button("Download");
        let row = widgets::row("Translation Files", "");
        row.add_suffix(&button);
        let progress = gtk::ProgressBar::builder().margin_top(12).visible(false).build();
        progress.update_property(&[gtk::accessible::Property::Label("Download")]);
        let group = adw::PreferencesGroup::new();
        group.add(&row);
        group.add(&progress);
        button.connect_clicked(clone!(
            #[weak]
            ai,
            #[to_owned]
            id,
            move |_| pressed(&ai, &id)
        ));
        Self { group, row, button, progress }
    }

    pub fn sync(&self, ai: &Ai, id: &str) {
        let (downloads, size) = (ai.downloads.borrow(), offline::download_size() as f64 / 1e6);
        let (label, class, subtitle) = match downloads.get(id) {
            Some(Download::Under(at, _)) => ("Stop", None, format!("{:.0} of {size:.0} MB", at * size)),
            Some(Download::Failed(error)) => ("Try Again", Some("suggested-action"), error.clone()),
            None if offline::is_installed() => ("Delete", None, "On this computer".into()),
            None => ("Download", Some("suggested-action"), format!("{size:.0} MB, from Mozilla")),
        };
        self.row.set_subtitle(&subtitle);
        self.button.set_label(label);
        self.button.set_css_classes(class.as_slice());
        let fraction = if let Some(Download::Under(at, _)) = downloads.get(id) { Some(*at) } else { None };
        self.progress.set_visible(fraction.is_some());
        self.progress.set_fraction(fraction.unwrap_or(0.0));
    }
}

fn pressed(ai: &Rc<Ai>, id: &str) {
    if let Some(Download::Under(_, cancel)) = ai.downloads.borrow().get(id) {
        // Its own ending clears it.
        return cancel.cancel();
    }
    let (ai, id) = (Rc::clone(ai), id.to_owned());
    if offline::is_installed() {
        return spawn(async move {
            if let Some(Err(error)) = off_main(offline::remove).await {
                ai.shell.toast(&error);
            }
            ai.reload_page(&id);
        });
    }
    let cancel = Cancel::default();
    ai.downloads.borrow_mut().insert(id.clone(), Download::Under(0.0, cancel.clone()));
    ai.sync_page();
    spawn(async move {
        let stop = cancel.clone();
        let heard = |at: f64| {
            if let Some(Download::Under(now, _)) = ai.downloads.borrow_mut().get_mut(&id) {
                *now = at.clamp(0.0, 1.0);
            }
            ai.sync_page();
        };
        let result = app::run(move |send| offline::download(&stop, send), heard).await;
        ai.downloads.borrow_mut().remove(&id);
        if !cancel.is_cancelled() && !matches!(result, Some(Ok(()))) {
            let error = result.and_then(Result::err).map_or("The download failed.".into(), |error| error.to_string());
            ai.downloads.borrow_mut().insert(id.clone(), Download::Failed(error));
        }
        ai.reload_page(&id);
    });
}
