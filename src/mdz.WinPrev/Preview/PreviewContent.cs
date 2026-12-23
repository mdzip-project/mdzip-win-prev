using System.Text;

namespace MDZip.WinPrev.Preview;

/// <summary>A response to one request from the preview page.</summary>
internal sealed record PreviewResponse(int StatusCode, string ReasonPhrase, string? ContentType, byte[] Body)
{
    public IReadOnlyDictionary<string, string> Headers { get; init; } = new Dictionary<string, string>();

    /// <summary>The headers as one CRLF-separated block, as WebView2 takes them.</summary>
    public string HeaderBlock()
    {
        var lines = new List<string>();
        if (ContentType is not null)
            lines.Add("Content-Type: " + ContentType);
        foreach (var (name, value) in Headers)
            lines.Add($"{name}: {value}");
        return string.Join("\r\n", lines);
    }

    public static PreviewResponse NotFound() => new(404, "Not Found", "text/plain", []);

    public static PreviewResponse Blocked() => new(403, "Forbidden", "text/plain", []);
}

/// <summary>
/// What one preview shows: the rendered page, the virtual URL it is served at, and
/// where its images come from. Everything is answered from memory: the page from
/// a string, an .mdz's assets from the open archive, an .md file's images from
/// its folder. Nothing is written to disk.
/// </summary>
internal sealed class PreviewContent : IDisposable
{
    /// <summary>
    /// The page's origin. <c>.invalid</c> never resolves (RFC 2606), and every
    /// request is answered by <see cref="Handle"/> before any lookup would happen.
    /// </summary>
    public const string Origin = "https://preview.mdzip.invalid";

    /// <summary>
    /// Sent with the page. Only images, styles, fonts and media from the preview's
    /// own origin (or inline <c>data:</c>) may load; no script, frame, object, form
    /// or remote request. Scripts are also switched off in WebView2 itself.
    /// </summary>
    public const string ContentSecurityPolicy =
        "default-src 'none'; " +
        "img-src " + Origin + " data:; " +
        "style-src 'unsafe-inline' " + Origin + "; " +
        "font-src " + Origin + " data:; " +
        "media-src " + Origin + "; " +
        "script-src 'none'; object-src 'none'; frame-src 'none'; " +
        "form-action 'none'; base-uri 'none'";

    private readonly byte[] _html;
    private readonly IAssetSource? _assets;
    private readonly string _documentPath;
    private readonly Func<string, string?>? _renderPage;

    /// <param name="html">The opening page.</param>
    /// <param name="documentPath">Its path below the origin.</param>
    /// <param name="assets">Where images and other assets come from.</param>
    /// <param name="renderPage">
    /// Renders another Markdown file (a path below the origin, no leading slash) as a
    /// page of its own, or returns null; for links between an archive's documents.
    /// </param>
    public PreviewContent(string html, string documentPath, IAssetSource? assets, Func<string, string?>? renderPage = null)
    {
        _html = Encoding.UTF8.GetBytes(html);
        _documentPath = "/" + documentPath.TrimStart('/');
        _assets = assets;
        _renderPage = renderPage;
        DocumentUrl = new Uri(Origin + EscapePath(_documentPath));
    }

    /// <summary>The URL to navigate to.</summary>
    public Uri DocumentUrl { get; }

    /// <summary>A message page with no assets.</summary>
    public static PreviewContent ForMessage(string heading, string detail) =>
        new(HtmlDocument.Message(heading, detail), "message.html", assets: null);

    /// <summary>The entry point of an .mdz archive, with its assets read from the archive.</summary>
    public static PreviewContent ForMdz(string mdzFilePath)
    {
        var renderer = new MdzRenderer();
        var (html, documentPath) = renderer.RenderDocument(mdzFilePath);
        // Served at the entry point's own path inside the archive, so its relative
        // links resolve as they would in the archive. Its links to the archive's
        // other Markdown files open them as pages of their own.
        return new PreviewContent(html, documentPath, new ZipAssetSource(mdzFilePath),
            path => renderer.RenderPage(mdzFilePath, path));
    }

    /// <summary>A plain Markdown file, with images read from its folder.</summary>
    public static PreviewContent ForMarkdownFile(string markdownFilePath)
    {
        var fullPath = Path.GetFullPath(markdownFilePath);
        var html = MarkdownFileRenderer.Render(fullPath);
        // Served at its path below the volume root so that ../ links climb the
        // real folders; FolderAssetSource serves only image and media files.
        var source = new FolderAssetSource(fullPath);
        return new PreviewContent(html, source.VirtualPathOf(fullPath), source);
    }

    /// <summary>Answers one request from the page.</summary>
    public PreviewResponse Handle(Uri uri)
    {
        if (!IsOwnOrigin(uri))
            return PreviewResponse.Blocked();

        var path = Uri.UnescapeDataString(uri.AbsolutePath);

        if (string.Equals(path, _documentPath, StringComparison.Ordinal))
            return Page(_html);

        if (IsPagePath(path))
        {
            var page = _renderPage!(path.TrimStart('/'));
            return page is null ? PreviewResponse.NotFound() : Page(Encoding.UTF8.GetBytes(page));
        }

        var contentType = MediaTypes.ForAsset(path);
        if (contentType is null || _assets is null)
            return PreviewResponse.NotFound();

        var bytes = _assets.Read(path.TrimStart('/'));
        if (bytes is null)
            return PreviewResponse.NotFound();

        return new PreviewResponse(200, "OK", contentType, bytes)
        {
            Headers = new Dictionary<string, string>
            {
                ["Cache-Control"] = "no-store",
                ["X-Content-Type-Options"] = "nosniff",
            },
        };
    }

    /// <summary>Whether a URL is the opening page (its fragment aside).</summary>
    public bool IsDocument(Uri uri) =>
        IsOwnOrigin(uri) &&
        string.Equals(Uri.UnescapeDataString(uri.AbsolutePath), _documentPath, StringComparison.Ordinal);

    /// <summary>Whether a URL is another Markdown page this preview can open.</summary>
    public bool IsPage(Uri uri) =>
        IsOwnOrigin(uri) && IsPagePath(Uri.UnescapeDataString(uri.AbsolutePath));

    private bool IsPagePath(string path) => _renderPage is not null && MdzRenderer.IsMarkdown(path);

    private static PreviewResponse Page(byte[] html) =>
        new(200, "OK", "text/html; charset=utf-8", html)
        {
            Headers = new Dictionary<string, string>
            {
                ["Content-Security-Policy"] = ContentSecurityPolicy,
                ["Cache-Control"] = "no-store",
                ["X-Content-Type-Options"] = "nosniff",
            },
        };

    public static bool IsOwnOrigin(Uri uri) =>
        uri.IsAbsoluteUri &&
        string.Equals(uri.GetLeftPart(UriPartial.Authority), Origin, StringComparison.OrdinalIgnoreCase);

    public void Dispose() => _assets?.Dispose();

    private static string EscapePath(string path) =>
        string.Join('/', path.Split('/').Select(Uri.EscapeDataString));
}
