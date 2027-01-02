//! About Kandong, and Feedback.

use std::rc::Rc;

use adw::prelude::*;

use super::Shell;
use crate::app::open_url;
use crate::system;

/// Opens a new issue for the user to read, finish and send.
pub fn send_feedback() {
    open_url(&system::feedback_url(None));
}

pub fn show(shell: &Rc<Shell>) {
    let about = adw::AboutDialog::builder()
        .application_name("Kandong")
        .application_icon("com.tiencheng.kandong")
        .developer_name("Tien-Cheng")
        .version(env!("CARGO_PKG_VERSION"))
        .comments("Read the Chinese that’s already on your screen.")
        .website("https://kandong.tiencheng.dev")
        .issue_url(system::feedback_url(None))
        .copyright("© 2026 Tien-Cheng")
        .license_type(gtk::License::MitX11)
        .build();
    let credit = |title: &str, licence: &str, kind: gtk::License| about.add_legal_section(title, None, kind, Some(licence));
    credit(
        "CC-CEDICT (dictionary)",
        "<a href=\"https://www.mdbg.net/chinese/dictionary?page=cc-cedict\">CC-CEDICT</a>, <a href=\"https://creativecommons.org/licenses/by-sa/4.0/\">CC BY-SA 4.0</a>",
        gtk::License::Custom,
    );
    credit(
        "HSK 3.0 levels",
        "<a href=\"https://github.com/drkameleon/complete-hsk-vocabulary\">complete-hsk-vocabulary</a>, MIT License",
        gtk::License::Custom,
    );
    credit(
        "LXGW WenKai Lite (typeface)",
        "<a href=\"https://github.com/lxgw/LxgwWenKai-Lite\">LXGW WenKai Lite</a>, <a href=\"https://openfontlicense.org\">SIL Open Font License 1.1</a>",
        gtk::License::Custom,
    );
    credit(
        "Technical terms (if you download them)",
        "Ben Murphy, <a href=\"https://glossary.eto.tech\">CSET-ETO Chinese Technical Glossary</a>, <a href=\"https://creativecommons.org/licenses/by-nc/4.0/\">CC BY-NC 4.0</a>: for non-commercial use. Converted to CC-CEDICT’s format by Kandong.",
        gtk::License::Custom,
    );
    credit(
        "Offline Translate",
        "<a href=\"https://crates.io/crates/fxtranslate\">fxtranslate</a> and, if you download them, <a href=\"https://github.com/mozilla/translations\">Firefox’s translation models</a>, <a href=\"https://www.mozilla.org/MPL/2.0/\">Mozilla Public License 2.0</a>",
        gtk::License::Custom,
    );
    about.present(Some(&shell.window));
}
