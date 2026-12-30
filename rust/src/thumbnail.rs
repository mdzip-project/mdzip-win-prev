//! The `.mdz` thumbnail provider: `IThumbnailProvider`, given the file as a
//! stream (`IInitializeWithStream`). Windows runs it in a surrogate process
//! of its own (dllhost.exe), so a bad file can't take File Explorer down.
//!
//! This part finds what a thumbnail shows: the title, a line with the author
//! or the page count, and the cover image. `thumbnail_draw.rs` draws it. Both
//! follow mdzip-linux-prev's `mdzip-thumbnailer`, so the two look alike.
//!
//! The archive is read in memory; nothing is written to disk. A file that is
//! too large or isn't a readable archive gets an error, and File Explorer
//! then shows the file type's icon.

use std::cell::RefCell;
use std::ffi::c_void;

use mdzip_core::{MdzArchive, Mode, is_support_file};
use serde_json::Value;
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_POINTER, E_UNEXPECTED, ERROR_ALREADY_INITIALIZED,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::{
    CoTaskMemFree, IClassFactory, IClassFactory_Impl, IStream, STATFLAG_DEFAULT, STATSTG,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithStream, IInitializeWithStream_Impl};
use windows::Win32::UI::Shell::{IThumbnailProvider, IThumbnailProvider_Impl, WTS_ALPHATYPE, WTSAT_ARGB};
use windows::core::{BOOL, Error, GUID, IUnknown, Interface, Ref, implement};

use crate::content::MAX_MDZ_BYTES;
use crate::log::log;
use crate::thumbnail_draw;

/// Do not change it: installers and existing machines depend on it.
pub const THUMBNAIL_CLSID: GUID = GUID::from_u128(0xBCF97231_E9B4_4860_8093_C871C0F4CB6D);

/// A longer entry point isn't searched for a title, and an archive with a
/// longer manifest is refused.
const MAX_TEXT: u64 = 1024 * 1024;
/// A larger cover image is left out.
const MAX_COVER: u64 = 20 * 1024 * 1024;
/// More of a title or author than any thumbnail has room for.
const MAX_LINE: usize = 300;
/// More of a heading than [`MAX_LINE`] needs, with its marks.
const MAX_HEADING: usize = 2000;

/// What a thumbnail shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    /// The author, and a project's page count.
    pub meta: Option<String>,
    /// The cover image's bytes, as stored.
    pub cover: Option<Vec<u8>>,
}

/// Reads an archive's [`Page`]. `file_name` gives the title when the document
/// has none. The error is for the log.
pub fn describe(bytes: Vec<u8>, file_name: &str) -> Result<Page, String> {
    if !manifest_fits(&bytes) {
        return Err(format!("manifest.json is larger than {} MB", MAX_TEXT / (1024 * 1024)));
    }
    let archive = MdzArchive::open(bytes).map_err(|e| e.message().to_owned())?;
    let field = |name: &str| archive.manifest().and_then(|m| m.get(name));

    let title = field("title")
        .and_then(Value::as_str)
        .and_then(one_line)
        .or_else(|| {
            let text = read_capped(&archive, &archive.entry_point().ok()?, MAX_TEXT)?;
            first_heading(&String::from_utf8_lossy(&text))
        })
        .or_else(|| one_line(file_stem(file_name)))
        .unwrap_or_default();

    let mut meta = field("author").and_then(author_name);
    if archive.mode() == Mode::Project {
        let pages = archive.documents().iter().filter(|p| !is_support_file(p)).count();
        let count = if pages == 1 { "1 page".to_owned() } else { format!("{pages} pages") };
        meta = Some(match meta {
            Some(author) => format!("{author} · {count}"),
            None => count,
        });
    }

    let cover = field("cover").and_then(Value::as_str).and_then(|declared| {
        read_capped(&archive, declared.strip_prefix("./").unwrap_or(declared), MAX_COVER)
    });
    Ok(Page { title, meta, cover })
}

