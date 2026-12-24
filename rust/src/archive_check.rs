//! What the native side checks before an .mdz is shown (`MdzArchiveCheck.cs`):
//! its mode and its entry point. The page itself (MDZip's reading view) does
//! the rendering, project navigation included.
//!
//! - Document mode (the default) needs an entry point.
//! - Project mode: each Markdown file is a document of its own (MDZip spec
//!   5.7.3); the view lists them. An archive with no entry point is fine.
//! - Any other `mode` value, including wrong casing such as `"PROJECT"`, is
//!   refused: the spec forbids falling back to document mode silently.

use mdzip_core::{ErrorCode, MdzArchive, Mode};

use crate::content::PreviewError;

const NO_ENTRY_POINT: &str = "No unambiguous entry point found in the .mdz archive. \
    The archive must contain an 'index.md', a single root-level Markdown file, \
    or a manifest.json with an 'entryPoint' field.";

/// Checks the archive in `bytes` and says whether it is a project. Gives the
/// bytes back, unchanged, so the file is read only once.
pub fn inspect(bytes: Vec<u8>) -> Result<(bool, Vec<u8>), PreviewError> {
    let archive = match MdzArchive::open(bytes) {
        Ok(archive) => archive,
        Err(e) if e.code() == ErrorCode::ModeUnsupported => {
            return Err(PreviewError::UnsupportedMode(unsupported_mode_message(e.message())));
        }
        Err(e) => return Err(PreviewError::Failed(e.message().to_owned())),
    };
    let project = archive.mode() == Mode::Project;
    if !project && archive.entry_point().is_err() {
        return Err(PreviewError::Failed(NO_ENTRY_POINT.to_owned()));
    }
    Ok((project, archive.into_bytes()))
}

/// The message for an unrecognized mode, naming it when mdzip-core's message
/// does ("unrecognized mode 'slides'; supported: ...").
fn unsupported_mode_message(core_message: &str) -> String {
    let mode = core_message
        .split_once("mode '")
        .and_then(|(_, rest)| rest.rsplit_once("';"))
        .map(|(mode, _)| mode);
    match mode {
        Some(mode) => format!(
            "This archive's manifest declares mode \"{mode}\", which isn't a mode MDZip defines \
             (\"document\" or \"project\", in lower case), so it can't be previewed."
        ),
        None => "This archive's manifest declares a mode MDZip doesn't define \
                 (\"document\" or \"project\", in lower case), so it can't be previewed."
            .to_owned(),
    }
}

/// A minimal ZIP writer (stored entries) for the tests.
#[cfg(test)]
pub mod test_zip {
    pub fn build(entries: &[(&str, &[u8])], manifest: Option<serde_json::Value>) -> Vec<u8> {
        let manifest = manifest.map(|m| m.to_string().into_bytes());
        let mut all: Vec<(&str, &[u8])> = entries.to_vec();
        if let Some(m) = &manifest {
            all.push(("manifest.json", m));
        }
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in &all {
            let crc = crc32(data);
            let offset = out.len() as u32;
            let mut local = Vec::new();
            local.extend_from_slice(&0x04034b50u32.to_le_bytes());
            local.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]); // version, flags, stored, time, date
            local.extend_from_slice(&crc.to_le_bytes());
            local.extend_from_slice(&(data.len() as u32).to_le_bytes());
            local.extend_from_slice(&(data.len() as u32).to_le_bytes());
            local.extend_from_slice(&(name.len() as u16).to_le_bytes());
            local.extend_from_slice(&0u16.to_le_bytes());
            local.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&local);
            out.extend_from_slice(data);

            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, internal, external attrs
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(all.len() as u16).to_le_bytes());
        out.extend_from_slice(&(all.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
}

#[cfg(test)]
mod tests {
    use super::test_zip::build;
    use super::*;
    use serde_json::json;

    fn check(entries: &[(&str, &str)], manifest: Option<serde_json::Value>) -> Result<bool, PreviewError> {
        let entries: Vec<(&str, &[u8])> = entries.iter().map(|(n, c)| (*n, c.as_bytes())).collect();
        inspect(build(&entries, manifest)).map(|(project, _)| project)
    }

    #[test]
    fn no_manifest_is_a_document() {
        assert_eq!(check(&[("index.md", "# A")], None), Ok(false));
    }

    #[test]
    fn single_root_markdown_file_is_the_entry_point() {
        assert_eq!(check(&[("notes.md", "# A"), ("img/a.png", "x")], None), Ok(false));
    }

    #[test]
    fn document_mode_explicit_is_a_document() {
        let m = json!({ "spec": { "version": "1.1.0" }, "mode": "document" });
        assert_eq!(check(&[("index.md", "# A")], Some(m)), Ok(false));
    }

    #[test]
    fn project_mode_is_a_project() {
        let m = json!({ "spec": { "version": "1.1.0" }, "mode": "project" });
        assert_eq!(check(&[("index.md", "# A"), ("guide/b.md", "# B")], Some(m)), Ok(true));
    }

    #[test]
    fn project_mode_without_entry_point_is_fine() {
        let m = json!({ "spec": { "version": "1.1.0" }, "mode": "project" });
        assert_eq!(check(&[("a.md", "# A"), ("b.md", "# B")], Some(m)), Ok(true));
    }

    #[test]
    fn mode_with_wrong_case_is_refused() {
        // Spec: an unrecognised mode (case-sensitive) must not fall back to document mode.
        let m = json!({ "spec": { "version": "1.1.0" }, "mode": "PROJECT" });
        match check(&[("index.md", "# A")], Some(m)) {
            Err(PreviewError::UnsupportedMode(message)) => assert!(message.contains("mode \"PROJECT\""), "{message}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unknown_mode_is_refused() {
        let m = json!({ "spec": { "version": "1.1.0" }, "mode": "slides" });
        match check(&[("index.md", "# A")], Some(m)) {
            Err(PreviewError::UnsupportedMode(message)) => assert!(message.contains("mode \"slides\""), "{message}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn document_with_several_root_files_and_no_index_is_refused() {
        assert_eq!(
            check(&[("doc1.md", "# 1"), ("doc2.md", "# 2")], None),
            Err(PreviewError::Failed(NO_ENTRY_POINT.to_owned()))
        );
    }

    #[test]
    fn no_markdown_files_is_refused() {
        assert_eq!(check(&[("README.txt", "x")], None), Err(PreviewError::Failed(NO_ENTRY_POINT.to_owned())));
    }

    #[test]
    fn not_a_zip_is_refused() {
        assert!(matches!(inspect(b"not a zip".to_vec()), Err(PreviewError::Failed(_))));
    }

    #[test]
    fn bytes_come_back_unchanged() {
        let zip = build(&[("index.md", b"# A")], None);
        assert_eq!(inspect(zip.clone()).unwrap().1, zip);
    }
}
