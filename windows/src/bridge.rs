//! Messages to the interface from other threads. Reactor's application sender stays on its own thread,
//! so an invisible window there passes them on.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_MESSAGE, PostMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSW,
};
use windows::core::w;

use crate::Message;

static WAITING: Mutex<VecDeque<Message>> = Mutex::new(VecDeque::new());
static WINDOW: AtomicIsize = AtomicIsize::new(0);

type Deliver = Box<dyn Fn(Message)>;

thread_local! {
    static DELIVER: RefCell<Option<Deliver>> = const { RefCell::new(None) };
}

/// Call once, on the interface's thread; `deliver` runs there.
pub fn open(deliver: impl Fn(Message) + 'static) {
    DELIVER.set(Some(Box::new(deliver)));
    let class = WNDCLASSW { lpfnWndProc: Some(receive), lpszClassName: w!("KandongBridge"), ..Default::default() };
    unsafe {
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        );
        WINDOW.store(window.expect("a message window").0 as isize, Ordering::Release);
    }
}

/// From any thread.
pub fn send(message: Message) {
    let window = HWND(WINDOW.load(Ordering::Acquire) as *mut _);
    WAITING.lock().unwrap().push_back(message);
    _ = unsafe { PostMessageW(Some(window), WM_APP, WPARAM(0), LPARAM(0)) };
}

unsafe extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_APP {
        loop {
            let next = WAITING.lock().unwrap().pop_front();
            let Some(next) = next else { break };
            DELIVER.with_borrow(|deliver| {
                if let Some(deliver) = deliver {
                    deliver(next);
                }
            });
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}
