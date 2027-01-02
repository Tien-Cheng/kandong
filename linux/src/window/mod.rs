//! The main window: History, Vocabulary, Terms, AI and Settings.

use std::rc::Rc;

use crate::app::App;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    History,
    Vocabulary,
    Terms,
    Ai,
    Settings,
}

pub struct MainWindow {}

impl MainWindow {
    pub fn new(_app: &Rc<App>) -> Rc<Self> {
        Rc::new(Self {})
    }

    /// Opens the window, or brings it to the front, at a tab. `backend` opens that Backend's page in AI.
    pub fn show(self: &Rc<Self>, _tab: Tab, _backend: Option<&str>) {}
}
