//! What the panel, the main window and the tray share. Lives on the main thread.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures_channel::mpsc;
use futures_util::StreamExt;
use gtk::{gio, glib};
use kandong_core::analyzer::OfflineAnalyzer;
use kandong_core::cedict::CeDict;
use kandong_core::grammar::Grammar;
use kandong_core::hsk::HskTable;
use kandong_core::segmenter::JiebaSegmenter;

use crate::engine::Engine;
use crate::panel::Panel;
use crate::settings::{self, Settings};
use crate::store::Store;
use crate::window::{MainWindow, Tab};
use crate::workspace::Workspace;
use crate::{Open, data, dictionaries, grammar};

/// What changed, so that only what shows it is drawn again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Settings,
    /// Vocabulary, Terms, Context or Add-on dictionaries: by Kandong, or in the files.
    Workspace,
    History,
}

type Listener = Rc<dyn Fn(Change)>;

pub struct App {
    pub gtk: adw::Application,
    pub store: Arc<Store>,
    settings: RefCell<Settings>,
    workspace: RefCell<Arc<Workspace>>,
    watcher: RefCell<Option<gio::FileMonitor>>,
    analyzer: Analyzer,
    /// Loaded when first needed, and the packs it shows.
    grammar: RefCell<Option<(Vec<String>, Rc<Grammar>)>>,
    listeners: RefCell<Vec<Listener>>,
    panel: OnceCell<Rc<Panel>>,
    window: OnceCell<Rc<MainWindow>>,
}

/// The dictionaries, loaded once for a Workspace and again when its Add-ons change.
#[derive(Clone, Default)]
struct Analyzer(Arc<Mutex<Option<Loaded>>>);

/// The Workspace's folder, its Add-ons' `stamp`, and the dictionaries.
type Loaded = (std::path::PathBuf, u64, Arc<OfflineAnalyzer>);

impl Analyzer {
    fn get(&self, workspace: &std::path::Path) -> Result<Arc<OfflineAnalyzer>, String> {
        let mut loaded = self.0.lock().unwrap_or_else(|broken| broken.into_inner());
        let stamp = dictionaries::stamp(workspace);
        if let Some((folder, at, analyzer)) = &*loaded
            && folder == workspace
            && *at == stamp
        {
            return Ok(Arc::clone(analyzer));
        }
        let read = |name| std::fs::read_to_string(data(name)).map_err(|e| format!("The dictionary can't be read ({name}): {e}"));
        let (dict, hsk) = (read("cedict_ts.u8")?, read("hsk.tsv")?);
        let dict = CeDict::parse(&dict, &dictionaries::load(workspace));
        let analyzer = Arc::new(OfflineAnalyzer::new(dict, HskTable::parse(&hsk), Box::new(JiebaSegmenter::new())));
        *loaded = Some((workspace.to_owned(), stamp, Arc::clone(&analyzer)));
        Ok(analyzer)
    }
}

/// Changes with the files in a folder.
fn stamp(folder: &std::path::Path) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = files.filter_map(|f| Some((f.file_name(), f.metadata().ok()?.modified().ok()?))).collect();
    files.sort();
    let mut hasher = DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

impl App {
    pub fn new(gtk: &adw::Application) -> Rc<Self> {
        let settings = Settings::load(&settings::folder());
        let store = Store::open(&glib::user_data_dir().join("kandong/history.sqlite")).unwrap_or_else(|error| {
            eprintln!("History won't be kept: {error}");
            Store::in_memory()
        });
        store.set_retention(settings.history_days);
        let workspace = Arc::new(Workspace::new(settings.workspace_folder()));
        let app = Rc::new(Self {
            gtk: gtk.clone(),
            store: Arc::new(store),
            settings: RefCell::new(settings),
            workspace: RefCell::new(workspace),
            watcher: RefCell::default(),
            analyzer: Analyzer::default(),
            grammar: RefCell::default(),
            listeners: RefCell::default(),
            panel: OnceCell::new(),
            window: OnceCell::new(),
        });
        app.open_workspace();
        app
    }

