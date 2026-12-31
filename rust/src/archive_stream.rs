//! Reading an archive that Windows hands over as a stream, with its limits.
//! The thumbnail provider and the search filter (`search/`) share this file.

use std::ffi::c_void;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Com::{CoTaskMemFree, IStream, STATFLAG_DEFAULT, STATSTG};
use windows::core::Error;

/// Whether the manifest's declared size is at most `max`. Opening an
/// archive reads its manifest, up to mdzip-core's limit of 1 GB for any entry,
/// so this looks first: at every central directory header for a
/// `manifest.json`, wherever the bytes hold one. mdzip-core never unpacks more
/// than the size declared there.
pub fn manifest_fits(bytes: &[u8], max: u64) -> bool {
    const NAME: &[u8] = b"manifest.json";
    let mut rest = bytes;
    while let Some(at) = rest.iter().position(|&b| b == b'P') {
        rest = &rest[at..];
        if rest.starts_with(b"PK\x01\x02")
            && rest.get(28..30) == Some(&(NAME.len() as u16).to_le_bytes())
            && rest.get(46..46 + NAME.len()) == Some(NAME)
        {
            // ZIP64 keeps a size of its own elsewhere, and puts u32::MAX here.
            let size = u32::from_le_bytes([rest[24], rest[25], rest[26], rest[27]]);
            if u64::from(size) > max {
                return false;
            }
        }
        rest = &rest[1..];
    }
    true
}

/// The stream's bytes and the name it gives, if any. Refuses more than `max`
/// bytes, by the declared size first and then by what is actually read.
pub fn read_stream(stream: &IStream, max: u64) -> windows::core::Result<(Vec<u8>, String)> {
    let too_large = || Error::new(E_FAIL, format!("larger than {} MB", max / (1024 * 1024)));
    let mut stat = STATSTG::default();
    let mut name = String::new();
    let mut size = 0;
    if unsafe { stream.Stat(&mut stat, STATFLAG_DEFAULT) }.is_ok() {
        size = stat.cbSize;
        if !stat.pwcsName.is_null() {
            name = unsafe { stat.pwcsName.to_string() }.unwrap_or_default();
            unsafe { CoTaskMemFree(Some(stat.pwcsName.0 as *const c_void)) };
        }
    }
    if size > max {
        return Err(too_large());
    }
    const CHUNK: usize = 1024 * 1024;
    let mut bytes = Vec::with_capacity(size as usize);
    loop {
        let start = bytes.len();
        bytes.resize(start + CHUNK, 0);
        let mut read = 0u32;
        unsafe { stream.Read(bytes[start..].as_mut_ptr().cast(), CHUNK as u32, Some(&mut read)) }.ok()?;
        bytes.truncate(start + (read as usize).min(CHUNK));
        if bytes.len() as u64 > max {
            return Err(too_large());
        }
        if read == 0 {
            return Ok((bytes, name));
        }
    }
}
