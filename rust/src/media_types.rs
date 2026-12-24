//! The file types a preview page may load, by extension (`MediaTypes.cs`).

/// The media type to serve `path` as, or `None` if it isn't served.
pub fn for_asset(path: &str) -> Option<&'static str> {
    let ext = extension(path)?.to_ascii_lowercase();
    Some(match ext.as_str() {
        ".png" => "image/png",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".avif" => "image/avif",
        ".bmp" => "image/bmp",
        ".ico" => "image/x-icon",
        // SVG in <img> never runs script; the page's CSP and WebView2's script
        // switch cover SVG opened any other way.
        ".svg" => "image/svg+xml",
        ".css" => "text/css",
        ".woff" => "font/woff",
        ".woff2" => "font/woff2",
        ".ttf" => "font/ttf",
        ".otf" => "font/otf",
        ".mp4" => "video/mp4",
        ".webm" => "video/webm",
        ".mp3" => "audio/mpeg",
        ".ogg" => "audio/ogg",
        ".wav" => "audio/wav",
        _ => return None,
    })
}

/// The extension of the last path segment, dot included, as .NET's
/// `Path.GetExtension` gives it: `None` when there is none or the name ends
/// with a dot.
pub fn extension(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let dot = name.rfind('.')?;
    if dot + 1 == name.len() { None } else { Some(&name[dot..]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_types_any_case() {
        assert_eq!(for_asset("a/b.PNG"), Some("image/png"));
        assert_eq!(for_asset("x.svg"), Some("image/svg+xml"));
        assert_eq!(for_asset("x.md"), None);
        assert_eq!(for_asset("x.png."), None);
        assert_eq!(for_asset("dir.png/file"), None);
        assert_eq!(for_asset("png"), None);
    }
}
