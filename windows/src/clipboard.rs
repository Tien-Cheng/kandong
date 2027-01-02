//! Copying a selection without the user losing what they had copied.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError};
use windows::Win32::Graphics::Gdi::{DeleteEnhMetaFile, GetEnhMetaFileBits, HENHMETAFILE, SetEnhMetaFileBits};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
    VK_C, VK_CONTROL, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowThreadProcessId, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::w;

use crate::trigger::{OWN_INPUT, presses};

const BITMAP: u32 = 2;
const METAFILE: u32 = 3;
const DIB: u32 = 8;
const PALETTE: u32 = 9;
const UNICODE_TEXT: u32 = 13;
const ENHANCED_METAFILE: u32 = 14;
const DIB_V5: u32 = 17;

/// Windows lets only a window put things on the clipboard. This one is never seen, and is destroyed
/// straight after, as its thread doesn't answer messages.
struct Owner(HWND);

impl Owner {
    fn new() -> Option<Self> {
        let (style, look) = (WINDOW_EX_STYLE(0), WINDOW_STYLE(0));
        unsafe { CreateWindowExW(style, w!("STATIC"), None, look, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }
            .ok()
            .map(Self)
    }

    /// Another app may have the clipboard open for a moment.
    fn open(&self) -> Option<Open> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(Some(self.0)) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        _ = unsafe { DestroyWindow(self.0) };
    }
}

/// While this is held, no other app can change the clipboard.
struct Open;

impl Drop for Open {
    fn drop(&mut self) {
        _ = unsafe { CloseClipboard() };
    }
}

/// Something to give to the clipboard, which then owns it.
enum Block {
    Memory(HGLOBAL),
    Drawing(HENHMETAFILE),
}

impl Block {
    fn new(format: u32, bytes: &[u8]) -> Option<Self> {
        if format == ENHANCED_METAFILE {
            let drawing = unsafe { SetEnhMetaFileBits(bytes) };
            return (!drawing.is_invalid()).then_some(Self::Drawing(drawing));
        }
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
            let block = Self::Memory(memory);
            let data = GlobalLock(memory);
            if data.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
            _ = GlobalUnlock(memory);
            Some(block)
        }
    }

    fn give(self, format: u32) -> bool {
        let handle = match &self {
            Self::Memory(memory) => memory.0,
            Self::Drawing(drawing) => drawing.0,
        };
        let given = unsafe { SetClipboardData(format, Some(HANDLE(handle))) }.is_ok();
        if given {
            std::mem::forget(self);
        }
        given
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        match self {
            Self::Memory(memory) => _ = unsafe { GlobalFree(Some(*memory)) },
            Self::Drawing(drawing) => _ = unsafe { DeleteEnhMetaFile(Some(*drawing)) },
        }
    }
}

/// How one format on the clipboard is kept.
#[derive(Debug, PartialEq, Eq)]
enum Keep {
    Memory,
    Drawing,
    /// That it is there is all it says, and apps may give it no data. It matters, as it may be keeping a
    /// password out of the clipboard history.
    Marker,
    /// Windows or the app makes it again from the others.
    Skip,
    /// It would be lost.
    Cannot,
}

/// `all`: every format there. `name`: of a format an app has registered.
fn keep(format: u32, name: &str, all: &[u32]) -> Keep {
    let has = |any: &[u32]| all.iter().any(|f| any.contains(f));
    match format {
        BITMAP | PALETTE if has(&[DIB, DIB_V5]) => Keep::Skip,
        METAFILE if has(&[ENHANCED_METAFILE]) => Keep::Skip,
        ENHANCED_METAFILE => Keep::Drawing,
        // These hold handles, as do the private and GDI ranges. CF_DSPTEXT (0x81) is memory.
        BITMAP | METAFILE | PALETTE | 0x80 | 0x82..=0x8E | 0x200..=0x3FF => Keep::Cannot,
        // How OLE finds the app that copied.
        _ if matches!(name, "DataObject" | "Ole Private Data") => Keep::Skip,
        _ if matches!(name, "ExcludeClipboardContentFromMonitorProcessing" | "Clipboard Viewer Ignore") => Keep::Marker,
        _ => Keep::Memory,
    }
}

fn name(format: u32) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClipboardFormatNameW(format, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// None if they can't be listed, which isn't the same as there being none.
fn formats(_: &Open) -> Option<Vec<u32>> {
    let (mut all, mut format) = (vec![], 0);
    loop {
        unsafe { SetLastError(ERROR_SUCCESS) };
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            return (unsafe { GetLastError() } == ERROR_SUCCESS).then_some(all);
        }
        all.push(format);
    }
}

fn read(_: &Open, format: u32) -> Option<Vec<u8>> {
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(memory);
        let data = GlobalLock(memory);
        if data.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec();
        _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

fn read_drawing(_: &Open) -> Option<Vec<u8>> {
    unsafe {
        let drawing = HENHMETAFILE(GetClipboardData(ENHANCED_METAFILE).ok()?.0);
        let mut bytes = vec![0; GetEnhMetaFileBits(drawing, None) as usize];
        let length = GetEnhMetaFileBits(drawing, Some(&mut bytes)) as usize;
        (length > 0 && length == bytes.len()).then_some(bytes)
    }
}

fn text(open: &Open) -> Option<String> {
    let bytes = read(open, UNICODE_TEXT)?;
    let wide: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&wide))
}

