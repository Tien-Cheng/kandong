//! Copying a selection without the user losing what they had copied.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_C, VK_LCONTROL,
};
use windows::core::w;

use crate::trigger::OWN_INPUT;

const UNICODE_TEXT: u32 = 13;

struct Open;

impl Open {
    /// Another app may have the clipboard open for a moment.
    fn new() -> Option<Self> {
        for _ in 0..20 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Self);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        _ = unsafe { CloseClipboard() };
    }
}

/// Everything on the clipboard that is plain memory. Windows makes the rest (a bitmap's handle, say)
/// again from these.
struct Saved(Vec<(u32, Vec<u8>)>);

fn is_memory(format: u32) -> bool {
    // Bitmap, metafiles, palette, owner-drawn and the private and GDI ranges hold handles.
    if matches!(format, 2 | 3 | 9 | 14 | 0x80..=0x8E | 0x200..=0x3FF) {
        return false;
    }
    let mut name = [0u16; 64];
    let length = unsafe { GetClipboardFormatNameW(format, &mut name) }.max(0) as usize;
    !matches!(String::from_utf16_lossy(&name[..length]).as_str(), "DataObject" | "Ole Private Data")
}

fn read(format: u32) -> Option<Vec<u8>> {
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

/// Call with the clipboard open.
fn write(format: u32, bytes: &[u8]) {
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return };
        let data = GlobalLock(memory);
        if !data.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
            _ = GlobalUnlock(memory);
            if SetClipboardData(format, Some(HANDLE(memory.0))).is_ok() {
                return; // The clipboard owns it now.
            }
        }
        _ = GlobalFree(Some(memory));
    }
}

impl Saved {
    fn take() -> Option<Self> {
        let _open = Open::new()?;
        let mut saved = vec![];
        let mut format = 0;
        loop {
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return Some(Self(saved));
            }
            if is_memory(format)
                && let Some(bytes) = read(format)
            {
                saved.push((format, bytes));
            }
        }
    }

    fn restore(self) {
        let Some(_open) = Open::new() else { return };
        if unsafe { EmptyClipboard() }.is_err() {
            return;
        }
        for (format, bytes) in &self.0 {
            write(*format, bytes);
        }
        if !self.0.is_empty() {
            // It is already in the clipboard history once.
            write(unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) }, &[0]);
        }
    }
}

pub fn text() -> Option<String> {
    let _open = Open::new()?;
    if unsafe { IsClipboardFormatAvailable(UNICODE_TEXT) }.is_err() {
        return None;
    }
    let bytes = read(UNICODE_TEXT)?;
    let wide: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&wide))
}

fn key(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, dwExtraInfo: OWN_INPUT, ..Default::default() } },
    }
}

/// What Ctrl+C in the app in front copies. The clipboard is put back as it was.
///
/// Never call this with a terminal in front: there Ctrl+C can stop the running program.
pub fn copy_selection() -> Option<String> {
    // Without a copy to put back, don't touch it.
    let saved = Saved::take()?;
    let before = unsafe { GetClipboardSequenceNumber() };
    let down = KEYBD_EVENT_FLAGS(0);
    let keys = [key(VK_LCONTROL, down), key(VK_C, down), key(VK_C, KEYEVENTF_KEYUP), key(VK_LCONTROL, KEYEVENTF_KEYUP)];
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
    let start = Instant::now();
    while unsafe { GetClipboardSequenceNumber() } == before {
        if start.elapsed() > Duration::from_millis(500) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Apps often write several formats one after another.
    std::thread::sleep(Duration::from_millis(30));
    let text = text();
    saved.restore();
    text
}
