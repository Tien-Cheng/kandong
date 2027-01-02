//! The text selected in the app in front, and where it is on screen.

use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
};
use windows::core::Interface;

use crate::clipboard;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Automation,
    Copy,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub text: String,
    /// In screen pixels: the selection, or failing that the caret or the pointer.
    pub bounds: RECT,
    /// The window it was in, to go back to.
    pub window: isize,
    pub method: Option<Method>,
}

/// Ctrl+C there can stop a program, so only UI Automation is used: terminals, and windows that may have
/// one inside without saying so.
const TERMINALS: [&str; 11] = [
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "ConsoleWindowClass",
    "PseudoConsoleWindow",
    "mintty",
    "PuTTY",
    "Alacritty",
    "org.wezfurlong.wezterm",
    "kitty",
    "VirtualConsoleClass",
    // JetBrains' apps, which tell UI Automation nothing unless a setting is on.
    "SunAwtFrame",
    // Remote Desktop.
    "TscShellContainerClass",
];

pub struct Reader(IUIAutomation);

impl Reader {
    /// For one thread, which must be able to wait on other apps.
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let automation: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            // An app that has stopped answering mustn't hold up the Lookup.
            if let Ok(automation) = automation.cast::<IUIAutomation2>() {
                _ = automation.SetConnectionTimeout(500);
                _ = automation.SetTransactionTimeout(500);
            }
            Ok(Self(automation))
        }
    }

    /// What is selected in the window the user asked from, or none if they have since left it.
    pub fn read(&self, window: isize) -> Option<Selection> {
        let window = HWND(window as *mut _);
        let process = process(window);
        if !is_in_front(window) || process == std::process::id() {
            return None;
        }
        let fallback = caret(window).unwrap_or_else(pointer);
        let mut focused = unsafe { self.0.GetFocusedElement() }.ok();
        let mut found = focused.as_ref().and_then(|element| self.selected_text(element));
        if !matches!(found, Some((_, Some(_)))) && is_browser(window) {
            // Browsers make their text readable only once asked, so ask again in a moment.
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(40));
                focused = unsafe { self.0.GetFocusedElement() }.ok();
                found = focused.as_ref().and_then(|element| self.selected_text(element)).or(found);
                if matches!(found, Some((_, Some(_)))) {
                    break;
                }
            }
        }
        if !is_in_front(window) {
            return None;
        }
        if let Some((text, bounds)) = found {
            return Some(Selection {
                text,
                bounds: bounds.unwrap_or(fallback),
                window: window.0 as isize,
                method: Some(Method::Automation),
            });
        }
        let target = focused.filter(|element| may_copy(window, process, element));
        // The keys go to whatever has the keyboard by then, which may be a terminal in the same window.
        let is_still_there = || {
            let now = unsafe { self.0.GetFocusedElement() }.ok();
            let is_same = target
                .as_ref()
                .zip(now)
                .is_some_and(|(target, now)| unsafe { self.0.CompareElements(target, &now) }.is_ok_and(|same| same.as_bool()));
            is_same && is_in_front(window)
        };
        let copied = clipboard::copy_selection(process, is_still_there);
        let text = copied.map(|text| text.trim().to_owned()).unwrap_or_default();
        let method = (!text.is_empty()).then_some(Method::Copy);
        Some(Selection { text, bounds: fallback, window: window.0 as isize, method })
    }

    /// The focused element may be a part of the one that has the text, so its parents are asked too.
    fn selected_text(&self, element: &IUIAutomationElement) -> Option<(String, Option<RECT>)> {
        let walker = unsafe { self.0.ControlViewWalker() }.ok()?;
        let mut element = element.clone();
        for _ in 0..5 {
            if let Some(found) = selection_in(&element) {
                return Some(found);
            }
            element = unsafe { walker.GetParentElement(&element) }.ok()?;
        }
        None
    }
}

fn selection_in(element: &IUIAutomationElement) -> Option<(String, Option<RECT>)> {
    unsafe {
        let pattern: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        let (mut text, mut bounds) = (String::new(), None);
        for index in 0..ranges.Length().ok()? {
            let range = ranges.GetElement(index).ok()?;
            text += &String::from_utf16_lossy(&range.GetText(-1).ok()?);
            if let Ok(rectangles) = range.GetBoundingRectangles() {
                bounds = union(bounds, rectangles);
            }
        }
        let text = text.trim().replace("\r\n", "\n").replace('\r', "\n");
        // Objects set in the text (an image, say) are this character.
        let text = text.replace('\u{FFFC}', "");
        (!text.is_empty()).then_some((text, bounds))
    }
}

