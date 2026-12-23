using System.Text;
using Markdig;

namespace MDZip.WinPrev;

/// <summary>
/// Markdown-to-HTML conversion and the HTML page shell shared by the .mdz and
/// .md previews.
/// </summary>
internal static class HtmlDocument
{
    /// <summary>
    /// Markdig's advanced extensions plus YAML front matter: a leading
    /// <c>---</c> block is read as metadata and not rendered, as PowerToys'
    /// Markdown previewer does (issue #3).
    /// </summary>
    internal static readonly MarkdownPipeline Pipeline = new MarkdownPipelineBuilder()
        .UseAdvancedExtensions()
        .UseYamlFrontMatter()
        .Build();

    public static string MarkdownToHtml(string markdown) => Markdown.ToHtml(markdown, Pipeline);

    /// <summary>Wraps a rendered body in a complete HTML document.</summary>
    /// <param name="baseHref">Optional <c>&lt;base href&gt;</c> value.</param>
    public static string Build(string title, string bodyHtml, string? baseHref = null)
    {
        var sb = new StringBuilder();
        sb.AppendLine("<!DOCTYPE html>");
        sb.AppendLine("<html lang=\"en\">");
        sb.AppendLine("<head>");
        sb.AppendLine("  <meta charset=\"utf-8\">");
        sb.AppendLine("  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
        // Tells WebView2 the page has both palettes, so form controls and
        // scrollbars follow the system theme too.
        sb.AppendLine("  <meta name=\"color-scheme\" content=\"light dark\">");
        if (!string.IsNullOrEmpty(baseHref))
            sb.AppendLine($"  <base href=\"{Encode(baseHref)}\">");
        sb.AppendLine($"  <title>{Encode(title)}</title>");
        sb.AppendLine("  <style>");
        sb.AppendLine(StyleSheet);
        sb.AppendLine("  </style>");
        sb.AppendLine("</head>");
        sb.AppendLine("<body>");
        sb.AppendLine(bodyHtml);
        sb.AppendLine("</body>");
        sb.AppendLine("</html>");
        return sb.ToString();
    }

    /// <summary>A short page for an error or informational message.</summary>
    public static string Message(string heading, string detail) =>
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">" +
        "<meta name=\"color-scheme\" content=\"light dark\"><style>" +
        "body { font-family: \"Segoe UI\", sans-serif; padding: 24px; color: #1a1a1a; background: #fff; }" +
        "h2 { color: #b91c1c; margin-bottom: 8px; } p { color: #374151; line-height: 1.6; }" +
        "@media (prefers-color-scheme: dark) { body { color: #d4d4d4; background: #1e1e1e; }" +
        " h2 { color: #f87171; } p { color: #c0c0c0; } }" +
        "</style></head><body>" +
        $"<h2>{Encode(heading)}</h2><p>{Encode(detail)}</p>" +
        "</body></html>";

    public static string Encode(string text) => System.Net.WebUtility.HtmlEncode(text);

    private const string StyleSheet =
        ":root {\n" +
        "  --bg: #ffffff;\n" +
        "  --fg: #1a1a1a;\n" +
        "  --muted: #6b7280;\n" +
        "  --link: #0066cc;\n" +
        "  --code-bg: #f4f4f4;\n" +
        "  --border: #d1d5db;\n" +
        "  --heading-fg: #111827;\n" +
        "}\n" +
        "@media (prefers-color-scheme: dark) {\n" +
        "  :root {\n" +
        "    --bg: #1e1e1e;\n" +
        "    --fg: #d4d4d4;\n" +
        "    --muted: #9ca3af;\n" +
        "    --link: #4db8ff;\n" +
        "    --code-bg: #2d2d2d;\n" +
        "    --border: #3e3e3e;\n" +
        "    --heading-fg: #e0e0e0;\n" +
        "  }\n" +
        "}\n" +
        "* { box-sizing: border-box; }\n" +
        "html { background: var(--bg); }\n" +
        "body {\n" +
        "  font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, Oxygen, Ubuntu, Cantarell, sans-serif;\n" +
        "  font-size: 15px; line-height: 1.65;\n" +
        "  color: var(--fg); background: var(--bg);\n" +
        "  margin: 0; padding: 16px 24px; max-width: 900px;\n" +
        "}\n" +
        "h1, h2, h3, h4, h5, h6 { color: var(--heading-fg); margin-top: 1.5em; margin-bottom: 0.5em; line-height: 1.3; }\n" +
        "h1 { font-size: 1.9em; border-bottom: 1px solid var(--border); padding-bottom: 0.25em; }\n" +
        // No heading margin above the first thing on the page (or right under
        // the project bar): the body's padding is enough, and the pane is small.
        "body > :first-child { margin-top: 0; }\n" +
        "details.mdz-documents + * { margin-top: 0.5em; }\n" +
        "h2 { font-size: 1.5em; border-bottom: 1px solid var(--border); padding-bottom: 0.2em; }\n" +
        "a { color: var(--link); text-decoration: none; }\n" +
        "a:hover { text-decoration: underline; }\n" +
        "p { margin: 0.75em 0; }\n" +
        "img { max-width: 100%; height: auto; }\n" +
        "pre, code { font-family: \"Cascadia Code\", \"Fira Mono\", Consolas, monospace; font-size: 0.9em; background: var(--code-bg); }\n" +
        "pre { padding: 12px 16px; border-radius: 6px; overflow-x: auto; border: 1px solid var(--border); }\n" +
        "code { padding: 1px 4px; border-radius: 3px; }\n" +
        "pre code { padding: 0; background: transparent; }\n" +
        "blockquote { margin: 1em 0; padding: 0.5em 1em; border-left: 4px solid var(--border); color: var(--muted); }\n" +
        "table { border-collapse: collapse; width: 100%; margin: 1em 0; }\n" +
        "th, td { border: 1px solid var(--border); padding: 8px 12px; text-align: left; }\n" +
        "th { background: var(--code-bg); font-weight: 600; }\n" +
        "ul, ol { padding-left: 2em; margin: 0.75em 0; }\n" +
        "li { margin: 0.25em 0; }\n" +
        "li.task-list-item { list-style: none; }\n" +
        "li.task-list-item input { margin: 0 0.4em 0 -1.4em; }\n" +
        "hr { border: none; border-top: 1px solid var(--border); margin: 2em 0; }\n" +
        "details.mdz-documents { margin: 0 0 1em; padding: 6px 12px; border: 1px solid var(--border); border-radius: 6px; background: var(--code-bg); font-size: 0.9em; }\n" +
        "details.mdz-documents summary { cursor: pointer; color: var(--muted); }\n" +
        "details.mdz-documents ul { margin: 0.5em 0 0.25em; padding-left: 1.5em; }";
}
