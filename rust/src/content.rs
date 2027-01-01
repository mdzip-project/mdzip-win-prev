//! What one preview shows, and the answer to every request its page makes
//! (`PreviewContent.cs`, `AssetSources.cs`, `WebAssets.cs`).
//!
//! The page is a shell running MDZip's own reading view (`preview.js`, embedded
//! in this DLL), which renders the file the way MDZip Studio does. Everything
//! is answered from memory: the page and scripts from this DLL, the file's
//! bytes from one read of it, an .md file's images from its folder. Nothing is
//! written to disk.

use std::borrow::Cow;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

use crate::{archive_check, html, media_types, studio};

macro_rules! page_origin {
    () => {
        "https://preview.mdzip.invalid"
    };
}
macro_rules! app_origin {
    () => {
        "https://app.mdzip.invalid"
    };
}

/// The page's origin, which also serves a plain Markdown file's images.
/// `.invalid` never resolves (RFC 2606), and every request is answered by
/// [`PreviewContent::handle`] before any lookup would happen.
pub const ORIGIN: &str = page_origin!();

/// The scripts' and the file's origin, apart from the page's paths.
pub const APP_ORIGIN: &str = app_origin!();

const PAGE_HOST: &str = "preview.mdzip.invalid";
const APP_HOST: &str = "app.mdzip.invalid";

/// Where the page fetches the file from.
pub const FILE_PATH: &str = "/file";

/// The page moves here to have the previewed file opened in MDZip Studio.
pub const OPEN_IN_STUDIO_URL: &str = concat!(app_origin!(), "/open-in-studio");

/// The same, at the step that saves the file's web images in an .mdz.
pub const SAVE_WEB_IMAGES_URL: &str = concat!(app_origin!(), "/save-web-images-in-studio");

/// Larger .mdz files are not previewed: the whole file is read into memory.
pub const MAX_MDZ_BYTES: u64 = 128 * 1024 * 1024;

/// Larger Markdown files are not previewed.
pub const MAX_MARKDOWN_BYTES: u64 = 16 * 1024 * 1024;

/// Larger images and media beside a Markdown file are not served.
pub const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;

/// Sent with the page. Only the preview's own scripts run (no inline script,
/// so none inside a document can, besides the view's own sanitizing); images,
/// styles and fonts come from the two origins or inline; nothing is fetched
/// from anywhere else, and no frame, object, worker or form is allowed.
pub const CONTENT_SECURITY_POLICY: &str = concat!(
    "default-src 'none'; ",
    "script-src ", app_origin!(), "; ",
    "style-src 'unsafe-inline' ", page_origin!(), " ", app_origin!(), "; ",
    "img-src ", page_origin!(), " ", app_origin!(), " data: blob:; ",
    "font-src ", page_origin!(), " ", app_origin!(), " data:; ",
    "media-src ", page_origin!(), " blob:; ",
    "connect-src ", app_origin!(), "; ",
    "worker-src 'none'; object-src 'none'; frame-src 'none'; ",
    "form-action 'none'; base-uri 'none'",
);

/// The page's scripts, built from `web/` into `src/mdz.WinPrev/Web/` and
/// embedded unchanged.
pub const PREVIEW_SCRIPT: &str = "preview.js";
pub const MERMAID_SCRIPT: &str = "mermaid.min.js";
pub const MATH_SCRIPT: &str = "math.min.js";
static PREVIEW_JS: &[u8] = include_bytes!("../../src/mdz.WinPrev/Web/preview.js");
static MERMAID_JS: &[u8] = include_bytes!("../../src/mdz.WinPrev/Web/mermaid.min.js");
static MATH_JS: &[u8] = include_bytes!("../../src/mdz.WinPrev/Web/math.min.js");

fn web_asset(name: &str) -> Option<&'static [u8]> {
    match name {
        PREVIEW_SCRIPT => Some(PREVIEW_JS),
        MERMAID_SCRIPT => Some(MERMAID_JS),
        MATH_SCRIPT => Some(MATH_JS),
        _ => None,
    }
}

