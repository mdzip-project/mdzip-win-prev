//! Opening the previewed file in MDZip Studio, from the page's link to it.

use std::path::Path;

use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

use crate::log::log;

/// MDZip Studio's program, from the open command its installer registers.
/// `None` when it isn't installed.
pub fn program() -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            w!(r"MDZip.Studio.Document\shell\open\command"),
            None,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let program = program_of(&String::from_utf16_lossy(&buffer[..length]))?;
    Path::new(&program).is_file().then_some(program)
}

/// The quoted program at the start of a command line.
fn program_of(command: &str) -> Option<String> {
    let (program, _) = command.trim_start().strip_prefix('"')?.split_once('"')?;
    Path::new(program).is_absolute().then(|| program.to_owned())
}

/// Opens `file` in Studio, whatever program its type usually opens with.
pub fn open(file: &Path) {
    let Some(program) = program() else {
        log!("Open in Studio: MDZip Studio isn't installed");
        return;
    };
    // A Windows path can't hold a quote, so it can't end the argument early.
    let mut argument = std::ffi::OsString::from("\"");
    argument.push(file);
    argument.push("\"");
    let result = unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(program), &HSTRING::from(argument.as_os_str()), None, SW_SHOWNORMAL)
    };
    log!("Open in Studio: {}", if result.0 as isize > 32 { "started" } else { "failed" });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_program_from_an_open_command() {
        assert_eq!(
            program_of(r#""C:\Program Files\MDZip Studio\MDZip Studio.exe" "%1""#).as_deref(),
            Some(r"C:\Program Files\MDZip Studio\MDZip Studio.exe")
        );
        for bad in ["", r"C:\a.exe %1", r#""a.exe" "%1""#, r#""C:\unfinished"#] {
            assert_eq!(program_of(bad), None, "{bad}");
        }
    }
}
