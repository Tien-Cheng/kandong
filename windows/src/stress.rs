//! `kandong --stress 500`: opens and closes the panel that many times, without the keyboard, and prints
//! what it holds on to.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessHandleCount};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};
use windows::core::w;

use crate::panel::Lookup;
use crate::selection::{Method, Selection};
use crate::{Message, bridge};

pub fn requested() -> Option<usize> {
    let mut arguments = std::env::args().skip_while(|a| a != "--stress");
    arguments.next()?;
    arguments.next()?.parse().ok()
}

/// The panel, while it can be seen.
fn panel() -> Option<HWND> {
    let mut window = None;
    loop {
        window = Some(unsafe { FindWindowExW(None, window, None, w!("Kandong")) }.ok().filter(|w| !w.is_invalid())?);
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window?, Some(&mut process)) };
        if process == unsafe { GetCurrentProcessId() } && unsafe { IsWindowVisible(window?) }.as_bool() {
            return window;
        }
    }
}

fn holding() -> (usize, u32) {
    let (mut memory, mut handles) = (PROCESS_MEMORY_COUNTERS_EX::default(), 0);
    let size = size_of_val(&memory) as u32;
    unsafe {
        _ = GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>(), size);
        _ = GetProcessHandleCount(GetCurrentProcess(), &mut handles);
    }
    (memory.PrivateUsage / 1024, handles)
}

pub fn start(times: usize) {
    std::thread::spawn(move || {
        let analyzer = crate::analyzer().expect("Data/");
        let texts = [
            "上次的钱我还没还你，@Lily 你别着急。",
            "这一行字写错了，请重写一遍。",
            "新能源汽车今年的销量又创下了新的纪录，比去年同期增长了32%。",
        ];
        let start = Instant::now();
        for id in 1..=times {
            let text = texts[id % texts.len()].to_owned();
            let bounds = RECT { left: 200, top: 200, right: 400, bottom: 220 };
            let selection = Selection { text, bounds, window: 0, method: Some(Method::Automation) };
            let analysis = analyzer.analyze(&selection.text);
            bridge::send(Message::LookedUp(Arc::new(Lookup { id: id as u64, selection, analysis })));
            let window = (0..200).find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                panel()
            });
            let Some(window) = window else { return finish(format!("Open {id} never showed")) };
            std::thread::sleep(Duration::from_millis(120));
            _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            if !(0..300).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                panel().is_none()
            }) {
                return finish(format!("Close {id} never finished"));
            }
            if id == 1 || id % 50 == 0 {
                let (kilobytes, handles) = holding();
                println!("{id}: {} MB, {handles} handles, {:.0} s", kilobytes / 1024, start.elapsed().as_secs_f64());
            }
        }
        finish(format!("{times} opens and closes"));
    });
}

fn finish(result: String) {
    println!("{result}");
    bridge::send(Message::Quit);
}