/// Why a file can't be previewed. Each is shown as a message in the pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewError {
    /// The manifest's mode is not one the spec defines.
    UnsupportedMode(String),
    /// Anything else: unreadable, too large, not an archive, no entry point.
    Failed(String),
}

/// A response to one request from the preview page.
#[derive(Debug)]
pub struct Response<'a> {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: Option<&'static str>,
    pub body: Cow<'a, [u8]>,
    pub headers: Vec<(&'static str, &'static str)>,
}

impl Response<'_> {
    /// The headers as one CRLF-separated block, as WebView2 takes them.
    pub fn header_block(&self) -> String {
        let mut lines = Vec::new();
        if let Some(t) = self.content_type {
            lines.push(format!("Content-Type: {t}"));
        }
        for (name, value) in &self.headers {
            lines.push(format!("{name}: {value}"));
        }
        lines.join("\r\n")
    }

    #[cfg(test)]
    pub fn header(&self, name: &str) -> Option<&'static str> {
        self.headers.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    pub fn not_found() -> Response<'static> {
        Response { status: 404, reason: "Not Found", content_type: Some("text/plain"), body: Cow::Borrowed(&[]), headers: Vec::new() }
    }

    pub fn blocked() -> Response<'static> {
        Response { status: 403, reason: "Forbidden", content_type: Some("text/plain"), body: Cow::Borrowed(&[]), headers: Vec::new() }
    }
}

fn ok<'a>(content_type: &'static str, body: Cow<'a, [u8]>) -> Response<'a> {
    Response {
        status: 200,
        reason: "OK",
        content_type: Some(content_type),
        body,
        headers: vec![("Cache-Control", "no-store"), ("X-Content-Type-Options", "nosniff")],
    }
}

/// One preview's page, file and assets.
#[derive(Debug)]
pub struct PreviewContent {
    html: Vec<u8>,
    source_path: Option<PathBuf>,
    document_path: String,
    document_url: String,
    file: Option<Vec<u8>>,
    assets: Option<FolderAssetSource>,
}

impl PreviewContent {
    fn new(html: String, document_path: &str, file: Option<Vec<u8>>, assets: Option<FolderAssetSource>) -> Self {
        let document_path = format!("/{}", document_path.trim_start_matches('/'));
        let document_url = format!("{ORIGIN}{}", escape_path(&document_path));
        PreviewContent { html: html.into_bytes(), source_path: None, document_path, document_url, file, assets }
    }

    fn from_file(mut self, path: &Path) -> Self {
        self.source_path = Some(path.to_owned());
        self
    }

    /// The previewed file; none for a message.
    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// The URL to navigate to.
    pub fn document_url(&self) -> &str {
        &self.document_url
    }

    /// A message page with no assets.
    pub fn for_message(heading: &str, detail: &str) -> Self {
        Self::new(html::message(heading, detail), "message.html", None, None)
    }

    /// An .mdz archive. The view reads it in memory, images included.
    pub fn for_mdz(path: &Path) -> Result<Self, PreviewError> {
        let bytes = read_file(path, MAX_MDZ_BYTES)?;
        let (project, bytes) = archive_check::inspect(bytes)?;
        let file_name = file_name(path);
        let html = page(&file_stem(path), &file_name, project);
        Ok(Self::new(html, "preview.html", Some(bytes), None).from_file(path))
    }

    /// A plain Markdown file, with images read from its folder.
    pub fn for_markdown_file(path: &Path) -> Result<Self, PreviewError> {
        let full = std::path::absolute(path).map_err(|e| PreviewError::Failed(e.to_string()))?;
        let bytes = read_file(&full, MAX_MARKDOWN_BYTES)?;
        // The view tells Markdown from an archive by the name's extension, and
        // knows .md and .markdown; the others are Markdown all the same.
        let mut name = file_name(&full);
        let ext = media_types::extension(&name).unwrap_or("");
        if !ext.eq_ignore_ascii_case(".md") && !ext.eq_ignore_ascii_case(".markdown") {
            name = format!("{}.md", file_stem(&full));
        }
        let html = page(&file_stem(&full), &name, false);
        // Served at its path below the volume root, so the view's relative
        // image links (and ../ ones) resolve against the real folders;
        // FolderAssetSource serves only image and media files.
        let (source, virtual_path) =
            FolderAssetSource::new(&full).ok_or_else(|| PreviewError::Failed("Path has no root.".to_owned()))?;
        Ok(Self::new(html, &virtual_path, Some(bytes), Some(source)).from_file(&full))
    }