/// Whether the manifest's declared size is at most [`MAX_TEXT`]. Opening an
/// archive reads its manifest, up to mdzip-core's limit of 1 GB for any entry,
/// so this looks first: at every central directory header for a
/// `manifest.json`, wherever the bytes hold one. mdzip-core never unpacks more
/// than the size declared there.
fn manifest_fits(bytes: &[u8]) -> bool {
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
            if u64::from(size) > MAX_TEXT {
                return false;
            }
        }
        rest = &rest[1..];
    }
    true
}

fn read_capped(archive: &MdzArchive, path: &str, max: u64) -> Option<Vec<u8>> {
    if archive.entry_info(path)?.size > max {
        return None;
    }
    archive.read_bytes(path).ok()
}

/// The text with each run of whitespace made one space, and cut at
/// [`MAX_LINE`]; `None` when nothing is left.
fn one_line(text: &str) -> Option<String> {
    let mut line = String::new();
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word.chars().take(MAX_LINE));
        if line.chars().count() >= MAX_LINE {
            break;
        }
    }
    (!line.is_empty()).then_some(line)
}

/// The first `# heading` outside a code fence, as plain text.
fn first_heading(text: &str) -> Option<String> {
    let mut in_fence = false;
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let stripped = line.trim();
        if stripped.starts_with("```") || stripped.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if in_fence || indent > 3 {
            continue;
        }
        let Some(rest) = line[indent..].strip_prefix('#') else { continue };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim();
        // A closing "#" run stands apart from the text: "# About C#" has none.
        let open = rest.trim_end_matches('#');
        let heading = if open.is_empty() || open.ends_with(char::is_whitespace) { open } else { rest };
        let heading: Vec<char> = heading.chars().take(MAX_HEADING).collect();
        if let Some(heading) = one_line(&plain_text(&heading)) {
            return Some(heading);
        }
    }
    None
}

/// Markdown's inline text without its marks: emphasis, code, and links and
/// images, of which only the text stays. An underscore inside a word is part
/// of the word.
fn plain_text(text: &[char]) -> String {
    let mut plain = String::new();
    let mut i = 0;
    while let Some(&c) = text.get(i) {
        let next = text.get(i + 1);
        match c {
            '\\' if next.is_some_and(char::is_ascii_punctuation) => {
                plain.push(text[i + 1]);
                i += 1;
            }
            '*' | '`' => {}
            '_' => {
                let in_word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
                if i > 0 && in_word(text.get(i - 1)) && in_word(next) {
                    plain.push(c);
                }
            }
            '!' if next == Some(&'[') && link(text, i + 1).is_some() => {}
            '[' => match link(text, i) {
                Some((label_end, end)) => {
                    plain.push_str(&plain_text(&text[i + 1..label_end]));
                    i = end;
                }
                None => plain.push(c),
            },
            _ => plain.push(c),
        }
        i += 1;
    }
    plain
}

/// For the "[" of a `[label](target)`, where its "]" and its ")" are.
fn link(text: &[char], start: usize) -> Option<(usize, usize)> {
    let closing = |from: usize, open: char, close: char| {
        let mut depth = 0;
        text[from..].iter().position(|&c| {
            depth += i32::from(c == open) - i32::from(c == close);
            depth == 0
        })
    };
    let label_end = start + closing(start, '[', ']')?;
    if text.get(label_end + 1) != Some(&'(') {
        return None;
    }
    Some((label_end, label_end + 1 + closing(label_end + 1, '(', ')')?))
}

/// The spec's author object, or a plain string, or a list of either.
fn author_name(value: &Value) -> Option<String> {
    match value {
        Value::String(name) => one_line(name),
        Value::Object(author) => author.get("name").and_then(Value::as_str).and_then(one_line),
        Value::Array(authors) => {
            let names: Vec<_> = authors.iter().filter(|a| !a.is_array()).filter_map(author_name).collect();
            one_line(&names.join(", "))
        }
        _ => None,
    }
}

