using System.Text.Json;

namespace MDZip.WinPrev;

/// <summary>
/// The preview's HTML pages: the shell that MDZip's reading view runs in, and a
/// short page for an error or informational message.
/// </summary>
internal static class HtmlDocument
{
    /// <summary>
    /// The page the reading view runs in. It loads <paramref name="scriptUrl"/>,
    /// which reads its settings from the JSON block (a data block, never run) and
    /// fetches the file from <c>config.file</c>.
    /// </summary>
    public static string Shell(string title, string scriptUrl, object config)
    {
        // The default encoder escapes <, > and &, so the JSON can't close its
        // script element whatever a file name holds.
        var json = JsonSerializer.Serialize(config);
        return
            "<!DOCTYPE html>\n" +
            "<html lang=\"en\">\n" +
            "<head>\n" +
            "  <meta charset=\"utf-8\">\n" +
            "  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n" +
            // Both palettes, so form controls and scrollbars follow the system theme.
            "  <meta name=\"color-scheme\" content=\"light dark\">\n" +
            $"  <title>{Encode(title)}</title>\n" +
            "  <style>\n" + ShellStyle + "\n  </style>\n" +
            $"  <script id=\"mdz-preview-config\" type=\"application/json\">{json}</script>\n" +
            $"  <script src=\"{Encode(scriptUrl)}\" defer></script>\n" +
            "</head>\n" +
            "<body>\n" +
            "  <div id=\"mdz-preview-host\"></div>\n" +
            "  <div id=\"mdz-preview-loading\"></div>\n" +
            "  <div id=\"mdz-preview-error\" hidden><h2>Preview unavailable</h2><p></p></div>\n" +
            "</body>\n" +
            "</html>\n";
    }

    /// <summary>A short page for an error or informational message.</summary>
    public static string Message(string heading, string detail) =>
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">" +
        "<meta name=\"color-scheme\" content=\"light dark\"><style>" + MessageStyle + "</style></head><body>" +
        $"<h2>{Encode(heading)}</h2><p>{Encode(detail)}</p>" +
        "</body></html>";

    public static string Encode(string text) => System.Net.WebUtility.HtmlEncode(text);

    // The view brings its own styles; this only makes it fill the pane, and
    // gives the page the view's background before it draws (no white flash in
    // dark mode).
    private const string ShellStyle =
        "    html, body { margin: 0; padding: 0; height: 100%; overflow: hidden; background: #ffffff; }\n" +
        "    @media (prefers-color-scheme: dark) { html, body { background: #1e1e1e; } }\n" +
        "    [hidden] { display: none !important; }\n" +
        "    #mdz-preview-host { position: absolute; inset: 0; }\n" +
        "    #mdz-preview-host > .mdzip-root { position: absolute !important; inset: 0 !important; height: auto !important; min-height: 0 !important; }\n" +
        // The view's toolbar keeps a 48px minimum whatever its density; in a
        // pane, let the dense buttons and padding set its height.
        "    #mdz-preview-host .mdzip-root .toolbar { min-height: 0; }\n" +
        "    #mdz-preview-error { position: absolute; inset: 0; padding: 24px; font-family: \"Segoe UI\", sans-serif; }\n" +
        "    #mdz-preview-error h2 { color: #b91c1c; margin: 0 0 8px; } #mdz-preview-error p { color: #374151; line-height: 1.6; }\n" +
        "    @media (prefers-color-scheme: dark) { #mdz-preview-error h2 { color: #f87171; } #mdz-preview-error p { color: #c0c0c0; } }";

    private const string MessageStyle =
        "body { font-family: \"Segoe UI\", sans-serif; padding: 24px; color: #1a1a1a; background: #fff; }" +
        "h2 { color: #b91c1c; margin-bottom: 8px; } p { color: #374151; line-height: 1.6; }" +
        "@media (prefers-color-scheme: dark) { body { color: #d4d4d4; background: #1e1e1e; }" +
        " h2 { color: #f87171; } p { color: #c0c0c0; } }";
}