    /// Answers one request from the page, by URL text. Anything that isn't a
    /// URL gets 404.
    pub fn handle_str(&self, url: &str) -> Response<'_> {
        match Url::parse(url) {
            Ok(url) => self.handle(&url),
            Err(_) => Response::not_found(),
        }
    }

    /// Answers one request from the page.
    pub fn handle(&self, url: &Url) -> Response<'_> {
        if is_app_origin(url) {
            return self.handle_app(&decoded_path(url));
        }
        if !is_page_origin(url) {
            return Response::blocked();
        }
        let path = decoded_path(url);
        if path == self.document_path {
            let mut response = ok("text/html; charset=utf-8", Cow::Borrowed(&self.html));
            response.headers.insert(0, ("Content-Security-Policy", CONTENT_SECURITY_POLICY));
            return response;
        }
        let (Some(content_type), Some(assets)) = (media_types::for_asset(&path), &self.assets) else {
            return Response::not_found();
        };
        match assets.read(path.trim_start_matches('/')) {
            Some(bytes) => ok(content_type, Cow::Owned(bytes)),
            None => Response::not_found(),
        }
    }

    fn handle_app(&self, path: &str) -> Response<'_> {
        if path == FILE_PATH {
            let Some(file) = &self.file else { return Response::not_found() };
            // The page fetches it from the other origin.
            let mut response = ok("application/octet-stream", Cow::Borrowed(file));
            response.headers.push(("Access-Control-Allow-Origin", ORIGIN));
            return response;
        }
        match web_asset(path.trim_start_matches('/')) {
            Some(script) => ok("text/javascript; charset=utf-8", Cow::Borrowed(script)),
            None => Response::not_found(),
        }
    }

    /// Whether a URL is the page (its fragment aside).
    pub fn is_document(&self, url: &Url) -> bool {
        is_page_origin(url) && decoded_path(url) == self.document_path
    }
}

fn page(title: &str, file_name: &str, project: bool) -> String {
    let studio = studio::program().is_some();
    html::shell(
        title,
        &format!("{APP_ORIGIN}/{PREVIEW_SCRIPT}"),
        &serde_json::json!({
            "file": format!("{APP_ORIGIN}{FILE_PATH}"),
            "fileName": file_name,
            "project": project,
            "mermaid": format!("{APP_ORIGIN}/{MERMAID_SCRIPT}"),
            "math": format!("{APP_ORIGIN}/{MATH_SCRIPT}"),
            "openInStudio": studio.then_some(OPEN_IN_STUDIO_URL),
            "saveWebImages": studio.then_some(SAVE_WEB_IMAGES_URL),
        }),
    )
}

/// Whether a URL is one of the preview's own (either origin).
pub fn is_own_origin(url: &Url) -> bool {
    is_page_origin(url) || is_app_origin(url)
}

fn is_page_origin(url: &Url) -> bool {
    has_origin(url, PAGE_HOST)
}

fn is_app_origin(url: &Url) -> bool {
    has_origin(url, APP_HOST)
}

/// `https://host`, on the default port. Hosts come lower-cased from the parser.
fn has_origin(url: &Url, host: &str) -> bool {
    url.scheme() == "https" && url.host_str() == Some(host) && url.port().is_none()
}

fn decoded_path(url: &Url) -> String {
    percent_decode_str(url.path()).decode_utf8_lossy().into_owned()
}

/// What `Uri.EscapeDataString` leaves alone: RFC 3986's unreserved characters.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

fn escape_path(path: &str) -> String {
    path.split('/').map(|s| utf8_percent_encode(s, SEGMENT).to_string()).collect::<Vec<_>>().join("/")
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The name without its extension, as `Path.GetFileNameWithoutExtension` gives it.
fn file_stem(path: &Path) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(dot) => name[..dot].to_owned(),
        None => name,
    }
}