    /// Makes the Workspace's files if they are missing, watches them and loads the dictionaries.
    fn open_workspace(self: &Rc<Self>) {
        use gtk::prelude::*;
        let workspace = self.workspace();
        if let Err(error) = workspace.ensure_exists() {
            eprintln!("The Workspace can't be used: {error}");
        }
        let (analyzer, folder) = (self.analyzer.clone(), workspace.folder().to_owned());
        std::thread::spawn(move || _ = analyzer.get(&folder));
        let monitor =
            gio::File::for_path(workspace.folder()).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
        if let Ok(monitor) = &monitor {
            let (this, pending) = (Rc::downgrade(self), Rc::new(Cell::new(false)));
            monitor.connect_changed(move |_, _, _, _| {
                // One save is several events.
                if pending.replace(true) {
                    return;
                }
                let (this, pending) = (this.clone(), Rc::clone(&pending));
                glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                    pending.set(false);
                    if let Some(this) = this.upgrade() {
                        this.changed(Change::Workspace);
                    }
                });
            });
        }
        // The desktop's programs share a small number of watches, and can use them up.
        if monitor.is_err() {
            let (this, before) = (Rc::downgrade(self), Cell::new(stamp(workspace.folder())));
            glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
                let Some(this) = this.upgrade().filter(|this| Arc::ptr_eq(&this.workspace(), &workspace)) else {
                    return glib::ControlFlow::Break;
                };
                let now = stamp(workspace.folder());
                if before.replace(now) != now {
                    this.changed(Change::Workspace);
                }
                glib::ControlFlow::Continue
            });
        }
        *self.watcher.borrow_mut() = monitor.ok();
    }

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// Edits, saves and tells everyone. Does nothing if nothing changed.
    pub fn update_settings(self: &Rc<Self>, edit: impl FnOnce(&mut Settings)) {
        if let Err(error) = self.try_update_settings(edit) {
            eprintln!("The settings weren't saved: {error}");
        }
    }

    /// As `update_settings`. If they can't be saved they still hold until Kandong quits.
    pub fn try_update_settings(self: &Rc<Self>, edit: impl FnOnce(&mut Settings)) -> std::io::Result<()> {
        let (old, mut new) = (self.settings(), self.settings());
        edit(&mut new);
        let new = new.normalized();
        if new == old {
            return Ok(());
        }
        let saved = new.save(&settings::folder());
        *self.settings.borrow_mut() = new.clone();
        if new.history_days != old.history_days {
            self.store.set_retention(new.history_days);
            self.changed(Change::History);
        }
        if new.workspace != old.workspace {
            *self.workspace.borrow_mut() = Arc::new(Workspace::new(new.workspace_folder()));
            self.open_workspace();
            self.changed(Change::Workspace);
        }
        self.changed(Change::Settings);
        saved
    }

    pub fn workspace(&self) -> Arc<Workspace> {
        Arc::clone(&self.workspace.borrow())
    }

    /// The Grammar patterns to look for.
    pub fn grammar(&self) -> Rc<Grammar> {
        let shown = self.settings.borrow().grammar.clone();
        let mut loaded = self.grammar.borrow_mut();
        if let Some((_, grammar)) = loaded.as_ref().filter(|(packs, _)| *packs == shown) {
            return Rc::clone(grammar);
        }
        let grammar = Rc::new(grammar::load(&shown));
        *loaded = Some((shown, Rc::clone(&grammar)));
        grammar
    }

    /// Reads the packs again when they are next needed, as their files have changed.
    pub fn reload_grammar(&self) {
        self.grammar.take();
    }

    /// Waits for the dictionaries if they are still loading.
    pub async fn engine(&self) -> Result<Engine, String> {
        let (analyzer, workspace) = (self.analyzer.clone(), self.workspace());
        let folder = workspace.folder().to_owned();
        let loaded = gio::spawn_blocking(move || analyzer.get(&folder)).await;
        let analyzer = loaded.unwrap_or_else(|_| Err("The dictionary couldn't be loaded.".into()))?;
        Ok(Engine { analyzer, workspace })
    }

    /// Calls `heard` after each change, for as long as Kandong runs.
    pub fn connect_changed(&self, heard: impl Fn(Change) + 'static) {
        self.listeners.borrow_mut().push(Rc::new(heard));
    }

    /// Tells everyone about a change made outside `update_settings`, e.g. to the store.
    pub fn changed(&self, change: Change) {
        let listeners = self.listeners.borrow().clone();
        listeners.iter().for_each(|heard| heard(change));
    }

    pub fn panel(self: &Rc<Self>) -> Rc<Panel> {
        Rc::clone(self.panel.get_or_init(|| Panel::new(self)))
    }

    pub fn open(self: &Rc<Self>, open: Open) {
        match open {
            Open::Window(tab) => self.show_window(tab, None),
            Open::LookUp { source, local } => self.panel().open(source, local),
        }
    }

    pub fn show_window(self: &Rc<Self>, tab: Tab, backend: Option<&str>) {
        self.window.get_or_init(|| MainWindow::new(self)).show(tab, backend);
    }
}

/// Runs `work` on another thread. What it sends arrives here in order, before the result; the result
/// is `None` if it panicked.
pub async fn run<E: Send + 'static, T: Send + 'static>(
    work: impl FnOnce(&mut dyn FnMut(E)) -> T + Send + 'static,
    mut on_event: impl FnMut(E),
) -> Option<T> {
    let (sender, mut events) = mpsc::unbounded();
    let result = gio::spawn_blocking(move || work(&mut |event| _ = sender.unbounded_send(event)));
    while let Some(event) = events.next().await {
        on_event(event);
    }
    result.await.ok()
}

/// Opens a page in the browser.
pub fn open_url(url: &str) {
    if let Err(error) = gio::AppInfo::launch_default_for_uri(url, gio::AppLaunchContext::NONE) {
        eprintln!("The browser didn't open {url}: {error}");
    }
}
