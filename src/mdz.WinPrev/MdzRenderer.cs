using System.IO.Compression;
using System.Text;
using MDZip.Core;
using MDZip.Core.Models;

namespace MDZip.WinPrev;

/// <summary>
/// Renders Markdown from an .mdz archive to complete HTML documents.
/// </summary>
/// <remarks>
/// <para><b>Document mode</b> (the default): the entry point is the page.</para>
/// <para><b>Project mode</b>: each Markdown file is a document of its own (MDZip
/// spec 5.7.3); the preview opens the entry point and puts a list of the
/// archive's documents above it, linking to each. Files are never merged. An
/// archive with no entry point opens on the list alone.</para>
/// <para>Any other <c>mode</c> value, including wrong casing such as
/// <c>"PROJECT"</c>, is refused with <see cref="UnsupportedModeException"/>:
/// the spec forbids falling back to document mode silently.</para>
/// </remarks>
internal sealed class MdzRenderer
{
    /// <summary>Entry points larger than this (inflated) are not previewed.</summary>
    internal const long MaxEntryPointBytes = 16L * 1024 * 1024;

    /// <summary>The page shown for a project with no entry point.</summary>
    internal const string DocumentListPath = "~documents.html";

    /// <summary>
    /// Renders the archive's opening page to a self-contained HTML string.
    /// </summary>
    /// <param name="mdzFilePath">Absolute path to the .mdz file.</param>
    /// <param name="assetBaseDir">
    /// Optional directory emitted as a <c>file:///</c> <c>&lt;base&gt;</c>. The preview
    /// handler no longer uses it: it serves assets from the archive in memory, with
    /// the page's URL placing relative links (see <see cref="Preview.PreviewContent"/>).
    /// </param>
    /// <exception cref="UnsupportedModeException">The manifest's mode is not one the spec defines.</exception>
    public string Render(string mdzFilePath, string? assetBaseDir = null)
    {
        var baseHref = assetBaseDir is not null
            ? $"file:///{assetBaseDir.Replace('\\', '/').TrimEnd('/')}/"
            : null;
        return RenderDocument(mdzFilePath, baseHref).Html;
    }

    /// <summary>
    /// Renders the opening page and returns its path inside the archive with the
    /// HTML, so the page can be served at a URL under which its relative links
    /// resolve as they do in the archive.
    /// </summary>
    public (string Html, string DocumentPath) RenderDocument(string mdzFilePath, string? baseHref = null)
    {
        var manifest = MdzArchive.ReadManifest(mdzFilePath);
        var project = IsProject(manifest);
        var entryPoint = MdzArchive.ResolveEntryPoint(mdzFilePath);
        var title = manifest?.Title ?? Path.GetFileNameWithoutExtension(mdzFilePath);

        using var zip = ZipFile.OpenRead(mdzFilePath);

        if (entryPoint is null)
        {
            if (!project)
            {
                throw new InvalidOperationException(
                    "No unambiguous entry point found in the .mdz archive. " +
                    "The archive must contain an 'index.md', a single root-level Markdown file, " +
                    "or a manifest.json with an 'entryPoint' field.");
            }
            var list = DocumentList(MarkdownEntries(zip), current: null, open: true);
            return (HtmlDocument.Build(title, list, baseHref), DocumentListPath);
        }

        var entry = FindEntry(zip, entryPoint)
            ?? throw new InvalidOperationException($"Entry point '{entryPoint}' not found inside the .mdz archive.");
        var body = HtmlDocument.MarkdownToHtml(ReadText(entry));
        if (project)
            body = DocumentList(MarkdownEntries(zip), entry.FullName, open: false) + body;

        return (HtmlDocument.Build(title, body, baseHref), entry.FullName);
    }

    /// <summary>
    /// Renders another Markdown file in the archive as a page of its own (a link
    /// the user followed), or null if there is no such file.
    /// </summary>
    public string? RenderPage(string mdzFilePath, string entryPath)
    {
        if (!IsMarkdown(entryPath))
            return null;

        var manifest = MdzArchive.ReadManifest(mdzFilePath);
        var project = IsProject(manifest);
        using var zip = ZipFile.OpenRead(mdzFilePath);
        if (project && entryPath == DocumentListPath)
            return null;
        var entry = FindEntry(zip, entryPath);
        if (entry is null)
            return null;

        var body = HtmlDocument.MarkdownToHtml(ReadText(entry));
        if (project)
            body = DocumentList(MarkdownEntries(zip), entry.FullName, open: false) + body;
        var title = (manifest?.Title is { } t ? t + " · " : string.Empty) + Path.GetFileNameWithoutExtension(entry.Name);
        return HtmlDocument.Build(title, body);
    }

    public static bool IsMarkdown(string path) =>
        path.EndsWith(".md", StringComparison.OrdinalIgnoreCase) ||
        path.EndsWith(".markdown", StringComparison.OrdinalIgnoreCase);

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    /// <summary>True for project mode, false for document mode; throws for anything else.</summary>
    private static bool IsProject(Manifest? manifest)
    {
        return manifest?.Mode switch
        {
            null or "document" => false,
            "project" => true,
            var other => throw new UnsupportedModeException(
                $"This archive's manifest declares mode \"{other}\", which isn't a mode MDZip defines " +
                "(\"document\" or \"project\", in lower case), so it can't be previewed."),
        };
    }

    private static ZipArchiveEntry? FindEntry(ZipArchive zip, string path) =>
        zip.GetEntry(path)
        ?? zip.Entries.FirstOrDefault(e => string.Equals(e.FullName, path, StringComparison.OrdinalIgnoreCase));

    private static List<string> MarkdownEntries(ZipArchive zip) =>
        zip.Entries
            .Select(e => e.FullName)
            .Where(n => !n.EndsWith('/') && IsMarkdown(n))
            .OrderBy(n => n.Count(c => c == '/'))
            .ThenBy(n => n, StringComparer.OrdinalIgnoreCase)
            .ToList();

    /// <summary>
    /// The project's documents as a collapsible list (no script needed). Links are
    /// root-relative: the archive root is the preview origin's root.
    /// </summary>
    private static string DocumentList(List<string> documents, string? current, bool open)
    {
        var sb = new StringBuilder();
        sb.Append(open ? "<details class=\"mdz-documents\" open>" : "<details class=\"mdz-documents\">");
        sb.Append($"<summary>Project · {documents.Count} document{(documents.Count == 1 ? "" : "s")}</summary><ul>");
        foreach (var doc in documents)
        {
            var href = "/" + string.Join('/', doc.Split('/').Select(Uri.EscapeDataString));
            var label = HtmlDocument.Encode(doc);
            sb.Append(doc == current
                ? $"<li><strong>{label}</strong></li>"
                : $"<li><a href=\"{HtmlDocument.Encode(href)}\">{label}</a></li>");
        }
        sb.Append("</ul></details>\n");
        return sb.ToString();
    }

    private static string ReadText(ZipArchiveEntry entry)
    {
        using var stream = entry.Open();
        var bytes = Preview.ZipAssetSource.ReadCapped(stream, MaxEntryPointBytes)
            ?? throw new InvalidOperationException(
                $"'{entry.FullName}' is larger than {MaxEntryPointBytes / (1024 * 1024)} MB, too large to preview.");
        using var reader = new StreamReader(new MemoryStream(bytes), Encoding.UTF8);
        return reader.ReadToEnd();
    }
}
