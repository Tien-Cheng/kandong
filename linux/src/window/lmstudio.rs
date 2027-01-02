//! The model recommended for LM Studio on this computer, and its download.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use gtk::glib::clone;

use super::ai::{Ai, Download};
use super::{off_main, spawn, widgets};
use crate::ai::{Cancel, Model};
use crate::app;
use crate::settings::BackendConfig;

use not_yet as lmstudio; // LEAD: connect: `use crate::ai::lmstudio;`, and delete `not_yet`.

mod not_yet {
    use crate::ai::{Cancel, Error};
    use crate::settings::BackendConfig;

    #[derive(Clone)]
    pub struct Recommended {
        pub id: String,
        pub name: String,
        pub bytes: u64,
    }

    pub fn recommended() -> Option<Recommended> {
        None
    }

    pub fn download(_: &BackendConfig, _: &str, _: &Cancel, _: &mut dyn FnMut(f64)) -> Result<(), Error> {
        Err(Error::Failed("Not built yet.".into()))
    }
}

pub struct Row {
    pub group: adw::PreferencesGroup,
    row: adw::ActionRow,
    button: gtk::Button,
    progress: gtk::ProgressBar,
    wanted: std::cell::RefCell<Option<lmstudio::Recommended>>,
}

impl Row {
    /// `id` is the Backend's.
    pub fn new(ai: &Rc<Ai>, id: &str) -> Rc<Self> {
        let button = widgets::button("Download");
        let row = adw::ActionRow::builder().title("Looking…").use_markup(false).build();
        row.add_suffix(&button);
        let progress = gtk::ProgressBar::builder().margin_top(12).visible(false).build();
        progress.update_property(&[gtk::accessible::Property::Label("Download")]);
        let group = adw::PreferencesGroup::builder().title("Recommended for This Computer").build();
        group.add(&row);
        group.add(&progress);
        let this = Rc::new(Self { group, row, button, progress, wanted: Default::default() });
        this.button.connect_clicked(clone!(
            #[weak]
            this,
            #[weak]
            ai,
            #[to_owned]
            id,
            move |_| {
                let wanted = this.wanted.borrow().as_ref().map(|wanted| wanted.id.clone());
                if let Some(model) = wanted {
                    pressed(&ai, &id, &model);
                }
            }
        ));
        let (found, ai) = (Rc::downgrade(&this), Rc::downgrade(ai));
        spawn(async move {
            let wanted = off_main(lmstudio::recommended).await.flatten();
            if let Some((this, ai)) = found.upgrade().zip(ai.upgrade()) {
                *this.wanted.borrow_mut() = wanted;
                ai.sync_page();
            }
        });
        this
    }

    /// `models` is what LM Studio has, if it could be asked.
    pub fn sync(&self, ai: &Ai, config: &BackendConfig, models: Option<&[Model]>) {
        let wanted = self.wanted.borrow();
        let Some(wanted) = wanted.as_ref() else {
            self.row.set_title("No model to recommend");
            self.row.set_subtitle("Local models need about 16 GB of memory, and 9 GB free on the disk, to run well. An online service will be quicker here.");
            self.button.set_visible(false);
            return;
        };
        self.row.set_title(&wanted.name);
        let downloads = ai.downloads.borrow();
        let download = downloads.get(&config.id);
        let has_it = models.is_some_and(|models| models.iter().any(|model| model.id == wanted.id));
        let in_use = has_it && config.model == wanted.id;
        let (label, subtitle) = match download {
            Some(Download::Under(at, _)) if *at >= 1.0 => ("Stop Watching", "Loading it into memory…".into()),
            Some(Download::Under(at, _)) => {
                ("Stop Watching", format!("{:.1} of {:.1} GB", at * wanted.bytes as f64 / 1e9, wanted.bytes as f64 / 1e9))
            }
            Some(Download::Failed(error)) => ("Try Again", error.clone()),
            None if in_use => ("In Use", "LM Studio has it, and this Backend uses it.".into()),
            None if has_it => ("Use It", "LM Studio already has it.".into()),
            None if models.is_none() => ("Download", "Start LM Studio’s server to download it here.".into()),
            None => ("Download", format!("About {:.1} GB, downloaded by LM Studio", wanted.bytes as f64 / 1e9)),
        };
        self.row.set_subtitle(&subtitle);
        self.button.set_label(label);
        self.button.set_visible(true);
        let can_press = !in_use && (models.is_some() || matches!(download, Some(Download::Under(..))));
        self.button.set_sensitive(can_press);
        self.button.set_tooltip_text(
            (label == "Stop Watching").then_some("Kandong stops following it. LM Studio carries on unless you stop it there."),
        );
        let fraction = if let Some(Download::Under(at, _)) = download { Some(*at) } else { None };
        self.progress.set_visible(fraction.is_some());
        self.progress.set_fraction(fraction.unwrap_or(0.0));
        let has_it = has_it && download.is_none();
        self.button.set_css_classes(if has_it || fraction.is_some() { &[] } else { &["suggested-action"] });
    }
}

fn pressed(ai: &Rc<Ai>, id: &str, model: &str) {
    if let Some(Download::Under(_, cancel)) = ai.downloads.borrow().get(id) {
        // Its own ending clears it.
        return cancel.cancel();
    }
    let Some(config) = ai.config(id) else { return };
    if ai.page_models(id).is_some_and(|models| models.iter().any(|m| m.id == model)) {
        return ai.edit(id, |config| config.model = model.to_owned());
    }
    let cancel = Cancel::default();
    ai.downloads.borrow_mut().insert(id.to_owned(), Download::Under(0.0, cancel.clone()));
    ai.sync_page();
    let (ai, id, model) = (Rc::clone(ai), id.to_owned(), model.to_owned());
    spawn(async move {
        let (before, wanted, stop) = (config.clone(), model.clone(), cancel.clone());
        let heard = |at: f64| {
            if let Some(Download::Under(now, _)) = ai.downloads.borrow_mut().get_mut(&id) {
                *now = if at.is_finite() { at.clamp(0.0, 1.0) } else { 0.0 };
            }
            ai.sync_page();
        };
        let result = app::run(move |send| lmstudio::download(&config, &wanted, &stop, send), heard).await;
        ai.downloads.borrow_mut().remove(&id);
        match result {
            _ if cancel.is_cancelled() => {}
            Some(Ok(())) => {
                // Only if the Backend is still that server's, and no other model was picked meanwhile.
                if ai.config(&id).is_some_and(|now| now.kind == before.kind && now.model == before.model) {
                    ai.edit(&id, |config| config.model = model);
                }
            }
            failed => {
                let error = failed.and_then(Result::err).map_or("The download failed.".into(), |error| error.to_string());
                ai.downloads.borrow_mut().insert(id.clone(), Download::Failed(error));
            }
        }
        ai.reload_page(&id);
    });
}
