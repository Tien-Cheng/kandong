//! Text from pictures: the desktop's own region picker, then Tesseract.

use std::path::PathBuf;

use futures_util::StreamExt;
use gtk::gdk_pixbuf::{InterpType, Pixbuf};
use gtk::glib::{self, variant::ToVariant};
use gtk::prelude::*;
use gtk::{gdk, gio};
use kandong_core::text::is_han;

const PORTAL: &str = "org.freedesktop.portal.Desktop";

/// Asks the desktop for a screenshot of what the user picks; `None` if they cancel.
pub async fn region() -> Result<Option<gdk::Texture>, String> {
    let failed = |e: glib::Error| format!("This desktop can't capture the screen: {}", e.message());
    let bus = gio::bus_get_future(gio::BusType::Session).await.map_err(failed)?;
    let token = format!("kandong{}", glib::random_int());
    let sender = bus.unique_name().unwrap_or_default().trim_start_matches(':').replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    // Listening starts before asking, so the answer can't be missed.
    let mut answers = bus.receive_signal_parameters::<(u32, glib::VariantDict)>(
        Some(PORTAL),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
    );
    let options = glib::VariantDict::new(None);
    options.insert("handle_token", &token);
    options.insert("interactive", true);
    bus.call_future(
        Some(PORTAL),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&glib::Variant::tuple_from_iter(["".to_variant(), options.end()])),
        None,
        gio::DBusCallFlags::NONE,
        -1,
    )
    .await
    .map_err(failed)?;
    let Some((status, results)) = answers.next().await.and_then(Result::ok) else {
        return Err("The desktop's answer to the capture couldn't be read.".into());
    };
    if status != 0 {
        // 1 is cancelled and 2 is failed, but GNOME answers 2 to Esc as well.
        eprintln!("No picture was captured (the desktop answered {status})");
        return Ok(None);
    }
    let uri = results.lookup::<String>("uri").ok().flatten().ok_or("The desktop sent no picture.")?;
    let file = gio::File::for_uri(&uri);
    let texture = gdk::Texture::from_file(&file).map_err(|e| e.message().to_owned());
    // The portal made this file for this Lookup; the user didn't ask for a screenshot to keep.
    _ = file.delete(gio::Cancellable::NONE);
    texture.map(Some)
}

/// The text in a picture. Blocks.
pub fn read_text(png: &[u8]) -> Result<String, String> {
    // Tesseract is trained on print: screen text has to be larger for it.
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    let fail = |e: glib::Error| e.message().to_owned();
    loader.write(png).map_err(fail)?;
    loader.close().map_err(fail)?;
    let picture = loader.pixbuf().ok_or("The picture is empty.")?;
    let scale = if picture.width().max(picture.height()) < 2_000 { 3 } else { 1 };
    let larger: Option<Pixbuf> = picture.scale_simple(picture.width() * scale, picture.height() * scale, InterpType::Bilinear);
    let png = larger.unwrap_or(picture).save_to_bufferv("png", &[]).map_err(fail)?;

    const INSTALL: &str = "Reading pictures needs Tesseract: sudo apt install tesseract-ocr tesseract-ocr-chi-sim";
    let file = TemporaryFile::new(&png).map_err(|e| e.to_string())?;
    let output = std::process::Command::new("tesseract")
        .arg(&file.0)
        .args(["stdout", "-l", "chi_sim+eng", "--psm", "6"])
        .output()
        .map_err(|_| INSTALL.to_owned())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(if error.contains("chi_sim") { INSTALL.into() } else { error });
    }
    Ok(without_gaps(String::from_utf8_lossy(&output.stdout).trim()))
}

/// The Backend's reading of a picture, unless there is none, or it only has the characters Tesseract
/// read in another order: models now and then shuffle a line, and Tesseract keeps the true order.
pub fn preferred(read: &str, printed: &str) -> String {
    let (read, printed) = (read.trim(), printed.trim());
    let characters = |text: &str| {
        let mut all: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
        all.sort_unstable();
        all
    };
    if read.is_empty() || characters(read) == characters(printed) { printed } else { read }.to_owned()
}

struct TemporaryFile(PathBuf);

impl TemporaryFile {
    fn new(contents: &[u8]) -> std::io::Result<Self> {
        // The runtime folder is in memory and readable by this user only.
        let path = glib::user_runtime_dir().join(format!("kandong-{}.png", glib::random_int()));
        std::fs::write(&path, contents)?;
        Ok(Self(path))
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        _ = std::fs::remove_file(&self.0);
    }
}

/// Tesseract puts spaces between Chinese characters. Those beside one go; English keeps its own.
fn without_gaps(text: &str) -> String {
    let wide = |c: Option<&char>| c.is_some_and(|c| is_han(*c) || matches!(u32::from(*c), 0x3001..=0x303F | 0xFF01..=0xFF60));
    let all: Vec<char> = text.chars().collect();
    let kept = all
        .iter()
        .enumerate()
        .filter(|(at, c)| **c != ' ' || !(wide(at.checked_sub(1).and_then(|before| all.get(before))) || wide(all.get(at + 1))));
    kept.map(|(_, c)| *c).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn prefers_the_backend_but_for_order() {
        assert_eq!(super::preferred("", " 你好 "), "你好");
        assert_eq!(super::preferred("你好吗", "你女子吗"), "你好吗");
        assert_eq!(super::preferred("世界\n你好", "你好\n世 界"), "你好\n世 界");
        assert_eq!(super::preferred("你好", ""), "你好");
    }

    #[test]
    fn closes_gaps() {
        assert_eq!(super::without_gaps("今天 我 请 你 ， 好 吗 ？\nsee you there 明天"), "今天我请你，好吗？\nsee you there明天");
    }
}
