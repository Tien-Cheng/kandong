//! The panel's window: no title bar, above other windows, beside the selection, and the keyboard.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT, SendInput};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, HWND_TOPMOST, IsIconic, IsWindow, SW_HIDE, SW_SHOWNA,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_NCDESTROY, WS_CAPTION, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME,
};

use crate::trigger::OWN_INPUT;

/// Where the window first appears, until `strip` and `place`: Reactor shows it before handing it over.
pub const OFF_SCREEN: i32 = -32_000;

const MARGIN: f64 = 8.0;
const GAP: f64 = 10.0;

pub enum Event {
    /// Another window took the keyboard.
    Left,
    /// Alt+F4, say. The window itself stays.
    Close,
}

/// Takes off the title bar and keeps it out of the taskbar and Alt+Tab.
/// False if the window can't say when it is left or closed, which would leave it stuck on the screen.
pub fn strip(window: HWND, tell: impl Fn(Event) + 'static) -> bool {
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let frame = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
        SetWindowLongPtrW(window, GWL_STYLE, ((style & !frame.0) | WS_POPUP.0) as isize);
        let extended = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(window, GWL_EXSTYLE, (extended | WS_EX_TOOLWINDOW.0) as isize);
        let corners = DWMWCP_ROUND;
        _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corners).cast(),
            size_of_val(&corners) as u32,
        );
        let tell: *mut Tell = Box::into_raw(Box::new(Box::new(tell)));
        let listens = SetWindowSubclass(window, Some(subclass), 1, tell as usize).as_bool();
        if !listens {
            drop(Box::from_raw(tell));
        }
        listens
    }
}

type Tell = Box<dyn Fn(Event)>;

unsafe extern "system" fn subclass(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, tell: usize) -> LRESULT {
    let tell = tell as *mut Tell;
    unsafe {
        match message {
            WM_ACTIVATE if w.0 as u32 & 0xFFFF == WA_INACTIVE => (*tell)(Event::Left),
            WM_CLOSE => {
                (*tell)(Event::Close);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                _ = RemoveWindowSubclass(window, Some(subclass), 1);
                drop(Box::from_raw(tell));
            }
            _ => {}
        }
        DefSubclassProc(window, message, w, l)
    }
}

/// A monitor's usable area in pixels, and its scale.
fn monitor(at: POINT) -> (RECT, f64) {
    unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        _ = GetMonitorInfoW(monitor, &mut info);
        let (mut x, mut y) = (96, 96);
        _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (info.rcWork, f64::from(x) / 96.0)
    }
}

/// The tallest the panel may be beside `anchor`: 70% of the screen.
pub fn tallest(anchor: RECT) -> f64 {
    let (area, scale) = monitor(POINT { x: anchor.left, y: anchor.bottom });
    f64::from(area.bottom - area.top) * 0.7 / scale
}

/// Below the selection, or above it where there isn't room. Sizes are in DIPs.
pub fn place(window: HWND, anchor: RECT, width: f64, height: f64) {
    let (area, scale) = monitor(POINT { x: anchor.left, y: anchor.bottom });
    let frame = beside(anchor, area, scale, width, height);
    unsafe {
        let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
        // Twice: crossing to a monitor of another scale makes Windows resize it on the way.
        for _ in 0..2 {
            _ = SetWindowPos(window, Some(HWND_TOPMOST), frame.left, frame.top, w, h, SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }
}

fn beside(anchor: RECT, area: RECT, scale: f64, width: f64, height: f64) -> RECT {
    let px = |dips: f64| (dips * scale).round() as i32;
    let (margin, gap) = (px(MARGIN), px(GAP));
    let w = px(width).min(area.right - area.left - margin * 2).max(1);
    let h = px(height).min(area.bottom - area.top - margin * 2).max(1);
    let left = anchor.left.min(area.right - w - margin).max(area.left + margin);
    let (below, above) = (anchor.bottom + gap, anchor.top - gap - h);
    let top = if below + h + margin <= area.bottom {
        below
    } else if above >= area.top + margin {
        above
    } else {
        area.bottom - margin - h
    };
    RECT { left, top, right: left + w, bottom: top + h }
}

pub fn show(window: HWND) {
    _ = unsafe { ShowWindow(window, SW_SHOWNA) };
}

/// Closing only hides the panel: WinUI holds on to a little of every window it destroys.
pub fn hide(window: HWND) {
    _ = unsafe { ShowWindow(window, SW_HIDE) };
}

pub fn has_keyboard(window: HWND) -> bool {
    unsafe { GetForegroundWindow() == window }
}

/// Whether the user is still where they asked for the Lookup. 0 is nowhere in particular.
pub fn still_at(asked_from: isize, panel: HWND) -> bool {
    let front = unsafe { GetForegroundWindow() };
    asked_from == 0 || front.0 as isize == asked_from || front == panel
}

/// Gives the panel the keyboard. Windows lets only the app that had the last input do that, so Kandong
/// first sends an empty mouse move of its own.
pub fn focus(window: HWND) -> bool {
    unsafe {
        let nothing =
            INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwExtraInfo: OWN_INPUT, ..Default::default() } } };
        SendInput(&[nothing], size_of::<INPUT>() as i32);
        _ = SetForegroundWindow(window);
    }
    has_keyboard(window)
}

/// Gives the keyboard back to the window the text was in.
pub fn give_back(window: isize) {
    let window = HWND(window as *mut _);
    unsafe {
        if IsWindow(Some(window)).as_bool() {
            if IsIconic(window).as_bool() {
                _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
            _ = SetForegroundWindow(window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn sits_below_the_selection_or_above_it() {
        assert_eq!(beside(rect(100, 100, 300, 120), SCREEN, 1.0, 480.0, 300.0), rect(100, 130, 580, 430));
        assert_eq!(beside(rect(100, 900, 300, 920), SCREEN, 1.0, 480.0, 300.0), rect(100, 590, 580, 890));
    }

    #[test]
    fn stays_on_the_screen() {
        assert_eq!(beside(rect(1900, 100, 1910, 120), SCREEN, 1.0, 480.0, 300.0).right, 1912);
        let left_screen = rect(-1080, -209, 0, 1711);
        assert_eq!(beside(rect(-1080, 0, -900, 20), left_screen, 1.0, 480.0, 300.0).left, -1072);
        let tall = beside(rect(0, 500, 10, 520), SCREEN, 2.0, 480.0, 5000.0);
        assert_eq!((tall.top, tall.bottom), (16, 1024));
    }
}
