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
/// What one preview shows, and the answer to every request its page makes. The
/// page is a shell running MDZip's own reading view (Web/preview.js, embedded in
/// this DLL), which renders the file the way MDZip Studio does. Everything is
/// answered from memory: the page and scripts from this DLL, the file's bytes
/// from one read of it, an .md file's images from its folder. Nothing is
/// written to disk.
/// </summary>
internal sealed class PreviewContent : IDisposable
{
    /// <summary>
    /// The page's origin, which also serves a plain Markdown file's images.
    /// <c>.invalid</c> never resolves (RFC 2606), and every request is answered
    /// by <see cref="Handle"/> before any lookup would happen.
    /// </summary>
    public const string Origin = "https://preview.mdzip.invalid";

    /// <summary>The scripts' and the file's origin, apart from the page's paths.</summary>
    public const string AppOrigin = "https://app.mdzip.invalid";

    /// <summary>Where the page fetches the file from.</summary>
    public const string FilePath = "/file";

    /// <summary>Larger .mdz files are not previewed: the whole file is read into memory.</summary>
    internal const long MaxMdzBytes = 128L * 1024 * 1024;

    /// <summary>Larger Markdown files are not previewed.</summary>
    internal const long MaxMarkdownBytes = 16L * 1024 * 1024;

    /// <summary>
    /// Sent with the page. Only the preview's own scripts run (no inline script,
    /// so none inside a document can, besides the view's own sanitizing); images,
    /// styles and fonts come from the two origins or inline; nothing is fetched
    /// from anywhere else, and no frame, object, worker or form is allowed.
    /// </summary>
    public const string ContentSecurityPolicy =
        "default-src 'none'; " +
        "script-src " + AppOrigin + "; " +
        "style-src 'unsafe-inline' " + Origin + " " + AppOrigin + "; " +
        "img-src " + Origin + " " + AppOrigin + " data: blob:; " +
        "font-src " + Origin + " " + AppOrigin + " data:; " +
        "media-src " + Origin + " blob:; " +
        "connect-src " + AppOrigin + "; " +
        "worker-src 'none'; object-src 'none'; frame-src 'none'; " +
        "form-action 'none'; base-uri 'none'";

    private readonly byte[] _html;
    private readonly byte[]? _file;
    private readonly IAssetSource? _assets;
    private readonly string _documentPath;

    /// <param name="html">The page.</param>
    /// <param name="documentPath">Its path below <see cref="Origin"/>.</param>
    /// <param name="file">The file the page shows, served at <see cref="FilePath"/>.</param>
    /// <param name="assets">Where a plain Markdown file's images come from.</param>
    private PreviewContent(string html, string documentPath, byte[]? file, IAssetSource? assets)
    {
        _html = Encoding.UTF8.GetBytes(html);
        _documentPath = "/" + documentPath.TrimStart('/');
        _file = file;
        _assets = assets;
        DocumentUrl = new Uri(Origin + EscapePath(_documentPath));
    }

    /// <summary>The URL to navigate to.</summary>
    public Uri DocumentUrl { get; }

    /// <summary>A message page with no assets.</summary>
    public static PreviewContent ForMessage(string heading, string detail) =>
        new(HtmlDocument.Message(heading, detail), "message.html", file: null, assets: null);

    /// <summary>An .mdz archive. The view reads it in memory, images included.</summary>
    /// <exception cref="UnsupportedModeException">The manifest's mode is not one the spec defines.</exception>
    public static PreviewContent ForMdz(string mdzFilePath)
    {
        var project = MdzArchiveCheck.Inspect(mdzFilePath);
        var bytes = ReadFile(mdzFilePath, MaxMdzBytes);
        var fileName = Path.GetFileName(mdzFilePath);
        var html = Page(Path.GetFileNameWithoutExtension(mdzFilePath), fileName, project);
        return new PreviewContent(html, "preview.html", bytes, assets: null);
    }

    /// <summary>A plain Markdown file, with images read from its folder.</summary>
    public static PreviewContent ForMarkdownFile(string markdownFilePath)
    {
        var fullPath = Path.GetFullPath(markdownFilePath);
        var bytes = ReadFile(fullPath, MaxMarkdownBytes);
        // The view tells Markdown from an archive by the name's extension, and
        // knows .md and .markdown; the others are Markdown all the same.
        var name = Path.GetFileName(fullPath);
        var ext = Path.GetExtension(name);
        if (!ext.Equals(".md", StringComparison.OrdinalIgnoreCase) && !ext.Equals(".markdown", StringComparison.OrdinalIgnoreCase))
            name = Path.GetFileNameWithoutExtension(name) + ".md";
        var html = Page(Path.GetFileNameWithoutExtension(fullPath), name, project: false);
        // Served at its path below the volume root, so the view's relative image
        // links (and ../ ones) resolve against the real folders; FolderAssetSource
        // serves only image and media files.
        var source = new FolderAssetSource(fullPath);
        return new PreviewContent(html, source.VirtualPathOf(fullPath), bytes, source);
    }

