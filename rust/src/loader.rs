//! Finds the installed WebView2 runtime and starts an environment from it: the
//! part of Microsoft's WebView2Loader this handler uses, in Rust.
//!
//! Microsoft's loader is a C++ library (DLL, or a static library that needs
//! the MSVC C runtime); doing its two steps here keeps the handler one DLL on
//! any toolchain. The steps follow the open-source loaders that do the same
//! (jchv's OpenWebView2Loader, Wails' go-webview2): the runtime's folder is the
//! `EBWebView` value under EdgeUpdate's `ClientState\{channel}` key, and the
//! environment comes from `CreateWebViewEnvironmentWithOptionsInternal` in that
//! runtime's `EmbeddedBrowserWebView.dll`. Every app's own copy of Microsoft's
//! loader calls the runtime this way, so runtimes keep accepting it.
//!
//! The registered folder can be out of date: Windows Sandbox's registry names
//! the version its image came with, while its runtime folder, shared with the
//! PC, holds only the PC's newer version. Then the newest version folder beside
//! it is used. Microsoft's loader doesn't do this: there it finds no runtime
//! (MicrosoftEdge/WebView2Feedback#5697).
//!
//! Left out, as this handler never needs them: a browser folder chosen by the
//! caller, and the loader's developer overrides (`WEBVIEW2_*` environment
//! variables and the `LoaderOverride` / WebView2 policy registry values).

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler, ICoreWebView2EnvironmentOptions,
};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RegGetValueW,
};
use windows::core::{BOOL, HRESULT, HSTRING, Interface, PCSTR, PCWSTR};

/// The runtime channels, most stable first, with the suffix the version string gets.
const CHANNELS: [(&str, &str); 4] = [
    ("{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}", ""),
    ("{2CD8A007-E189-409D-A2C8-9AF4EF3C72AA}", " beta"),
    ("{0D50BFEC-CD6A-4F9A-964C-C7416E3ACB10}", " dev"),
    ("{65C35B14-6C1D-4122-AC46-7148CC9D6497}", " canary"),
];

/// The oldest runtime the loader accepts.
const MIN_VERSION: [u32; 4] = [86, 0, 616, 0];

#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "arm64";
#[cfg(target_arch = "x86")]
const ARCH: &str = "x86";

/// An installed runtime.
#[derive(Clone, Debug)]
pub struct Runtime {
    /// As `GetAvailableCoreWebView2BrowserVersionString` gives it, e.g. `"143.0.3650.80"`.
    pub version: String,
    pub client_dll: PathBuf,
}

/// The installed runtime to use, if there is one: the most stable channel,
/// machine-wide before per user.
pub fn find_runtime() -> Option<Runtime> {
    for (guid, suffix) in CHANNELS {
        for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let Some(folder) = read_string(hive, &format!(r"Software\Microsoft\EdgeUpdate\ClientState\{guid}"), "EBWebView")
            else {
                continue;
            };
            let folder = PathBuf::from(folder.trim_end_matches(['\\', '/']));
            if !folder.is_absolute() {
                continue;
            }
            let found = runtime_in(&folder).or_else(|| folder.parent().and_then(newest_runtime_in));
            if let Some((version, client_dll)) = found {
                return Some(Runtime { version: format!("{version}{suffix}"), client_dll });
            }
        }
    }
    None
}

/// The runtime in `folder`, a version folder such as `...\Application\143.0.3650.80`.
fn runtime_in(folder: &Path) -> Option<(String, PathBuf)> {
    let version = folder.file_name()?.to_str()?.to_owned();
    if !parse_version(&version).is_some_and(|v| v >= MIN_VERSION) {
        return None;
    }
    let client_dll = folder.join("EBWebView").join(ARCH).join("EmbeddedBrowserWebView.dll");
    client_dll.is_file().then_some((version, client_dll))
}

/// The newest runtime among the version folders in `application`.
fn newest_runtime_in(application: &Path) -> Option<(String, PathBuf)> {
    std::fs::read_dir(application)
        .ok()?
        .filter_map(|entry| runtime_in(&entry.ok()?.path()))
        .max_by_key(|(version, _)| parse_version(version))
}