/// The last path segment without its extension.
fn file_stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// The stream's bytes and the name it gives, if any. Refuses more than `max`
/// bytes, by the declared size first and then by what is actually read.
fn read_stream(stream: &IStream, max: u64) -> windows::core::Result<(Vec<u8>, String)> {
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

#[implement(IThumbnailProvider, IInitializeWithStream)]
#[derive(Default)]
pub struct ThumbnailProvider {
    stream: RefCell<Option<IStream>>,
}

impl IInitializeWithStream_Impl for ThumbnailProvider_Impl {
    fn Initialize(&self, pstream: Ref<IStream>, _grfmode: u32) -> windows::core::Result<()> {
        let mut stream = self.stream.borrow_mut();
        if stream.is_some() {
            return Err(ERROR_ALREADY_INITIALIZED.to_hresult().into());
        }
        *stream = Some(pstream.ok()?.clone());
        Ok(())
    }
}

impl IThumbnailProvider_Impl for ThumbnailProvider_Impl {
    fn GetThumbnail(&self, cx: u32, phbmp: *mut HBITMAP, pdwalpha: *mut WTS_ALPHATYPE) -> windows::core::Result<()> {
        if phbmp.is_null() || pdwalpha.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *phbmp = HBITMAP::default();
            *pdwalpha = WTS_ALPHATYPE::default();
        }
        if cx == 0 {
            return Err(E_INVALIDARG.into());
        }
        let stream = self.stream.borrow().clone().ok_or(E_UNEXPECTED)?;
        let mut name = String::new();
        let bitmap = read_stream(&stream, MAX_MDZ_BYTES)
            .and_then(|(bytes, stream_name)| {
                name = stream_name;
                describe(bytes, &name).map_err(|e| Error::new(E_FAIL, e))
            })
            .and_then(|page| thumbnail_draw::render(&page, cx)?.to_hbitmap())
            // Explorer shows the icon and says nothing, so the log does.
            .inspect_err(|e| log!("Thumbnail failed: '{name}' {e}"))?;
        unsafe {
            *phbmp = bitmap;
            *pdwalpha = WTSAT_ARGB;
        }
        Ok(())
    }
}

