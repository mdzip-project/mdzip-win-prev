//! The one STA thread, with its own message loop, that every preview panel in
//! this process lives on (`PreviewUiThread.cs`). It starts with the first
//! preview and runs until prevhost.exe exits, so the WebView2 environment (and
//! its browser process) is created once per prevhost and each new preview only
//! needs a new WebView2 controller.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadDescription};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetAwarenessFromDpiAwarenessContext,
    GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, PostMessageW, RegisterClassW,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSW,
};
use windows::core::w;

use crate::log::log;
use crate::module_instance;

type Job = Box<dyn FnOnce() + Send>;

const WM_RUN_JOBS: u32 = WM_APP + 1;

struct Queue {
    /// The message-only window that wakes the thread, as an integer (HWND isn't Send).
    window: usize,
    jobs: Mutex<VecDeque<Job>>,
}

static QUEUE: OnceLock<Queue> = OnceLock::new();
static STARTING: Mutex<()> = Mutex::new(());

/// Queues `job` on the UI thread, starting the thread if it isn't running.
pub fn post(job: impl FnOnce() + Send + 'static) {
    let Some(queue) = ensure_started() else { return };
    if let Ok(mut jobs) = queue.jobs.lock() {
        jobs.push_back(Box::new(job));
    }
    if let Err(e) = unsafe { PostMessageW(Some(HWND(queue.window as _)), WM_RUN_JOBS, WPARAM(0), LPARAM(0)) } {
        log!("PreviewUiThread.Post failed: {e}");
    }
}

fn ensure_started() -> Option<&'static Queue> {
    if let Some(queue) = QUEUE.get() {
        return Some(queue);
    }
    let _guard = STARTING.lock().ok()?;
    if let Some(queue) = QUEUE.get() {
        return Some(queue);
    }
    let (ready, started) = mpsc::channel::<Result<usize, String>>();
    let spawned = std::thread::Builder::new().name("MDZip Preview UI".to_owned()).spawn(move || {
        unsafe {
            let _ = SetThreadDescription(GetCurrentThread(), w!("MDZip Preview UI"));
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        match create_queue_window() {
            Ok(window) => {
                let _ = ready.send(Ok(window));
                log!("Preview UI thread started");
                run_message_loop();
            }
            Err(e) => {
                let _ = ready.send(Err(e.to_string()));
            }
        }
    });
    if let Err(e) = spawned {
        log!("The preview UI thread failed to start: {e}");
        return None;
    }
    match started.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(window)) => {
            let _ = QUEUE.set(Queue { window, jobs: Mutex::new(VecDeque::new()) });
            QUEUE.get()
        }
        Ok(Err(e)) => {
            log!("The preview UI thread failed to start: {e}");
            None
        }
        Err(_) => {
            log!("Timed out starting the preview UI thread.");
            None
        }
    }
}

fn create_queue_window() -> windows::core::Result<usize> {
    let instance = module_instance();
    let class = w!("MDZipPreviewUiQueue");
    let wc = WNDCLASSW { lpfnWndProc: Some(queue_proc), hInstance: instance, lpszClassName: class, ..Default::default() };
    unsafe { RegisterClassW(&wc) };
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        )
    }?;
    Ok(hwnd.0 as usize)
}

fn run_message_loop() {
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn queue_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_RUN_JOBS {
        if let Some(queue) = QUEUE.get() {
            // One at a time, the lock released while each runs: a job may post more.
            loop {
                let job = queue.jobs.lock().ok().and_then(|mut jobs| jobs.pop_front());
                match job {
                    Some(job) => job(),
                    None => break,
                }
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// ---------------------------------------------------------------------------
// DPI
// ---------------------------------------------------------------------------

/// The DPI awareness of `hwnd`: 0 unaware, 1 system, 2 per-monitor.
pub fn dpi_awareness_of(hwnd: HWND) -> i32 {
    unsafe { GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd)) }.0
}

fn context_of(hwnd: HWND) -> DPI_AWARENESS_CONTEXT {
    let context = if hwnd.is_invalid() { DPI_AWARENESS_CONTEXT::default() } else { unsafe { GetWindowDpiAwarenessContext(hwnd) } };
    if context.is_invalid() { DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 } else { context }
}

/// Runs `f` with this thread in `hwnd`'s DPI awareness, so sizes read or set
/// on it are the window's own pixels.
pub fn in_dpi_context_of<R>(hwnd: HWND, f: impl FnOnce() -> R) -> R {
    let previous = unsafe { SetThreadDpiAwarenessContext(context_of(hwnd)) };
    let result = f();
    if !previous.is_invalid() {
        unsafe { SetThreadDpiAwarenessContext(previous) };
    }
    result
}

/// Call on the UI thread before creating a preview panel: makes the windows
/// this thread creates from now on as DPI aware as `parent`.
///
/// prevhost.exe declares no DPI awareness and a running process can't take one
/// on, so left alone the thread is DPI-unaware. Explorer's pane is per-monitor
/// aware; plain per-monitor awareness fixes Explorer but breaks hosts that
/// aren't (Windows won't parent a window under one of a different awareness),
/// so the panel takes its parent's.
pub fn match_dpi_awareness(parent: HWND) {
    let context = context_of(parent);
    if unsafe { SetThreadDpiAwarenessContext(context) }.is_invalid() {
        log!("Could not set the preview panel's DPI awareness");
    } else {
        log!(
            "Preview panel DPI awareness={} (0 unaware, 1 system, 2 per-monitor)",
            unsafe { GetAwarenessFromDpiAwarenessContext(context) }.0
        );
    }
}