fn too_large(max: u64) -> PreviewError {
    PreviewError::Failed(format!("This file is larger than {} MB, too large to preview.", max / (1024 * 1024)))
}

/// Reads the whole file, shared so the user can still rename, move or save it
/// (Rust's default share mode is read, write and delete).
fn read_file(path: &Path, max: u64) -> Result<Vec<u8>, PreviewError> {
    let mut file = std::fs::File::open(path).map_err(|e| PreviewError::Failed(e.to_string()))?;
    if file.metadata().map(|m| m.len() > max).unwrap_or(false) {
        return Err(too_large(max));
    }
    read_capped(&mut file, max).map_err(|e| PreviewError::Failed(e.to_string()))?.ok_or_else(|| too_large(max))
}

/// Reads at most `max` bytes, counting what is actually read: a file can grow
/// while it is read. `None` when there is more.
pub fn read_capped(reader: &mut impl Read, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut buffer = Vec::new();
    let read = reader.take(max + 1).read_to_end(&mut buffer)?;
    Ok(if read as u64 > max { None } else { Some(buffer) })
}

/// Serves image and media files for a plain Markdown file. Paths are relative
/// to the volume root (`C:\` or `\\server\share\`) so that `../` links keep
/// working; only the file types [`media_types::for_asset`] allows are served,
/// so a page cannot pull other files into view.
#[derive(Debug)]
pub struct FolderAssetSource {
    root: String,
}

impl FolderAssetSource {
    /// The source for an absolute file path, and that path below the root with
    /// forward slashes.
    pub fn new(full: &Path) -> Option<(Self, String)> {
        let mut components = full.components();
        let Some(Component::Prefix(prefix)) = components.next() else { return None };
        let mut root = prefix.as_os_str().to_string_lossy().into_owned();
        if !root.ends_with('\\') {
            root.push('\\');
        }
        let mut segments = Vec::new();
        for c in components {
            match c {
                Component::Normal(s) => segments.push(s.to_string_lossy().into_owned()),
                Component::ParentDir => {
                    segments.pop();
                }
                _ => {}
            }
        }
        Some((FolderAssetSource { root }, segments.join("/")))
    }

    /// The bytes at `relative_path` (below the root), or `None`.
    pub fn read(&self, relative_path: &str) -> Option<Vec<u8>> {
        media_types::for_asset(relative_path)?;
        // Normalized here, as GetFullPath does, and kept below the root: `..`
        // stops at the root. No drive letters, streams or devices in a segment.
        let mut segments: Vec<&str> = Vec::new();
        for segment in relative_path.split(['/', '\\']) {
            match segment {
                "" | "." => {}
                ".." => {
                    segments.pop();
                }
                s if s.contains(|c: char| c == ':' || c.is_control()) => return None,
                s => segments.push(s),
            }
        }
        if segments.is_empty() {
            return None;
        }
        let full = format!("{}{}", self.root, segments.join("\\"));
        let metadata = std::fs::metadata(&full).ok()?;
        if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
            return None;
        }
        let mut file = std::fs::File::open(&full).ok()?;
        read_capped(&mut file, MAX_ASSET_BYTES).ok().flatten()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::archive_check::test_zip;
    use serde_json::json;
    use std::path::PathBuf;