/// What was on the clipboard.
struct Saved(Vec<(u32, Vec<u8>)>);

impl Saved {
    /// None if any of it couldn't be put back.
    fn take(open: &Open) -> Option<Self> {
        let all = formats(open)?;
        let mut saved = vec![];
        for format in &all {
            let name = name(*format);
            let bytes = match keep(*format, &name, &all) {
                Keep::Skip => continue,
                Keep::Memory => read(open, *format),
                Keep::Drawing => read_drawing(open),
                Keep::Marker => Some(vec![0]),
                Keep::Cannot => None,
            };
            let Some(bytes) = bytes else {
                eprintln!("The clipboard has something Kandong couldn't put back ({format} {name}), so it isn't used");
                return None;
            };
            saved.push((*format, bytes));
        }
        // With nothing kept of what is there, it would be lost.
        (all.is_empty() || !saved.is_empty()).then_some(Self(saved))
    }

    fn restore(self, _: &Open) -> bool {
        let mut blocks: Vec<(u32, Option<Block>)> =
            self.0.iter().map(|(format, bytes)| (*format, Block::new(*format, bytes))).collect();
        let format = unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
        if !blocks.is_empty() && blocks.iter().all(|(kept, _)| *kept != format) {
            // It is already in the clipboard history once.
            blocks.push((format, Block::new(format, &[0])));
        }
        // All made before anything is removed.
        if blocks.iter().any(|(_, block)| block.is_none()) || unsafe { EmptyClipboard() }.is_err() {
            return false;
        }
        let mut complete = true;
        for (format, block) in blocks {
            complete &= block.is_some_and(|block| block.give(format));
        }
        complete
    }
}

fn key(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, dwExtraInfo: OWN_INPUT, ..Default::default() } },
    }
}

/// Sends Ctrl down, C down, C up, Ctrl up with `send`, which says how many of those it is given went in.
/// Whatever happens, it tries to leave no key down. Returns whether C was pressed.
fn press(keys: &[INPUT; 4], mut send: impl FnMut(&[INPUT]) -> usize) -> bool {
    let sent = send(keys);
    // With only Ctrl down, there is no C to let go of.
    let mut next = match sent {
        0 => 4,
        1 => 3,
        sent => sent,
    };
    for _ in 0..20 {
        if next >= keys.len() {
            return sent >= 2;
        }
        std::thread::sleep(Duration::from_millis(5));
        next += send(&keys[next..]);
    }
    if next < keys.len() {
        eprintln!("Windows wouldn't let Kandong release {}", if next == 2 { "C and Ctrl" } else { "Ctrl" });
    }
    sent >= 2
}

/// False if the app in front can't have got Ctrl+C. `before`: what `presses` was when Kandong began.
fn press_copy(before: usize, send: impl FnMut(&[INPUT]) -> usize) -> bool {
    // After another key the clipboard wouldn't be put back, so nothing may be copied to it.
    if presses() != before {
        return false;
    }
    // With Shift, say, it would be another shortcut.
    let held = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_C];
    if held.into_iter().any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0) {
        return false;
    }
    let down = KEYBD_EVENT_FLAGS(0);
    let keys = [key(VK_LCONTROL, down), key(VK_C, down), key(VK_C, KEYEVENTF_KEYUP), key(VK_LCONTROL, KEYEVENTF_KEYUP)];
    press(&keys, send)
}

/// The number of the clipboard's next state, once an app has finished writing it.
fn next_state(before: u32, wait: Duration) -> Option<u32> {
    let start = Instant::now();
    let mut state = before;
    loop {
        // Apps often write several formats one after another.
        std::thread::sleep(Duration::from_millis(if state == before { 10 } else { 30 }));
        let now = unsafe { GetClipboardSequenceNumber() };
        if now != before && now == state {
            return Some(now);
        }
        state = now;
        if start.elapsed() > wait {
            return None;
        }
    }
}

/// A copy Kandong has asked an app for.
struct Copy {
    saved: Saved,
    /// The clipboard's number until the app copies.
    before: u32,
    process: u32,
    /// What `presses` was: after another key, a copy may be the user's own.
    presses: usize,
}

enum Outcome {
    /// What was copied. The clipboard is as it was.
    Done(Option<String>),
    /// Something else may have been copied, which is left there.
    Unclear,
    NotYet(Copy),
}

impl Copy {
    fn finish(self, wait: Duration) -> Outcome {
        let Some(state) = next_state(self.before, wait) else { return Outcome::NotYet(self) };
        let Some(owner) = Owner::new() else { return Outcome::Unclear };
        // Held until it is put back, so nothing can come between.
        let Some(open) = owner.open() else { return Outcome::Unclear };
        let mut writer = 0;
        if let Ok(window) = unsafe { GetClipboardOwner() } {
            unsafe { GetWindowThreadProcessId(window, Some(&mut writer)) };
        }
        let is_unchanged = unsafe { GetClipboardSequenceNumber() } == state;
        if !is_unchanged || writer != self.process || presses() != self.presses {
            eprintln!("Something else may have been copied, so that is left alone");
            return Outcome::Unclear;
        }
        let text = text(&open);
        if !self.saved.restore(&open) {
            eprintln!("The clipboard couldn't be put back");
        }
        Outcome::Done(text)
    }
}

