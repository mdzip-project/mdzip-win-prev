//! Opening the previewed file in MDZip Studio, from the page's links to it.

use std::ffi::OsString;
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
/// `save_web_images`: at its offer to save the file's web images in an .mdz
/// (a Studio that doesn't know the option just opens the file).
pub fn open(file: &Path, save_web_images: bool) {
    let Some(program) = program() else {
        log!("Open in Studio: MDZip Studio isn't installed");
        return;
    };
    let argument = arguments(file, save_web_images);
    let result = unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(program), &HSTRING::from(argument.as_os_str()), None, SW_SHOWNORMAL)
    };
    log!("Open in Studio: {}", if result.0 as isize > 32 { "started" } else { "failed" });
}

fn arguments(file: &Path, save_web_images: bool) -> OsString {
    // A Windows path can't hold a quote, so it can't end the argument early.
    let mut line = OsString::from(if save_web_images { "--save-web-images \"" } else { "\"" });
    line.push(file);
    line.push("\"");
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_the_file() {
        let file = Path::new(r"C:\My notes\a & b.md");
        assert_eq!(arguments(file, false), r#""C:\My notes\a & b.md""#);
        assert_eq!(arguments(file, true), r#"--save-web-images "C:\My notes\a & b.md""#);
    }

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
