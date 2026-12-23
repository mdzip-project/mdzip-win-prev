using System.IO.Compression;
using System.Text;
using System.Text.Json;
using MDZip.WinPrev.Preview;

namespace MDZip.WinPrev.Tests;

/// <summary>
/// The preview's request routing, without a UI: what the WebView2 page gets for
/// each URL it asks for, and where it may navigate.
/// </summary>
public sealed class PreviewContentTests : IDisposable
{
    private static readonly byte[] Png = [0x89, 0x50, 0x4E, 0x47, 1, 2, 3];
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "mdz-prev-content-" + Guid.NewGuid().ToString("N"));

    public PreviewContentTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        if (Directory.Exists(_dir))
            Directory.Delete(_dir, recursive: true);
    }

    private string Archive((string path, byte[] data)[] entries, object? manifest = null)
    {
        var path = Path.Combine(_dir, Guid.NewGuid().ToString("N") + ".mdz");
        using var zip = ZipFile.Open(path, ZipArchiveMode.Create);
        foreach (var (name, data) in entries)
        {
            using var s = zip.CreateEntry(name).Open();
            s.Write(data);
        }
        if (manifest is not null)
        {
            using var s = zip.CreateEntry("manifest.json").Open();
            s.Write(JsonSerializer.SerializeToUtf8Bytes(manifest));
        }
        return path;
    }

    private static byte[] Text(string s) => Encoding.UTF8.GetBytes(s);

    private static Uri Url(string path) => new(PreviewContent.Origin + path);

    // -------------------------------------------------------------------------
    // .mdz
    // -------------------------------------------------------------------------

    [Fact]
    public void Mdz_DocumentIsServedAtEntryPointPathWithCsp()
    {
        var path = Archive([("docs/start.md", Text("# Start")), ("docs/pic.png", Png)],
            new { spec = new { version = "1.1.0" }, entryPoint = "docs/start.md" });
        using var content = PreviewContent.ForMdz(path);

        Assert.Equal(PreviewContent.Origin + "/docs/start.md", content.DocumentUrl.AbsoluteUri);

        var response = content.Handle(content.DocumentUrl);
        Assert.Equal(200, response.StatusCode);
        Assert.StartsWith("text/html", response.ContentType);
        Assert.Contains("Start</h1>", Encoding.UTF8.GetString(response.Body));
        Assert.Equal(PreviewContent.ContentSecurityPolicy, response.Headers["Content-Security-Policy"]);
        Assert.Contains("script-src 'none'", response.HeaderBlock());
    }

    [Fact]
    public void Mdz_ImagesAreServedFromTheArchiveInMemory()
    {
        var path = Archive([("index.md", Text("![x](images/a b.png)")), ("images/a b.png", Png), ("images/c.svg", Text("<svg/>"))]);
        using var content = PreviewContent.ForMdz(path);

        var png = content.Handle(Url("/images/a%20b.png"));
        Assert.Equal(200, png.StatusCode);
        Assert.Equal("image/png", png.ContentType);
        Assert.Equal(Png, png.Body);

        Assert.Equal("image/svg+xml", content.Handle(Url("/images/c.svg")).ContentType);
        Assert.Equal(404, content.Handle(Url("/images/missing.png")).StatusCode);
    }

    [Fact]
    public void Mdz_ExtractsNothingToDisk()
    {
        var path = Archive([("index.md", Text("![x](a.png)")), ("a.png", Png)]);
        var before = Directory.GetFileSystemEntries(_dir).Length;

        using (var content = PreviewContent.ForMdz(path))
        {
            content.Handle(content.DocumentUrl);
            content.Handle(Url("/a.png"));
        }

        Assert.Equal(before, Directory.GetFileSystemEntries(_dir).Length);
    }

    [Fact]
    public void Mdz_NonAssetEntriesAreNotServed()
    {
        var path = Archive([("index.md", Text("# A")), ("manifest-like.json", Text("{}")), ("notes.txt", Text("x"))]);
        using var content = PreviewContent.ForMdz(path);

        Assert.Equal(404, content.Handle(Url("/notes.txt")).StatusCode);
        Assert.Equal(404, content.Handle(Url("/manifest-like.json")).StatusCode);
    }

    [Fact]
    public void Mdz_OtherMarkdownFilesAreRenderedAsPages()
    {
        var path = Archive([("index.md", Text("[next](other.md)")), ("other.md", Text("# Other page"))]);
        using var content = PreviewContent.ForMdz(path);

        Assert.True(content.IsPage(Url("/other.md")));
        var page = content.Handle(Url("/other.md"));
        Assert.Equal(200, page.StatusCode);
        Assert.Contains("Other page</h1>", Encoding.UTF8.GetString(page.Body));
        Assert.Equal(PreviewContent.ContentSecurityPolicy, page.Headers["Content-Security-Policy"]);
        Assert.Equal(404, content.Handle(Url("/missing.md")).StatusCode);
    }

    [Fact]
    public void Mdz_OversizedEntryIsNotServed()
    {
        var path = Path.Combine(_dir, "big.mdz");
        using (var zip = ZipFile.Open(path, ZipArchiveMode.Create))
        {
            using (var s = zip.CreateEntry("index.md").Open())
                s.Write(Text("# Big"));
            using (var s = zip.CreateEntry("big.png", CompressionLevel.SmallestSize).Open())
            {
                var chunk = new byte[1024 * 1024];
                for (var i = 0; i <= ZipAssetSource.MaxEntryBytes / chunk.Length; i++)
                    s.Write(chunk);
            }
        }
        using var content = PreviewContent.ForMdz(path);

        Assert.Equal(404, content.Handle(Url("/big.png")).StatusCode);
    }

    [Fact]
    public void ReadCapped_StopsAtLimitWhateverTheDeclaredSize()
    {
        Assert.Null(ZipAssetSource.ReadCapped(new MemoryStream(new byte[101]), 100));
        Assert.Equal(100, ZipAssetSource.ReadCapped(new MemoryStream(new byte[100]), 100)!.Length);
    }

    [Fact]
    public void Mdz_ArchiveStaysRenameableWhilePreviewed()
    {
        var path = Archive([("index.md", Text("![x](a.png)")), ("a.png", Png)]);
        using var content = PreviewContent.ForMdz(path);
        content.Handle(Url("/a.png")); // opens the archive

        var moved = path + ".moved";
        File.Move(path, moved);
        Assert.True(File.Exists(moved));
    }

    [Fact]
    public void OtherOriginsAreRefused()
    {
        var path = Archive([("index.md", Text("# A")), ("a.png", Png)]);
        using var content = PreviewContent.ForMdz(path);

        Assert.Equal(403, content.Handle(new Uri("https://example.com/a.png")).StatusCode);
        Assert.Equal(403, content.Handle(new Uri("http://preview.mdzip.invalid/a.png")).StatusCode);
        Assert.Equal(403, content.Handle(new Uri("file:///C:/Windows/win.ini")).StatusCode);
    }

    // -------------------------------------------------------------------------
    // .md
    // -------------------------------------------------------------------------

    [Fact]
    public void Markdown_ImagesBesideAndAboveTheFileAreServed()
    {
        var notes = Directory.CreateDirectory(Path.Combine(_dir, "notes")).FullName;
        Directory.CreateDirectory(Path.Combine(notes, "pics"));
        Directory.CreateDirectory(Path.Combine(_dir, "shared"));
        File.WriteAllBytes(Path.Combine(notes, "pics", "a.png"), Png);
        File.WriteAllBytes(Path.Combine(_dir, "shared", "b.png"), Png);
        File.WriteAllText(Path.Combine(notes, "secret.txt"), "no");
        var md = Path.Combine(notes, "read me.md");
        File.WriteAllText(md, "---\ntitle: hidden\n---\n# Notes\n\n![a](pics/a.png) ![b](../shared/b.png)");

        using var content = PreviewContent.ForMarkdownFile(md);
        var docUrl = content.DocumentUrl;
        Assert.EndsWith("/notes/read%20me.md", docUrl.AbsoluteUri);

        var page = Encoding.UTF8.GetString(content.Handle(docUrl).Body);
        Assert.Contains("Notes</h1>", page);
        Assert.DoesNotContain("hidden", page);

        Assert.Equal(Png, content.Handle(new Uri(docUrl, "pics/a.png")).Body);
        Assert.Equal(Png, content.Handle(new Uri(docUrl, "../shared/b.png")).Body);
        Assert.Equal(404, content.Handle(new Uri(docUrl, "secret.txt")).StatusCode);
        Assert.Equal(404, content.Handle(new Uri(docUrl, "../shared/nothing.png")).StatusCode);
    }

    [Fact]
    public void Markdown_OtherMarkdownFilesAreNotOpened()
    {
        var md = Path.Combine(_dir, "a.md");
        File.WriteAllText(md, "[b](b.md)");
        File.WriteAllText(Path.Combine(_dir, "b.md"), "# B");
        using var content = PreviewContent.ForMarkdownFile(md);

        var other = new Uri(content.DocumentUrl, "b.md");
        Assert.False(content.IsPage(other));
        Assert.Equal(404, content.Handle(other).StatusCode);
    }

    [Fact]
    public void Markdown_VeryLargeFileIsTruncatedWithNote()
    {
        var md = Path.Combine(_dir, "big.md");
        File.WriteAllText(md, new string('a', MarkdownFileRenderer.MaxChars + 10));

        var html = MarkdownFileRenderer.Render(md);

        Assert.Contains("first part of this file only", html);
    }

    // -------------------------------------------------------------------------
    // Navigation
    // -------------------------------------------------------------------------

    [Theory]
    [InlineData("https://preview.mdzip.invalid/index.md", true, false, false, "Allow")]
    [InlineData("https://preview.mdzip.invalid/other.md", false, true, true, "Allow")]
    [InlineData("https://preview.mdzip.invalid/other.md", false, false, true, "Block")]
    [InlineData("https://mdzip.org/", false, true, false, "OpenExternally")]
    [InlineData("mailto:someone@example.com", false, true, false, "OpenExternally")]
    [InlineData("https://mdzip.org/", false, false, false, "Block")]
    [InlineData("file:///C:/Windows/win.ini", false, true, false, "Block")]
    [InlineData("javascript:alert(1)", false, true, false, "Block")]
    [InlineData("https://preview.mdzip.invalid/notes.txt", false, true, false, "Block")]
    public void NavigationPolicy_Decides(string url, bool isDocument, bool userInitiated, bool isPage, string expected)
    {
        Uri.TryCreate(url, UriKind.Absolute, out var uri);
        Assert.Equal(Enum.Parse<NavigationDecision>(expected), NavigationPolicy.Decide(uri, isDocument, userInitiated, isPage));
    }

    [Fact]
    public void Csp_AllowsOnlyOwnOriginAndNoScript()
    {
        var csp = PreviewContent.ContentSecurityPolicy;
        Assert.StartsWith("default-src 'none'", csp);
        Assert.Contains("script-src 'none'", csp);
        Assert.DoesNotContain("https:;", csp);
        Assert.DoesNotContain("*", csp);
    }
}