/// What Ctrl+C in the app in front copies, if that is `process`. The clipboard is put back as it was.
///
/// `is_safe` is asked last thing before the keys are sent: in a terminal Ctrl+C can stop the running
/// program. If anything else writes to the clipboard meanwhile, that is neither read nor replaced.
pub fn copy_selection(process: u32, is_safe: impl Fn() -> bool) -> Option<String> {
    // Cheaper than reading the clipboard for nothing.
    if !is_safe() {
        return None;
    }
    let presses = presses();
    let (saved, before) = {
        let owner = Owner::new()?;
        let open = owner.open()?;
        // Reading can itself change the number, where an app makes its data only when asked.
        (Saved::take(&open)?, unsafe { GetClipboardSequenceNumber() })
    };
    let send = |keys: &[INPUT]| unsafe { SendInput(keys, size_of::<INPUT>() as i32) } as usize;
    if !is_safe() || unsafe { GetClipboardSequenceNumber() } != before || !press_copy(presses, send) {
        return None;
    }
    match (Copy { saved, before, process, presses }).finish(Duration::from_millis(500)) {
        Outcome::Done(text) => text,
        Outcome::Unclear => None,
        // A slow app may still copy: too late to show, but the clipboard is put back. Another tap is a
        // key too, so this never gets in the way of the next Lookup.
        Outcome::NotYet(copy) => {
            std::thread::spawn(move || copy.finish(Duration::from_secs(3)));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_can_be_put_back() {
        assert_eq!(keep(UNICODE_TEXT, "", &[UNICODE_TEXT]), Keep::Memory);
        assert_eq!(keep(0xC123, "HTML Format", &[0xC123]), Keep::Memory);
        assert_eq!(keep(BITMAP, "", &[BITMAP, DIB]), Keep::Skip);
        assert_eq!(keep(ENHANCED_METAFILE, "", &[UNICODE_TEXT, ENHANCED_METAFILE]), Keep::Drawing);
        assert_eq!(keep(METAFILE, "", &[METAFILE, ENHANCED_METAFILE]), Keep::Skip);
    }

    #[test]
    fn leaves_the_clipboard_alone_when_something_would_be_lost() {
        assert_eq!(keep(BITMAP, "", &[BITMAP]), Keep::Cannot);
        assert_eq!(keep(METAFILE, "", &[METAFILE, UNICODE_TEXT]), Keep::Cannot);
        assert_eq!(keep(0x0201, "", &[UNICODE_TEXT, 0x0201]), Keep::Cannot, "an app's private handle");
    }

    /// On the real clipboard: `cargo test -p kandong-windows -- --ignored puts_back`.
    #[test]
    #[ignore = "uses the real clipboard"]
    fn puts_back_what_is_there_now() {
        let owner = Owner::new().unwrap();
        let open = owner.open().unwrap();
        let before = Saved::take(&open).expect("something there can't be kept").0;
        println!("{:?}", before.iter().map(|(format, bytes)| (*format, name(*format), bytes.len())).collect::<Vec<_>>());
        assert!(Saved(before.clone()).restore(&open));
        drop(open);
        drop(owner);
        let owner = Owner::new().unwrap();
        let after = Saved::take(&owner.open().unwrap()).unwrap().0;
        for kept in &before {
            assert!(after.contains(kept), "{} changed", kept.0);
        }
    }

    #[test]
    fn sends_nothing_once_the_user_has_pressed_a_key() {
        let key_since = presses().wrapping_sub(1);
        assert!(!press_copy(key_since, |_| panic!("sent Ctrl+C")));
    }

    #[test]
    fn never_leaves_a_key_down() {
        let down = KEYBD_EVENT_FLAGS(0);
        let keys = [key(VK_LCONTROL, down), key(VK_C, down), key(VK_C, KEYEVENTF_KEYUP), key(VK_LCONTROL, KEYEVENTF_KEYUP)];
        // How many Windows takes each time it is asked, then whether C was pressed.
        for (takes, pressed) in
            [(vec![4], true), (vec![0], false), (vec![1, 0, 1], false), (vec![2, 1, 0, 1], true), (vec![3, 0, 0, 1], true)]
        {
            let (mut held, mut takes) = (vec![], takes.into_iter());
            let result = press(&keys, |keys| {
                let taken = takes.next().expect("asked again with nothing down");
                for input in &keys[..taken] {
                    let key = unsafe { input.Anonymous.ki };
                    if key.dwFlags == down { held.push(key.wVk) } else { held.retain(|held| *held != key.wVk) }
                }
                taken
            });
            assert_eq!((result, held.len(), takes.len()), (pressed, 0, 0));
        }
    }
}
