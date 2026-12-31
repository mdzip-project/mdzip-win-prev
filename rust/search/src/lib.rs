//! The Windows Search filter for `.mdz`: `IFilter`, given the file as a stream
//! (`IPersistStream`). With it, a content search in File Explorer finds an
//! archive by the words in any of its documents.
//!
//! It's a DLL of its own, apart from the previews: Windows loads it into
//! SearchFilterHost.exe, a process with few rights and little memory that has
//! no use for a web view. The archive is read in memory and nothing is
//! written to disk. One document at a time is unpacked.

#![cfg(windows)]

#[path = "../../src/archive_stream.rs"]
mod archive_stream;
mod filter;
#[cfg(test)]
#[path = "../../src/test_zip.rs"]
mod test_zip;
mod text;

use std::ffi::c_void;

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, S_FALSE};
use windows::Win32::System::Com::IClassFactory;
use windows::core::{GUID, HRESULT, Interface};

/// COM's entry point: the class factory for the filter.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    unsafe { *ppv = std::ptr::null_mut() };
    if unsafe { *rclsid } != filter::FILTER_CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = filter::Factory.into();
    unsafe { factory.query(riid, ppv) }
}

/// Never: Windows ends the process that has it loaded when it's done with it.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