    const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 1, 2, 3];

    /// The settings the page's script reads.
    pub fn config(page: &str) -> serde_json::Value {
        const START: &str = "<script id=\"mdz-preview-config\" type=\"application/json\">";
        let from = page.find(START).unwrap() + START.len();
        let to = from + page[from..].find("</script>").unwrap();
        serde_json::from_str(&page[from..to]).unwrap()
    }

    /// A folder of its own under %TEMP%, removed afterwards.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "mdz-prev-content-{}-{nanos}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        fn archive(&self, entries: &[(&str, &[u8])], manifest: Option<serde_json::Value>) -> PathBuf {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let path = self.0.join(format!("a{}.mdz", N.fetch_add(1, Ordering::Relaxed)));
            std::fs::write(&path, test_zip::build(entries, manifest)).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn url(path: &str) -> Url {
        Url::parse(&format!("{ORIGIN}{path}")).unwrap()
    }

    fn app(path: &str) -> Url {
        Url::parse(&format!("{APP_ORIGIN}{path}")).unwrap()
    }

    fn page_of(content: &PreviewContent) -> String {
        String::from_utf8(content.handle_str(content.document_url()).body.into_owned()).unwrap()
    }

    // ---- .mdz ----

    #[test]
    fn mdz_page_runs_the_view_over_the_file_with_csp() {
        let dir = TempDir::new();
        let path = dir.archive(
            &[("docs/start.md", b"# Start"), ("docs/pic.png", PNG)],
            Some(json!({ "spec": { "version": "1.1.0" }, "entryPoint": "docs/start.md" })),
        );
        let content = PreviewContent::for_mdz(&path).unwrap();

        let response = content.handle_str(content.document_url());
        assert_eq!(response.status, 200);
        assert_eq!(response.header("Content-Security-Policy"), Some(CONTENT_SECURITY_POLICY));

        let page = String::from_utf8(response.body.into_owned()).unwrap();
        assert!(page.contains(&format!("<script src=\"{APP_ORIGIN}/preview.js\" defer></script>")));
        let config = config(&page);
        assert_eq!(config["file"], format!("{APP_ORIGIN}{FILE_PATH}"));
        assert_eq!(config["fileName"], path.file_name().unwrap().to_str().unwrap());
        assert_eq!(config["project"], false);
        assert_eq!(config["mermaid"], format!("{APP_ORIGIN}/mermaid.min.js"));
    }

    #[test]
    fn mdz_file_is_served_from_memory_to_the_page_only() {
        let dir = TempDir::new();
        let path = dir.archive(&[("index.md", b"# A"), ("a.png", PNG)], None);
        let content = PreviewContent::for_mdz(&path).unwrap();

        let file = content.handle(&app(FILE_PATH));
        assert_eq!(file.status, 200);
        assert_eq!(&*file.body, std::fs::read(&path).unwrap().as_slice());
        assert_eq!(file.header("Access-Control-Allow-Origin"), Some(ORIGIN));
        assert_eq!(file.header("X-Content-Type-Options"), Some("nosniff"));
    }

    #[test]
    fn mdz_project_is_marked_for_the_view() {
        let dir = TempDir::new();
        let path = dir.archive(
            &[("a.md", b"# A"), ("b.md", b"# B")],
            Some(json!({ "spec": { "version": "1.1.0" }, "mode": "project" })),
        );
        let content = PreviewContent::for_mdz(&path).unwrap();
        assert_eq!(config(&page_of(&content))["project"], true);
    }

    #[test]
    fn mdz_unknown_mode_is_refused_before_anything_is_shown() {
        let dir = TempDir::new();
        let path =
            dir.archive(&[("index.md", b"# A")], Some(json!({ "spec": { "version": "1.1.0" }, "mode": "slides" })));
        assert!(matches!(PreviewContent::for_mdz(&path), Err(PreviewError::UnsupportedMode(_))));
    }

    #[test]
    fn mdz_archive_entries_are_not_served_natively() {
        // The view reads the archive itself; the origin serves nothing from it.
        let dir = TempDir::new();
        let path = dir.archive(&[("index.md", b"# A"), ("a.png", PNG), ("notes.txt", b"x")], None);
        let content = PreviewContent::for_mdz(&path).unwrap();
        assert_eq!(content.handle(&url("/a.png")).status, 404);
        assert_eq!(content.handle(&url("/notes.txt")).status, 404);
        assert_eq!(content.handle(&url("/index.md")).status, 404);
    }

    #[test]
    fn mdz_extracts_nothing_to_disk() {
        let dir = TempDir::new();
        let path = dir.archive(&[("index.md", b"![x](a.png)"), ("a.png", PNG)], None);
        let list = || -> std::collections::HashSet<PathBuf> {
            std::fs::read_dir(std::env::temp_dir()).unwrap().filter_map(|e| e.ok().map(|e| e.path())).collect()
        };
        let before = list();
        {
            let content = PreviewContent::for_mdz(&path).unwrap();
            content.handle_str(content.document_url());
            content.handle(&app(FILE_PATH));
            content.handle(&app("/preview.js"));
        }
        // Other tests come and go in the temp folder; leave theirs out.
        let added: Vec<_> = list()
            .into_iter()
            .filter(|p| !before.contains(p) && !p.file_name().unwrap().to_string_lossy().starts_with("mdz-prev-"))
            .collect();
        assert!(added.is_empty(), "{added:?}");
    }

    #[test]
    fn mdz_archive_stays_renameable_while_previewed() {
        let dir = TempDir::new();
        let path = dir.archive(&[("index.md", b"# A")], None);
        let _content = PreviewContent::for_mdz(&path).unwrap();
        let moved = path.with_extension("moved");
        std::fs::rename(&path, &moved).unwrap();
        assert!(moved.exists());
    }

    #[test]
    fn mdz_too_large_is_refused() {
        assert_eq!(
            read_file(Path::new(file!()), 10),
            Err(PreviewError::Failed("This file is larger than 0 MB, too large to preview.".to_owned()))
        );
    }

    #[test]
    fn scripts_are_served_from_the_dll() {
        let dir = TempDir::new();
        let content = PreviewContent::for_mdz(&dir.archive(&[("index.md", b"# A")], None)).unwrap();

        let view = content.handle(&app("/preview.js"));
        assert_eq!(view.status, 200);
        assert!(view.content_type.unwrap().starts_with("text/javascript"));
        assert!(view.body.len() > 100_000);
        assert_eq!(content.handle(&app("/mermaid.min.js")).status, 200);
        assert_eq!(content.handle(&app("/math.min.js")).status, 200);
        assert_eq!(content.handle(&app("/other.js")).status, 404);
        // Not from the page's origin, where a folder could have the same name.
        assert_eq!(content.handle(&url("/preview.js")).status, 404);
    }

    #[test]
    fn read_capped_stops_at_limit() {
        assert_eq!(read_capped(&mut &[0u8; 101][..], 100).unwrap(), None);
        assert_eq!(read_capped(&mut &[0u8; 100][..], 100).unwrap().unwrap().len(), 100);
    }

    #[test]
    fn other_origins_are_refused() {
        let dir = TempDir::new();
        let content = PreviewContent::for_mdz(&dir.archive(&[("index.md", b"# A"), ("a.png", PNG)], None)).unwrap();
        for other in [
            "https://example.com/a.png",
            "http://preview.mdzip.invalid/a.png",
            "http://app.mdzip.invalid/preview.js",
            "https://preview.mdzip.invalid:8443/a.png",
            "file:///C:/Windows/win.ini",
        ] {
            assert_eq!(content.handle_str(other).status, 403, "{other}");
        }
        // Host names are matched whatever their case, as URLs are.
        assert_eq!(content.handle_str("https://APP.mdzip.invalid/preview.js").status, 200);
        assert_eq!(content.handle_str("not a url").status, 404);
    }

    #[test]
    fn page_headers() {
        let content = PreviewContent::for_message("h", "d");
        let response = content.handle_str(content.document_url());
        assert_eq!(content.document_url(), "https://preview.mdzip.invalid/message.html");
        assert_eq!(
            response.header_block(),
            format!(
                "Content-Type: text/html; charset=utf-8\r\nContent-Security-Policy: {CONTENT_SECURITY_POLICY}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff"
            )
        );
        assert_eq!(content.handle(&app(FILE_PATH)).status, 404);
    }

    // ---- .md ----

    #[test]
    fn markdown_images_beside_and_above_the_file_are_served() {
        let dir = TempDir::new();
        let notes = dir.0.join("notes");
        std::fs::create_dir_all(notes.join("pics")).unwrap();
        std::fs::create_dir_all(dir.0.join("shared")).unwrap();
        std::fs::write(notes.join("pics").join("a.png"), PNG).unwrap();
        std::fs::write(dir.0.join("shared").join("b.png"), PNG).unwrap();
        std::fs::write(notes.join("secret.txt"), "no").unwrap();
        let md = notes.join("read me.md");
        std::fs::write(&md, "# Notes\n\n![a](pics/a.png) ![b](../shared/b.png)").unwrap();

        let content = PreviewContent::for_markdown_file(&md).unwrap();
        let doc = Url::parse(content.document_url()).unwrap();
        assert!(doc.as_str().ends_with("/notes/read%20me.md"), "{doc}");
        assert!(content.is_document(&doc));
        assert!(content.is_document(&doc.join("#section").unwrap()));

        assert_eq!(&*content.handle(&app(FILE_PATH)).body, std::fs::read(&md).unwrap().as_slice());
        assert_eq!(&*content.handle(&doc.join("pics/a.png").unwrap()).body, PNG);
        assert_eq!(&*content.handle(&doc.join("../shared/b.png").unwrap()).body, PNG);
        assert_eq!(content.handle(&doc.join("secret.txt").unwrap()).status, 404);
        assert_eq!(content.handle(&doc.join("../shared/nothing.png").unwrap()).status, 404);
        // Encoded separators and dots don't leave the folder rules either.
        assert_eq!(content.handle(&doc.join("..%5Cshared%5Cb.png").unwrap()).body.as_ref(), PNG);
        assert_eq!(content.handle(&doc.join("secret.txt%3A.png").unwrap()).status, 404);
    }

    #[test]
    fn markdown_view_is_told_it_is_markdown() {
        for (name, expected) in [
            ("notes.md", "notes.md"),
            ("notes.markdown", "notes.markdown"),
            ("notes.MD", "notes.MD"),
            ("notes.mdown", "notes.md"),
            ("notes.mdtext", "notes.md"),
        ] {
            let dir = TempDir::new();
            let md = dir.0.join(name);
            std::fs::write(&md, "# A").unwrap();
            let content = PreviewContent::for_markdown_file(&md).unwrap();
            assert_eq!(config(&page_of(&content))["fileName"], expected, "{name}");
        }
    }

    #[test]
    fn markdown_other_markdown_files_are_not_served() {
        let dir = TempDir::new();
        let md = dir.0.join("a.md");
        std::fs::write(&md, "[b](b.md)").unwrap();
        std::fs::write(dir.0.join("b.md"), "# B").unwrap();
        let content = PreviewContent::for_markdown_file(&md).unwrap();
        let doc = Url::parse(content.document_url()).unwrap();
        assert_eq!(content.handle(&doc.join("b.md").unwrap()).status, 404);
    }

    #[test]
    fn folder_source_roots() {
        let (source, path) = FolderAssetSource::new(Path::new(r"C:\a\b\c.md")).unwrap();
        assert_eq!(source.root, r"C:\");
        assert_eq!(path, "a/b/c.md");
        let (source, path) = FolderAssetSource::new(Path::new(r"\\server\share\x\y.md")).unwrap();
        assert_eq!(source.root, r"\\server\share\");
        assert_eq!(path, "x/y.md");
        assert!(FolderAssetSource::new(Path::new("relative.md")).is_none());
    }

    // ---- CSP ----

    #[test]
    fn csp_runs_only_the_previews_own_scripts() {
        let csp = CONTENT_SECURITY_POLICY;
        assert!(csp.starts_with("default-src 'none'"));
        assert!(csp.contains(&format!("script-src {APP_ORIGIN};")));
        assert!(!csp.contains("unsafe-eval"));
        let script_src = csp.split("script-src").nth(1).unwrap().split(';').next().unwrap();
        assert!(!script_src.contains("'unsafe-inline'"));
        assert!(csp.contains(&format!("connect-src {APP_ORIGIN};")));
        assert!(!csp.contains("https:;"));
        assert!(!csp.contains('*'));
    }

    #[test]
    fn csp_is_the_csharp_handlers() {
        assert_eq!(
            CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src https://app.mdzip.invalid; style-src 'unsafe-inline' https://preview.mdzip.invalid https://app.mdzip.invalid; img-src https://preview.mdzip.invalid https://app.mdzip.invalid data: blob:; font-src https://preview.mdzip.invalid https://app.mdzip.invalid data:; media-src https://preview.mdzip.invalid blob:; connect-src https://app.mdzip.invalid; worker-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'"
        );
    }
}