/// Adds left, top, width, height quadruples to `bounds`.
unsafe fn union(mut bounds: Option<RECT>, rectangles: *mut SAFEARRAY) -> Option<RECT> {
    if rectangles.is_null() {
        return bounds;
    }
    unsafe {
        if let (Ok(low), Ok(high)) = (SafeArrayGetLBound(rectangles, 1), SafeArrayGetUBound(rectangles, 1)) {
            let mut data = std::ptr::null_mut();
            if high >= low && SafeArrayAccessData(rectangles, &mut data).is_ok() {
                let numbers = std::slice::from_raw_parts(data.cast::<f64>(), (high - low + 1) as usize);
                for r in numbers.as_chunks::<4>().0.iter().filter(|r| r.iter().all(|n| n.is_finite()) && r[2] > 0.0 && r[3] > 0.0)
                {
                    let line =
                        RECT { left: r[0] as i32, top: r[1] as i32, right: (r[0] + r[2]) as i32, bottom: (r[1] + r[3]) as i32 };
                    bounds = Some(bounds.map_or(line, |b| RECT {
                        left: b.left.min(line.left),
                        top: b.top.min(line.top),
                        right: b.right.max(line.right),
                        bottom: b.bottom.max(line.bottom),
                    }));
                }
                _ = SafeArrayUnaccessData(rectangles);
            }
        }
        _ = SafeArrayDestroy(rectangles);
    }
    bounds
}

fn class(window: HWND) -> String {
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// Chromium (and so Electron) and Firefox windows.
fn is_browser(window: HWND) -> bool {
    matches!(class(window).as_str(), "Chrome_WidgetWin_1" | "MozillaWindowClass")
}

fn is_in_front(window: HWND) -> bool {
    unsafe { GetForegroundWindow() == window }
}

fn process(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Whether Ctrl+C is sure to copy here. Not knowing counts as no.
fn may_copy(window: HWND, process: u32, focused: &IUIAutomationElement) -> bool {
    let (Ok(inner), Ok(owner)) = (unsafe { focused.CurrentClassName() }, unsafe { focused.CurrentProcessId() }) else {
        return false;
    };
    let inner = String::from_utf16_lossy(&inner);
    // A browser's own process answers for its pages, so another's means the keyboard has moved on.
    (!is_browser(window) || owner as u32 == process) && is_plain(&class(window), &inner)
}

/// By the classes of the window and of what has the keyboard in it.
fn is_plain(window: &str, focused: &str) -> bool {
    // VS Code and other web-based editors have terminals inside them, made with xterm.js. Until such an
    // app has made its text readable, all it says is that its window has the keyboard. Chromium gives UI
    // Automation the text of ordinary pages, so a nameless part of one isn't worth the risk either.
    let unclear = ["Chrome_WidgetWin_1", "Chrome_RenderWidgetHostHWND", "MozillaWindowClass"].contains(&focused)
        || (window == "Chrome_WidgetWin_1" && focused.is_empty());
    !TERMINALS.contains(&window) && !focused.contains("xterm") && !focused.contains("TermControl") && !unclear
}

fn caret(window: HWND) -> Option<RECT> {
    unsafe {
        let thread = GetWindowThreadProcessId(window, None);
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(thread, &mut info).ok()?;
        if info.hwndCaret.is_invalid() {
            return None;
        }
        let (mut start, mut end) =
            (POINT { x: info.rcCaret.left, y: info.rcCaret.top }, POINT { x: info.rcCaret.right, y: info.rcCaret.bottom });
        _ = ClientToScreen(info.hwndCaret, &mut start);
        _ = ClientToScreen(info.hwndCaret, &mut end);
        (end.y > start.y).then_some(RECT { left: start.x, top: start.y, right: end.x, bottom: end.y })
    }
}

fn pointer() -> RECT {
    let mut at = POINT::default();
    _ = unsafe { GetCursorPos(&mut at) };
    RECT { left: at.x, top: at.y - 12, right: at.x, bottom: at.y + 12 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_sends_ctrl_c_where_it_may_stop_a_program() {
        assert!(is_plain("Notepad", "RichEditD2DPT"));
        assert!(is_plain("MozillaWindowClass", ""), "a web page's own elements often have no class");
        assert!(!is_plain("Chrome_WidgetWin_1", ""), "nor does VS Code always name what it has");
        assert!(!is_plain("CASCADIA_HOSTING_WINDOW_CLASS", "TermControl"));
        assert!(!is_plain("Chrome_WidgetWin_1", "xterm-helper-textarea"));
        assert!(!is_plain("Chrome_WidgetWin_1", "Chrome_WidgetWin_1"), "may be a terminal inside it");
        assert!(!is_plain("SunAwtFrame", ""));
    }
}
