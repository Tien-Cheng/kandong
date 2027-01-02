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

/// Terminals: Ctrl+C there can stop a program, so only UI Automation is used.
const TERMINALS: [&str; 9] = [
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "ConsoleWindowClass",
    "PseudoConsoleWindow",
    "mintty",
    "PuTTY",
    "Alacritty",
    "org.wezfurlong.wezterm",
    "kitty",
    "VirtualConsoleClass",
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

    pub fn read(&self) -> Selection {
        let window = unsafe { GetForegroundWindow() };
        let fallback = caret(window).unwrap_or_else(pointer);
        let focused = unsafe { self.0.GetFocusedElement() }.ok();
        let mut found = focused.as_ref().and_then(|element| self.selected_text(element));
        if !matches!(found, Some((_, Some(_)))) && is_browser(window) {
            // Browsers make their text readable only once asked, so ask again in a moment.
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(40));
                let again = unsafe { self.0.GetFocusedElement() }.ok().and_then(|element| self.selected_text(&element));
                found = again.or(found);
                if matches!(found, Some((_, Some(_)))) {
                    break;
                }
            }
        }
        if let Some((text, bounds)) = found {
            return Selection {
                text,
                bounds: bounds.unwrap_or(fallback),
                window: window.0 as isize,
                method: Some(Method::Automation),
            };
        }
        let copied = if is_terminal(window, focused.as_ref()) { None } else { clipboard::copy_selection() };
        let text = copied.map(|text| text.trim().to_owned()).unwrap_or_default();
        let method = (!text.is_empty()).then_some(Method::Copy);
        Selection { text, bounds: fallback, window: window.0 as isize, method }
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

fn is_terminal(window: HWND, focused: Option<&IUIAutomationElement>) -> bool {
    // VS Code and other web-based editors have terminals inside them, made with xterm.js.
    let inner = focused
        .and_then(|element| unsafe { element.CurrentClassName() }.ok())
        .map(|name| String::from_utf16_lossy(&name))
        .unwrap_or_default();
    TERMINALS.contains(&class(window).as_str()) || inner.contains("xterm") || inner.contains("TermControl")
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