fn parse_version(text: &str) -> Option<[u32; 4]> {
    let mut parts = [0u32; 4];
    let mut count = 0;
    for (i, part) in text.split('.').enumerate() {
        *parts.get_mut(i)? = part.parse().ok()?;
        count += 1;
    }
    (count == 4).then_some(parts)
}

/// A REG_SZ value, read from the 32-bit view of the registry, where EdgeUpdate keeps it.
fn read_string(hive: HKEY, key: &str, value: &str) -> Option<String> {
    let key = HSTRING::from(key);
    let value = HSTRING::from(value);
    let flags = RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY;
    let mut size = 0u32;
    unsafe { RegGetValueW(hive, &key, &value, flags, None, None, Some(&mut size)) }.ok().ok()?;
    let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
    let mut size = (buffer.len() * 2) as u32;
    unsafe {
        RegGetValueW(hive, &key, &value, flags, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size))
    }
    .ok()
    .ok()?;
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

type CreateInternal = unsafe extern "system" fn(
    check_running_instance: BOOL,
    runtime_type: i32,
    user_data_folder: PCWSTR,
    options: *mut c_void,
    handler: *mut c_void,
) -> HRESULT;

/// The installed runtime, as opposed to a browser folder the caller names.
const RUNTIME_TYPE_INSTALLED: i32 = 0;

/// Starts creating an environment with `runtime`; `handler` gets it, on this
/// thread's message loop. The runtime's DLL stays loaded.
pub fn create_environment(
    runtime: &Runtime,
    user_data_folder: &str,
    options: &ICoreWebView2EnvironmentOptions,
    handler: &ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler,
) -> windows::core::Result<()> {
    let module: HMODULE = unsafe { LoadLibraryW(&HSTRING::from(runtime.client_dll.as_os_str())) }?;
    let Some(proc) = (unsafe { GetProcAddress(module, PCSTR(c"CreateWebViewEnvironmentWithOptionsInternal".as_ptr().cast())) })
    else {
        return Err(ERROR_FILE_NOT_FOUND.to_hresult().into());
    };
    let create: CreateInternal = unsafe { std::mem::transmute(proc) };
    let folder = HSTRING::from(user_data_folder);
    unsafe { create(BOOL(1), RUNTIME_TYPE_INSTALLED, PCWSTR(folder.as_ptr()), options.as_raw(), handler.as_raw()) }.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("143.0.3650.80"), Some([143, 0, 3650, 80]));
        assert_eq!(parse_version("143.0.3650"), None);
        assert_eq!(parse_version("1.2.3.4.5"), None);
        assert_eq!(parse_version("Application"), None);
        assert!([86, 0, 615, 9] < MIN_VERSION);
    }

    #[test]
    fn finds_this_machines_runtime() {
        // WebView2 is part of Windows 11; on a PC without it this says so.
        match find_runtime() {
            Some(runtime) => {
                println!("{runtime:?}");
                assert!(runtime.client_dll.is_file());
            }
            None => println!("no WebView2 runtime"),
        }
    }

    /// A registered folder that is gone falls back to the newest one beside it.
    #[test]
    fn stale_registered_folder() {
        let application = std::env::temp_dir().join(format!("mdz-win-prev-loader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&application);
        for version in ["150.0.1.2", "159.0.4402.78", "not-a-version"] {
            let dir = application.join(version).join("EBWebView").join(ARCH);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("EmbeddedBrowserWebView.dll"), b"").unwrap();
        }
        std::fs::create_dir_all(application.join("160.0.0.1")).unwrap(); // no runtime inside

        assert!(runtime_in(&application.join("158.0.4370.61")).is_none());
        let (version, dll) = newest_runtime_in(&application).unwrap();
        assert_eq!(version, "159.0.4402.78");
        assert!(dll.ends_with(Path::new("159.0.4402.78").join("EBWebView").join(ARCH).join("EmbeddedBrowserWebView.dll")));
        assert_eq!(runtime_in(&application.join("150.0.1.2")).unwrap().0, "150.0.1.2");
        std::fs::remove_dir_all(&application).unwrap();
    }
}