    private static string Page(string title, string fileName, bool project) =>
        HtmlDocument.Shell(title, AppOrigin + "/" + WebAssets.PreviewScript, new
        {
            file = AppOrigin + FilePath,
            fileName,
            project,
            mermaid = AppOrigin + "/" + WebAssets.MermaidScript,
        });

    /// <summary>Answers one request from the page.</summary>
    public PreviewResponse Handle(Uri uri)
    {
        if (IsAppOrigin(uri))
            return HandleApp(Uri.UnescapeDataString(uri.AbsolutePath));

        if (!IsPageOrigin(uri))
            return PreviewResponse.Blocked();

        var path = Uri.UnescapeDataString(uri.AbsolutePath);

        if (string.Equals(path, _documentPath, StringComparison.Ordinal))
            return PageResponse(_html);

        var contentType = MediaTypes.ForAsset(path);
        if (contentType is null || _assets is null)
            return PreviewResponse.NotFound();

        var bytes = _assets.Read(path.TrimStart('/'));
        return bytes is null ? PreviewResponse.NotFound() : Ok(contentType, bytes);
    }

    private PreviewResponse HandleApp(string path)
    {
        if (path == FilePath)
        {
            if (_file is null)
                return PreviewResponse.NotFound();
            // The page fetches it from the other origin.
            var response = Ok("application/octet-stream", _file);
            return response with
            {
                Headers = new Dictionary<string, string>(response.Headers) { ["Access-Control-Allow-Origin"] = Origin },
            };
        }

        var script = WebAssets.Read(path.TrimStart('/'));
        return script is null ? PreviewResponse.NotFound() : Ok("text/javascript; charset=utf-8", script);
    }

    /// <summary>Whether a URL is the page (its fragment aside).</summary>
    public bool IsDocument(Uri uri) =>
        IsPageOrigin(uri) &&
        string.Equals(Uri.UnescapeDataString(uri.AbsolutePath), _documentPath, StringComparison.Ordinal);

    private static PreviewResponse Ok(string contentType, byte[] bytes) =>
        new(200, "OK", contentType, bytes)
        {
            Headers = new Dictionary<string, string>
            {
                ["Cache-Control"] = "no-store",
                ["X-Content-Type-Options"] = "nosniff",
            },
        };

    private static PreviewResponse PageResponse(byte[] html) =>
        new(200, "OK", "text/html; charset=utf-8", html)
        {
            Headers = new Dictionary<string, string>
            {
                ["Content-Security-Policy"] = ContentSecurityPolicy,
                ["Cache-Control"] = "no-store",
                ["X-Content-Type-Options"] = "nosniff",
            },
        };

    /// <summary>Reads the whole file, shared so the user can still rename, move or save it.</summary>
    private static byte[] ReadFile(string path, long max)
    {
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        if (stream.Length > max)
            throw new InvalidOperationException($"This file is larger than {max / (1024 * 1024)} MB, too large to preview.");
        return ReadCapped(stream, max)
            ?? throw new InvalidOperationException($"This file is larger than {max / (1024 * 1024)} MB, too large to preview.");
    }

    /// <summary>
    /// Reads at most <paramref name="max"/> bytes, counting what is actually
    /// read: a file can grow while it is read.
    /// </summary>
    internal static byte[]? ReadCapped(Stream stream, long max)
    {
        using var buffer = new MemoryStream();
        var chunk = new byte[81920];
        int read;
        while ((read = stream.Read(chunk, 0, chunk.Length)) > 0)
        {
            if (buffer.Length + read > max)
                return null;
            buffer.Write(chunk, 0, read);
        }
        return buffer.ToArray();
    }

    /// <summary>Whether a URL is one of the preview's own (either origin).</summary>
    public static bool IsOwnOrigin(Uri uri) => IsPageOrigin(uri) || IsAppOrigin(uri);

    private static bool IsPageOrigin(Uri uri) => HasOrigin(uri, Origin);

    private static bool IsAppOrigin(Uri uri) => HasOrigin(uri, AppOrigin);

    private static bool HasOrigin(Uri uri, string origin) =>
        uri.IsAbsoluteUri &&
        string.Equals(uri.GetLeftPart(UriPartial.Authority), origin, StringComparison.OrdinalIgnoreCase);

    public void Dispose() => _assets?.Dispose();

    private static string EscapePath(string path) =>
        string.Join('/', path.Split('/').Select(Uri.EscapeDataString));
}
