//! The WebView2 environments shared by every preview in this process
//! (`WebViewHost.cs`). UI thread only.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Environment, ICoreWebView2Environment5, ICoreWebView2EnvironmentOptions,
};
use webview2_com::{BrowserProcessExitedEventHandler, CoreWebView2EnvironmentOptions, CreateCoreWebView2EnvironmentCompletedHandler};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};
use windows::core::{Interface, w};

use crate::loader;
use crate::log::log;

type Waiter = Box<dyn FnOnce(windows::core::Result<ICoreWebView2Environment>)>;

enum Entry {
    Pending(Rc<RefCell<Vec<Waiter>>>),
    Ready(ICoreWebView2Environment),
}

thread_local! {
    static ENVIRONMENTS: RefCell<HashMap<i32, Entry>> = RefCell::new(HashMap::new());
    static RUNTIME: RefCell<Option<loader::Runtime>> = const { RefCell::new(None) };
}

/// The installed WebView2 runtime's version, or `None` if there is none.
pub fn runtime_version() -> Option<String> {
    let runtime = loader::find_runtime();
    let version = runtime.as_ref().map(|r| r.version.clone());
    RUNTIME.with(|r| *r.borrow_mut() = runtime);
    version
}

/// WebView2's profiles and caches, under the user's LocalAppData. Never next to
/// the DLL: that is Program Files, or a read-only MSIX package folder.
pub fn user_data_folder() -> String {
    let local = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, None) }
        .ok()
        .map(|p| {
            let s = unsafe { p.to_string() }.unwrap_or_default();
            unsafe { CoTaskMemFree(Some(p.0 as _)) };
            s
        })
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("LOCALAPPDATA").ok())
        .unwrap_or_default();
    format!(r"{local}\MDZip\PreviewHandler\WebView2")
}

/// One user data folder per DPI awareness. Hosts in different processes share
/// a folder's browser process, and WebView2 refuses a controller (0x8007139F,
/// invalid state) to a host whose DPI awareness differs from the ones already
/// using it.
fn user_data_folder_for(dpi_awareness: i32) -> String {
    let leaf = match dpi_awareness {
        0 => "Unaware",
        1 => "System",
        _ => "PerMonitor",
    };
    format!(r"{}\{leaf}", user_data_folder())
}

/// Calls `then` with the environment for windows of `dpi_awareness` (0
/// unaware, 1 system, 2 per-monitor), creating it on first use. `then` may run
/// before this returns.
pub fn get_environment(dpi_awareness: i32, then: Waiter) {
    let ready = ENVIRONMENTS.with(|map| match map.borrow().get(&dpi_awareness) {
        Some(Entry::Ready(env)) => Some(env.clone()),
        _ => None,
    });
    if let Some(env) = ready {
        then(Ok(env));
        return;
    }
    let start = ENVIRONMENTS.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(Entry::Pending(waiters)) = map.get(&dpi_awareness) {
            waiters.borrow_mut().push(then);
            return None;
        }
        let waiters = Rc::new(RefCell::new(vec![then]));
        map.insert(dpi_awareness, Entry::Pending(waiters.clone()));
        Some(waiters)
    });
    if let Some(waiters) = start {
        create(dpi_awareness, waiters);
    }
}

fn create(dpi_awareness: i32, waiters: Rc<RefCell<Vec<Waiter>>>) {
    let folder = user_data_folder_for(dpi_awareness);
    log!("WebView2 environment: creating, DPI awareness={dpi_awareness}");

    let finish = {
        let waiters = waiters.clone();
        move |result: windows::core::Result<ICoreWebView2Environment>| {
            ENVIRONMENTS.with(|map| {
                let mut map = map.borrow_mut();
                // Only if it is still this attempt (not reset meanwhile).
                if matches!(map.get(&dpi_awareness), Some(Entry::Pending(w)) if Rc::ptr_eq(w, &waiters)) {
                    match &result {
                        Ok(env) => {
                            map.insert(dpi_awareness, Entry::Ready(env.clone()));
                        }
                        Err(_) => {
                            map.remove(&dpi_awareness); // try again with the next preview
                        }
                    }
                }
            });
            let pending: Vec<Waiter> = waiters.borrow_mut().drain(..).collect();
            for waiter in pending {
                waiter(result.clone());
            }
        }
    };

    let Some(runtime) = RUNTIME.with(|r| r.borrow().clone()).or_else(loader::find_runtime) else {
        finish(Err(windows::core::Error::new(E_FAIL, "The WebView2 runtime was not found.")));
        return;
    };

    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        // Belt and braces for the request filter: no host name resolves, so
        // nothing on the network is reachable.
        options.set_additional_browser_arguments("--host-resolver-rules=\"MAP * ~NOTFOUND\"".to_owned());
        options.set_allow_single_sign_on_using_os_primary_account(false);
        options.set_are_browser_extensions_enabled(false);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();

    let finish = Rc::new(RefCell::new(Some(finish)));
    let on_done = finish.clone();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
        let Some(finish) = on_done.borrow_mut().take() else { return Ok(()) };
        match (result, env) {
            (Ok(()), Some(env)) => {
                log!("WebView2 environment: ready, version={}", runtime_version_of(&env));
                watch_browser_process(&env, dpi_awareness);
                finish(Ok(env));
            }
            (Err(e), _) => {
                log!("WebView2 environment: failed {e}");
                finish(Err(e));
            }
            (Ok(()), None) => finish(Err(windows::core::Error::new(E_FAIL, "No WebView2 environment."))),
        }
        Ok(())
    }));
    if let Err(e) = loader::create_environment(&runtime, &folder, &options, &handler) {
        log!("WebView2 environment: failed {e}");
        if let Some(finish) = finish.borrow_mut().take() {
            finish(Err(e));
        }
    }
}

fn runtime_version_of(env: &ICoreWebView2Environment) -> String {
    let mut version = windows::core::PWSTR::null();
    if unsafe { env.BrowserVersionString(&mut version) }.is_ok() {
        webview2_com::take_pwstr(version)
    } else {
        String::new()
    }
}

fn watch_browser_process(env: &ICoreWebView2Environment, dpi_awareness: i32) {
    let Ok(env5) = env.cast::<ICoreWebView2Environment5>() else { return };
    let handler = BrowserProcessExitedEventHandler::create(Box::new(move |sender, args| {
        let mut kind = Default::default();
        if let Some(args) = args {
            let _ = unsafe { args.BrowserProcessExitKind(&mut kind) };
        }
        log!("WebView2 browser process exited kind={}", kind.0);
        ENVIRONMENTS.with(|map| {
            let mut map = map.borrow_mut();
            let same = matches!((map.get(&dpi_awareness), &sender), (Some(Entry::Ready(env)), Some(sender))
                if env.cast::<windows::core::IUnknown>().ok() == sender.cast::<windows::core::IUnknown>().ok());
            if same {
                map.remove(&dpi_awareness);
            }
        });
        Ok(())
    }));
    let mut token = 0i64;
    let _ = unsafe { env5.add_BrowserProcessExited(&handler, &mut token) };
}

/// Forgets the environments, after a browser process failed.
pub fn reset() {
    ENVIRONMENTS.with(|map| map.borrow_mut().clear());
}

/// Whether Windows apps are set to the dark theme.
pub fn system_uses_dark_theme() -> bool {
    let mut value = 1u32;
    let mut size = 4u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && value == 0
}
