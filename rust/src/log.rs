//! Appends a line to `%TEMP%\mdz-win-prev.log`. Preview activation fails
//! silently in Explorer, so this is the first place to look.
//!
//! It says what happened, never to which file: names, folders and addresses
//! stay out of it. It starts over at 256 KB, keeping the one before as
//! `mdz-win-prev.old.log`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Once;

use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;

const MAX_BYTES: u64 = 256 * 1024;
/// The first line. A log without it is from a version that wrote file names.
const HEADER: &str = "MDZip file previews. File names are left out of this log.\r\n";

pub fn write(message: &str) {
    static CLEARED: Once = Once::new();
    // Logging must never affect preview activation.
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03} pid={} tid={} [rust] {}\r\n",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        std::process::id(),
        unsafe { GetCurrentThreadId() },
        without_names(message),
    );
    let path = std::env::temp_dir().join("mdz-win-prev.log");
    CLEARED.call_once(|| remove_if_it_has_names(&path));
    let _ = append(&path, &line, MAX_BYTES);
}

/// Errors quote what they are about (`entry 'notes.md' is encrypted`). Cuts
/// from the first quote to the last, since a name can hold a quote too.
fn without_names(message: &str) -> String {
    let mut text = message.to_owned();
    for quote in ['"', '\''] {
        if let (Some(first), Some(last)) = (text.find(quote), text.rfind(quote)) {
            if first < last {
                text.replace_range(first..=last, "(name left out)");
            }
        }
    }
    text
}

fn remove_if_it_has_names(path: &Path) {
    let Ok(file) = File::open(path) else { return };
    let mut start = Vec::new();
    let read = file.take(HEADER.len() as u64).read_to_end(&mut start);
    if read.is_ok() && start != HEADER.as_bytes() {
        let _ = fs::remove_file(path);
    }
}

fn append(path: &Path, line: &str, max: u64) -> io::Result<()> {
    if fs::metadata(path).is_ok_and(|m| m.len() >= max) {
        fs::rename(path, path.with_extension("old.log"))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    // One write, so lines from two processes don't mix.
    if file.metadata()?.len() == 0 {
        file.write_all(format!("{HEADER}{line}").as_bytes())
    } else {
        file.write_all(line.as_bytes())
    }
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}
pub(crate) use log;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mdz-prev-log-{}-{name}.log", std::process::id()));
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn names_are_left_out() {
        assert_eq!(without_names("entry 'Kyle's notes.md' is encrypted"), "entry (name left out) is encrypted");
        assert_eq!(without_names(r#""a\u{7}.md" contains a control character"#), "(name left out) contains a control character");
        assert_eq!(without_names("'a.md' and 'b.md' are the same path"), "(name left out) are the same path");
        assert!(!without_names(r"can't read 'C:\Users\me\x.mdz': denied").contains("Users"));
        assert_eq!(without_names("MDZip Studio isn't installed"), "MDZip Studio isn't installed");
    }

    #[test]
    fn it_starts_over_when_full() {
        let path = temp("full");
        let old = path.with_extension("old.log");
        for n in 0..20 {
            append(&path, &format!("line {n}\r\n"), 100).unwrap();
        }
        let now = fs::read_to_string(&path).unwrap();
        assert!(now.starts_with(HEADER) && now.ends_with("line 19\r\n"));
        assert!(now.len() < 120 && fs::metadata(&old).unwrap().len() < 120);
        fs::remove_file(path).unwrap();
        fs::remove_file(old).unwrap();
    }

    #[test]
    fn a_log_with_names_is_removed() {
        let path = temp("names");
        fs::write(&path, "2026-12-23 DoPreview file='C:\\a.mdz'\r\n").unwrap();
        remove_if_it_has_names(&path);
        assert!(!path.exists());
        append(&path, "x\r\n", 100).unwrap();
        remove_if_it_has_names(&path);
        assert!(path.exists());
        fs::remove_file(path).unwrap();
    }
}