#[implement(IClassFactory)]
pub struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, punkouter: Ref<IUnknown>, riid: *const GUID, ppvobject: *mut *mut c_void) -> windows::core::Result<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let provider: IUnknown = ThumbnailProvider::default().into();
        unsafe { provider.query(riid, ppvobject) }.ok()
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::archive_check::test_zip;
    use serde_json::{Value, json};
    use windows::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::core::HRESULT;

    fn page(entries: &[(&str, &str)], manifest: Option<Value>) -> Page {
        let entries: Vec<(&str, &[u8])> = entries.iter().map(|(n, c)| (*n, c.as_bytes())).collect();
        describe(test_zip::build(&entries, manifest), r"C:\docs\My file.v2.mdz").unwrap()
    }

    fn manifest(fields: Value) -> Option<Value> {
        let mut manifest = json!({ "spec": { "version": "1.1.0" } });
        manifest.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        Some(manifest)
    }

    #[test]
    fn manifest_title_and_author() {
        let page = page(
            &[("index.md", "# Other")],
            manifest(json!({ "title": " Lake trip\n plan ", "author": { "name": "Sam" } })),
        );
        assert_eq!(page, Page { title: "Lake trip plan".into(), meta: Some("Sam".into()), cover: None });
    }

    #[test]
    fn heading_when_the_manifest_has_no_title() {
        let text = "```\n# not this\n```\n#nor this\n    # nor this\n## Sub\n# Real *title* #\n";
        assert_eq!(page(&[("doc.md", text)], manifest(json!({ "entryPoint": "doc.md" }))).title, "Real title");
        assert_eq!(page(&[("doc.md", text)], manifest(json!({ "title": "  " }))).title, "Real title");
        assert_eq!(page(&[("doc.md", "\u{feff}# First line")], None).title, "First line");
    }

    #[test]
    fn headings_as_plain_text() {
        for (markdown, plain) in [
            ("my_file_name", "my_file_name"),
            ("_All_ **of** `it`, __and__ more", "All of it, and more"),
            ("The [Guide](https://a.b/c_(d)) to ![a *logo*](x.png) it", "The Guide to a logo it"),
            ("[![badge](b.svg)](https://a.b) Tool", "badge Tool"),
            ("[draft] [ ] plan (v2)", "[draft] [ ] plan (v2)"),
            ("About C#", "About C#"),
            ("Closed ##", "Closed"),
            (r"snake\_case \*starred\*", "snake_case *starred*"),
        ] {
            assert_eq!(first_heading(&format!("# {markdown}")).as_deref(), Some(plain));
        }
        // Many brackets are cut short rather than searched over and over.
        assert!(first_heading(&format!("# {}", "[".repeat(1_000_000))).is_some());
    }

    #[test]
    fn a_huge_manifest_is_refused_unread() {
        let padded = |size: usize| {
            let text = format!("{}{}", r#"{"spec":{"version":"1.1.0"},"title":"Big"}"#, " ".repeat(size));
            test_zip::build(&[("index.md", b"# A"), ("manifest.json", text.as_bytes())], None)
        };
        assert_eq!(describe(padded(1000), "a.mdz").unwrap().title, "Big");
        assert!(describe(padded(MAX_TEXT as usize), "a.mdz").unwrap_err().contains("manifest.json is larger"));
        // Only its central directory header matters, not other files' sizes.
        let long = "x".repeat(MAX_TEXT as usize + 1);
        assert!(manifest_fits(&test_zip::build(&[("a.md", long.as_bytes())], manifest(json!({ "title": "T" })))));
        assert!(manifest_fits(b"PK\x01\x02"));
    }

    #[test]
    fn entry_point_discovery_without_a_manifest() {
        assert_eq!(page(&[("README.md", "# Support file"), ("notes.md", "# The notes")], None).title, "The notes");
    }

    #[test]
    fn file_name_last() {
        assert_eq!(page(&[("a.md", "no heading"), ("b.md", "none here")], None).title, "My file.v2");
        let long = format!("# Too far in\n{}", "x".repeat(MAX_TEXT as usize));
        assert_eq!(page(&[("index.md", &long)], None).title, "My file.v2");
    }

    #[test]
    fn project_counts_pages_but_not_support_files() {
        let files = [("index.md", ""), ("guide/a.md", ""), ("guide/b.markdown", ""), ("README.md", ""), ("AGENTS.md", "")];
        let project = page(&files, manifest(json!({ "mode": "project", "title": "Help", "author": "Docs team" })));
        assert_eq!(project.meta.as_deref(), Some("Docs team · 3 pages"));
        let one = page(&files[..1], manifest(json!({ "mode": "project", "title": "Help" })));
        assert_eq!(one.meta.as_deref(), Some("1 page"));
        // A document's other files aren't pages.
        assert_eq!(page(&files, manifest(json!({ "title": "Help" }))).meta, None);
    }

    #[test]
    fn authors() {
        assert_eq!(author_name(&json!([{ "name": "A" }, "B", { "email": "c" }, 4])).as_deref(), Some("A, B"));
        assert_eq!(author_name(&json!({ "name": "" })), None);
        assert_eq!(author_name(&json!(7)), None);
    }

    #[test]
    fn cover() {
        let files = [("index.md", ""), ("images/c.png", "the image")];
        let cover = |path: &str| page(&files, manifest(json!({ "title": "T", "cover": path }))).cover;
        assert_eq!(cover("images/c.png").as_deref(), Some(&b"the image"[..]));
        assert_eq!(cover("./images/c.png").as_deref(), Some(&b"the image"[..]));
        assert_eq!(cover("images/none.png"), None);
        let large = "x".repeat(MAX_COVER as usize + 1);
        let files = [("index.md", ""), ("c.png", large.as_str())];
        assert_eq!(page(&files, manifest(json!({ "title": "T", "cover": "c.png" }))).cover, None);
    }

    #[test]
    fn long_text_is_cut() {
        assert!(one_line(&"word ".repeat(100_000)).unwrap().chars().count() < MAX_LINE + 6);
        assert_eq!(one_line(&"é".repeat(100_000)).unwrap().chars().count(), MAX_LINE);
        assert_eq!(one_line(" \n\t"), None);
    }

    #[test]
    fn broken_archives_are_refused() {
        let good = test_zip::build(&[("index.md", b"# A")], None);
        assert!(describe(b"not a zip".to_vec(), "a.mdz").is_err());
        assert!(describe(Vec::new(), "a.mdz").is_err());
        assert!(describe(good[..good.len() / 2].to_vec(), "a.mdz").is_err());
        let slides = test_zip::build(&[("index.md", b"# A")], manifest(json!({ "mode": "slides" })));
        assert!(describe(slides, "a.mdz").is_err());
        assert!(describe(test_zip::build(&[("index.md", b"# A"), ("manifest.json", b"{no")], None), "a.mdz").is_err());
    }

    // ---- Through COM, as the shell calls it ----

    fn provider() -> IThumbnailProvider {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let mut factory: *mut c_void = std::ptr::null_mut();
        unsafe { crate::DllGetClassObject(&THUMBNAIL_CLSID, &IClassFactory::IID, &mut factory) }.unwrap();
        let factory = unsafe { IClassFactory::from_raw(factory) };
        unsafe { factory.CreateInstance(None) }.unwrap()
    }

    fn thumbnail(bytes: &[u8], cx: u32) -> windows::core::Result<(i32, i32, WTS_ALPHATYPE)> {
        let provider = provider();
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }.unwrap();
        unsafe { provider.cast::<IInitializeWithStream>()?.Initialize(&stream, 0) }?;
        let (mut bitmap, mut alpha) = (HBITMAP::default(), WTS_ALPHATYPE::default());
        let result = unsafe { provider.GetThumbnail(cx, &mut bitmap, &mut alpha) };
        assert_eq!(result.is_ok(), !bitmap.is_invalid());
        result?;
        let mut info = BITMAP::default();
        unsafe {
            GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut info).cast()));
            let _ = DeleteObject(bitmap.into());
        }
        assert_eq!(info.bmBitsPixel, 32);
        Ok((info.bmWidth, info.bmHeight, alpha))
    }

    #[test]
    fn com_gives_a_bitmap_of_the_page_shape() {
        let zip = test_zip::build(&[("index.md", b"# A")], None);
        for (cx, width, height) in [(48, 37, 48), (96, 75, 96), (256, 200, 256), (2560, 799, 1024)] {
            assert_eq!(thumbnail(&zip, cx).unwrap(), (width, height, WTSAT_ARGB), "{cx}");
        }
    }

    #[test]
    fn com_fails_for_a_broken_file() {
        assert_eq!(thumbnail(b"not a zip", 96).unwrap_err().code(), E_FAIL);
        assert_eq!(thumbnail(b"", 96).unwrap_err().code(), E_FAIL);
    }

    #[test]
    fn com_order_of_calls() {
        let provider = provider();
        let (mut bitmap, mut alpha) = (HBITMAP::default(), WTS_ALPHATYPE::default());
        assert_eq!(unsafe { provider.GetThumbnail(96, &mut bitmap, &mut alpha) }.unwrap_err().code(), E_UNEXPECTED);
        let init: IInitializeWithStream = provider.cast().unwrap();
        let stream = unsafe { SHCreateMemStream(Some(b"x")) }.unwrap();
        unsafe { init.Initialize(&stream, 0) }.unwrap();
        let again: HRESULT = unsafe { init.Initialize(&stream, 0) }.unwrap_err().code();
        assert_eq!(again, ERROR_ALREADY_INITIALIZED.to_hresult());
    }

    #[test]
    fn stream_larger_than_the_cap_is_refused() {
        let stream = unsafe { SHCreateMemStream(Some(&[7u8; 101])) }.unwrap();
        assert!(read_stream(&stream, 100).is_err());
        let stream = unsafe { SHCreateMemStream(Some(&[7u8; 100])) }.unwrap();
        assert_eq!(read_stream(&stream, 100).unwrap().0, [7u8; 100]);
    }
}
