//! Tapping right Ctrl, anywhere in Windows.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MBUTTON, VK_RBUTTON, VK_RCONTROL, VK_RMENU,
    VK_RSHIFT, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_MOUSEMOVE, WM_SYSKEYDOWN,
};

/// Marks the keys Kandong itself sends, so they don't count as the user's.
pub const OWN_INPUT: usize = 0x4B_41_4E_44;

/// Held longer than this, it's Ctrl for a shortcut or a mouse wheel.
const LONGEST_TAP: Duration = Duration::from_millis(400);

/// Recognises a tap: down and up again, with nothing else pressed between.
#[derive(Default)]
struct Tap {
    down: Option<Instant>,
}

impl Tap {
    /// True when this key completes a tap. `alone`: no other key or mouse button is held.
    fn key(&mut self, is_trigger: bool, is_down: bool, alone: bool, now: Instant) -> bool {
        match (is_trigger, is_down) {
            // Holding a key repeats its "down"; only the first counts.
            (true, true) if self.down.is_none() && alone => self.down = Some(now),
            (true, true) => {}
            (true, false) => return self.down.take().is_some_and(|down| alone && now - down <= LONGEST_TAP),
            // Anything else pressed while it is down makes it a shortcut, however short.
            (false, true) => self.spoil(now),
            (false, false) => {}
        }
        false
    }

    /// Something else happened while it was down, so letting go of it won't be a tap.
    fn spoil(&mut self, now: Instant) {
        if self.down.is_some() {
            self.down = Some(now - LONGEST_TAP * 2);
        }
    }
}

/// How many keys the user has pressed, which tells whether they did anything while Kandong was busy.
static PRESSES: AtomicUsize = AtomicUsize::new(0);

pub fn presses() -> usize {
    PRESSES.load(Ordering::Relaxed)
}

static TAPPED: OnceLock<Mutex<(Tap, Sender<isize>)>> = OnceLock::new();

/// Sends the window in front on every tap. Windows drops a keyboard hook that is slow to answer, so this has a thread of
/// its own and does nothing but notice taps.
pub fn watch(tapped: Sender<isize>) {
    assert!(TAPPED.set(Mutex::new((Tap::default(), tapped))).is_ok(), "watching already");
    std::thread::spawn(|| unsafe {
        if let Err(error) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0) {
            eprintln!("Right Ctrl won't work: {error}");
            return;
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {}
    });
}

fn anything_held() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_LCONTROL, VK_LSHIFT, VK_RSHIFT, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
}

unsafe extern "system" fn keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        if key.dwExtraInfo != OWN_INPUT {
            let is_trigger = key.vkCode == u32::from(VK_RCONTROL.0);
            let is_down = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            if is_down {
                PRESSES.fetch_add(1, Ordering::Relaxed);
            }
            // Unless the mouse can be watched, Ctrl+wheel would pass for a tap.
            let alone = !is_trigger || (watch_mouse(is_down) && !anything_held());
            if let Some(state) = TAPPED.get()
                && let Ok(mut state) = state.lock()
                && state.0.key(is_trigger, is_down, alone, Instant::now())
            {
                _ = state.1.send(unsafe { GetForegroundWindow() }.0 as isize);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

/// Only while right Ctrl is down, as every movement of the mouse would otherwise pass through here.
/// False if it can't be watched.
fn watch_mouse(watch: bool) -> bool {
    thread_local!(static HOOK: Cell<Option<HHOOK>> = const { Cell::new(None) });
    match (watch, HOOK.get()) {
        (true, None) => HOOK.set(unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), None, 0) }.ok()),
        (false, Some(hook)) => {
            _ = unsafe { UnhookWindowsHookEx(hook) };
            HOOK.set(None);
        }
        _ => {}
    }
    !watch || HOOK.get().is_some()
}

/// Ctrl+click and Ctrl+wheel, which may be over before Ctrl is let go.
unsafe extern "system" fn mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0
        && message.0 as u32 != WM_MOUSEMOVE
        && let Some(state) = TAPPED.get()
        && let Ok(mut state) = state.lock()
    {
        state.0.spoil(Instant::now());
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(events: &[(bool, bool, bool, u64)]) -> usize {
        let (mut tap, start) = (Tap::default(), Instant::now());
        events
            .iter()
            .filter(|(trigger, down, alone, at)| tap.key(*trigger, *down, *alone, start + Duration::from_millis(*at)))
            .count()
    }

    #[test]
    fn a_tap_is_right_ctrl_alone_and_short() {
        assert_eq!(run(&[(true, true, true, 0), (true, false, true, 80)]), 1);
        assert_eq!(run(&[(true, true, true, 0), (true, true, true, 300), (true, false, true, 900)]), 0, "held");
        assert_eq!(
            run(&[(true, true, true, 0), (false, true, true, 50), (false, false, true, 90), (true, false, true, 120)]),
            0,
            "Ctrl+C"
        );
        assert_eq!(run(&[(true, true, false, 0), (true, false, true, 80)]), 0, "another modifier held");
        assert_eq!(run(&[(true, true, true, 0), (true, false, false, 80)]), 0, "Ctrl+click");
    }

    #[test]
    fn a_click_or_the_wheel_while_it_is_down_makes_it_no_tap() {
        let (mut tap, start) = (Tap::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        tap.key(true, true, true, at(0));
        tap.spoil(at(50));
        assert!(!tap.key(true, false, true, at(120)));
        tap.spoil(at(150));
        tap.key(true, true, true, at(200));
        assert!(tap.key(true, false, true, at(260)), "the next one is a tap again");
    }

    #[test]
    fn typing_before_it_doesnt_matter() {
        assert_eq!(
            run(&[(false, true, true, 0), (false, false, true, 50), (true, true, true, 1000), (true, false, true, 1080)]),
            1
        );
        assert_eq!(run(&[(true, true, true, 0), (true, false, true, 80), (true, true, true, 200), (true, false, true, 280)]), 2);
    }
}
