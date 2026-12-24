//! Appends a line to `%TEMP%\mdz-win-prev.log` (`Log.cs`). Preview activation
//! fails silently in Explorer, so this is the first place to look.

use std::io::Write;

use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;

pub fn write(message: &str) {
    // Logging must never affect preview activation.
    let _ = (|| -> std::io::Result<()> {
        let t = unsafe { GetLocalTime() };
        let line = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03} pid={} tid={} [rust] {message}\r\n",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            t.wMilliseconds,
            std::process::id(),
            unsafe { GetCurrentThreadId() },
        );
        let path = std::env::temp_dir().join("mdz-win-prev.log");
        std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(line.as_bytes())
    })();
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}
pub(crate) use log;
