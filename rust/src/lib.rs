//! MDZip's File Explorer previews and thumbnails as one native DLL. The
//! preview handler is a port of the C# one in `src/mdz.WinPrev` that needs no
//! .NET runtime, and registers as the same two COM classes; the `.mdz`
//! thumbnail provider is a third (see `scripts/install.ps1 -Rust`).

#![cfg(windows)]

mod archive_check;
mod archive_stream;
mod content;
mod handler;
mod html;
mod loader;
mod log;
mod media_types;
mod navigation;
mod panel;
mod studio;
mod svg_check;
mod thumbnail;
mod thumbnail_draw;
mod ui_thread;
mod webview_host;

use std::ffi::c_void;

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, HINSTANCE, HMODULE, S_FALSE};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
};
use windows::Win32::System::Com::IClassFactory;
use windows::core::{GUID, HRESULT, Interface, PCWSTR};

/// This DLL's module handle, for its window classes.
pub(crate) fn module_instance() -> HINSTANCE {
    let mut module = HMODULE::default();
    let _ = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(module_instance as *const u16),
            &mut module,
        )
    };
    module.into()
}

/// COM's entry point: the class factory for one of the two preview handlers,
/// or for the thumbnail provider.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = std::ptr::null_mut() };
    let clsid = unsafe { &*rclsid };
    let factory: IClassFactory = if *clsid == thumbnail::THUMBNAIL_CLSID {
        thumbnail::Factory.into()
    } else if let Some(kind) = handler::Kind::from_clsid(clsid) {
        handler::Factory(kind).into()
    } else {
        return CLASS_E_CLASSNOTAVAILABLE;
    };
    unsafe { factory.query(riid, ppv) }
}

/// Never: the UI thread, once started, runs code from this DLL until the
/// process exits (as the .NET handler's runtime stays loaded).
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
