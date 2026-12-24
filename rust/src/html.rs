//! The preview's HTML pages (`HtmlDocument.cs`): the shell that MDZip's
//! reading view runs in, and a short page for an error or informational message.

/// The page the reading view runs in. It loads `script_url`, which reads its
/// settings from the JSON block (a data block, never run) and fetches the file
/// from `config.file`.
pub fn shell(title: &str, script_url: &str, config: &serde_json::Value) -> String {
    let json = script_safe_json(config);
    let mut page = String::with_capacity(2048 + json.len());
    page.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n");
    page.push_str("  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    // Both palettes, so form controls and scrollbars follow the system theme.
    page.push_str("  <meta name=\"color-scheme\" content=\"light dark\">\n");
    page.push_str(&format!("  <title>{}</title>\n", encode(title)));
    page.push_str("  <style>\n");
    page.push_str(SHELL_STYLE);
    page.push_str("\n  </style>\n");
    page.push_str(&format!("  <script id=\"mdz-preview-config\" type=\"application/json\">{json}</script>\n"));
    page.push_str(&format!("  <script src=\"{}\" defer></script>\n", encode(script_url)));
    page.push_str("</head>\n<body>\n  <div id=\"mdz-preview-host\"></div>\n  <div id=\"mdz-preview-loading\"></div>\n");
    page.push_str("  <div id=\"mdz-preview-error\" hidden><h2>Preview unavailable</h2><p></p></div>\n</body>\n</html>\n");
    page
}

/// A short page for an error or informational message.
pub fn message(heading: &str, detail: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><style>{MESSAGE_STYLE}</style></head><body><h2>{}</h2><p>{}</p></body></html>",
        encode(heading),
        encode(detail)
    )
}

/// HTML-encodes text for an element or an attribute value.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// JSON that can't close its script element whatever a string in it holds:
/// `<`, `>` and `&` only occur inside JSON strings, where `\u` escapes mean
/// the same thing (as System.Text.Json's default encoder writes them).
fn script_safe_json(value: &serde_json::Value) -> String {
    let json = value.to_string();
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            '&' => out.push_str("\\u0026"),
            _ => out.push(c),
        }
    }
    out
}

// The view brings its own styles; this only makes it fill the pane, and gives
// the page the view's background before it draws (no white flash in dark mode).
const SHELL_STYLE: &str = concat!(
    "    html, body { margin: 0; padding: 0; height: 100%; overflow: hidden; background: #ffffff; }\n",
    "    @media (prefers-color-scheme: dark) { html, body { background: #1e1e1e; } }\n",
    "    [hidden] { display: none !important; }\n",
    "    #mdz-preview-host { position: absolute; inset: 0; }\n",
    "    #mdz-preview-host > .mdzip-root { position: absolute !important; inset: 0 !important; height: auto !important; min-height: 0 !important; }\n",
    // The view's toolbar keeps a 48px minimum whatever its density; in a pane,
    // let the dense buttons and padding set its height.
    "    #mdz-preview-host .mdzip-root .toolbar { min-height: 0; }\n",
    "    #mdz-preview-error { position: absolute; inset: 0; padding: 24px; font-family: \"Segoe UI\", sans-serif; }\n",
    "    #mdz-preview-error h2 { color: #b91c1c; margin: 0 0 8px; } #mdz-preview-error p { color: #374151; line-height: 1.6; }\n",
    "    @media (prefers-color-scheme: dark) { #mdz-preview-error h2 { color: #f87171; } #mdz-preview-error p { color: #c0c0c0; } }",
);

const MESSAGE_STYLE: &str = concat!(
    "body { font-family: \"Segoe UI\", sans-serif; padding: 24px; color: #1a1a1a; background: #fff; }",
    "h2 { color: #b91c1c; margin-bottom: 8px; } p { color: #374151; line-height: 1.6; }",
    "@media (prefers-color-scheme: dark) { body { color: #d4d4d4; background: #1e1e1e; }",
    " h2 { color: #f87171; } p { color: #c0c0c0; } }",
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_cannot_close_its_script_element() {
        let page = shell("t", "s.js", &serde_json::json!({ "fileName": "</script><script>alert(1)</script>" }));
        assert!(!page.contains("</script><script>alert"));
        assert_eq!(page.matches("<script src=").count(), 1);
        // And it still says the same thing to JSON.parse.
        let config = crate::content::tests::config(&page);
        assert_eq!(config["fileName"], "</script><script>alert(1)</script>");
    }

    #[test]
    fn message_is_encoded() {
        let page = message("<b>", "a & b");
        assert!(page.contains("<h2>&lt;b&gt;</h2><p>a &amp; b</p>"));
    }
}
