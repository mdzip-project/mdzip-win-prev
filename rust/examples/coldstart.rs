//! Times one cold preview, in a fresh native process, for any handler DLL that
//! exports DllGetClassObject (the .NET build's comhost or this crate's DLL):
//!
//!   cargo run --release --example coldstart -- <handler.dll> <file>
//!
//! Prints, in milliseconds from the start: the DLL loaded, DoPreview returned,
//! and the handler logged "WebView2 controller ready" for this process (both
//! builds log it to %TEMP%\mdz-win-prev.log). A host that isn't .NET, so the
//! .NET handler pays for starting its runtime, as it does in prevhost.exe.

use std::ffi::c_void;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, IClassFactory};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::IPreviewHandler;
use windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithFile;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetClientRect, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, w};

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

fn main() -> windows::core::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(dll), Some(file)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: coldstart <handler.dll> <file>");
        std::process::exit(2);
    };
    let file = std::path::absolute(file).unwrap();
    let clsid = if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("mdz")) {
        GUID::from_u128(0xCA7A244F_7A83_4B5E_9D7A_9F13EF5E8B3A)
    } else {
        GUID::from_u128(0x5B4B0C7E_2B53_4E43_9C3E_3F7C1A6D2E91)
    };
    let log = std::env::temp_dir().join("mdz-win-prev.log");
    let log_start = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);

    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let hwnd: HWND = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("coldstart"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            40,
            40,
            1000,
            800,
            None,
            None,
            None,
            None,
        )?
    };
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect)? };

    let start = Instant::now();
    let module = unsafe { LoadLibraryW(&HSTRING::from(dll.as_str()))? };
    let get = unsafe { GetProcAddress(module, PCSTR(c"DllGetClassObject".as_ptr().cast())) }.expect("DllGetClassObject");
    let get: GetClassObject = unsafe { std::mem::transmute(get) };
    let loaded = start.elapsed();

    let mut factory: *mut c_void = std::ptr::null_mut();
    unsafe { get(&clsid, &IClassFactory::IID, &mut factory).ok()? };
    let factory = unsafe { IClassFactory::from_raw(factory) };
    let handler: IPreviewHandler = unsafe { factory.CreateInstance(None)? };
    let init: IInitializeWithFile = handler.cast()?;
    unsafe {
        init.Initialize(&HSTRING::from(file.as_os_str()), 0)?;
        handler.SetWindow(hwnd, &rect)?;
        handler.DoPreview()?;
    }
    let previewed = start.elapsed();

    let needle = format!("pid={} ", std::process::id());
    let mut ready = None;
    while start.elapsed() < Duration::from_secs(30) {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Ok(mut f) = std::fs::File::open(&log) {
            let mut text = String::new();
            // The handler may have started the log over.
            let from = if f.metadata().is_ok_and(|m| m.len() < log_start) { 0 } else { log_start };
            if f.seek(SeekFrom::Start(from)).is_ok() && f.read_to_string(&mut text).is_ok() {
                if text.lines().any(|l| l.contains(&needle) && l.contains("WebView2 controller ready")) {
                    ready = Some(start.elapsed());
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // Let the page draw before closing, so nothing is cut short mid-navigation.
    std::thread::sleep(Duration::from_millis(300));
    unsafe { handler.Unload()? };

    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    match ready {
        Some(ready) => println!(
            "loaded={:.0} doPreview={:.0} controllerReady={:.0}",
            ms(loaded),
            ms(previewed),
            ms(ready)
        ),
        None => println!("loaded={:.0} doPreview={:.0} controllerReady=timeout", ms(loaded), ms(previewed)),
    }
    Ok(())
}
