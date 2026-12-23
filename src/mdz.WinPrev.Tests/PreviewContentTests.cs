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

    private static Uri App(string path) => new(PreviewContent.AppOrigin + path);

    /// <summary>The settings the page's script reads.</summary>
    private static JsonElement Config(string page)
    {
        const string start = "<script id=\"mdz-preview-config\" type=\"application/json\">";
        var from = page.IndexOf(start, StringComparison.Ordinal) + start.Length;
        var to = page.IndexOf("</script>", from, StringComparison.Ordinal);
        return JsonDocument.Parse(page[from..to]).RootElement;
    }

    // -------------------------------------------------------------------------
    // .mdz
    // -------------------------------------------------------------------------

    [Fact]
    public void Mdz_PageRunsTheViewOverTheFileWithCsp()
    {
        var path = Archive([("docs/start.md", Text("# Start")), ("docs/pic.png", Png)],
            new { spec = new { version = "1.1.0" }, entryPoint = "docs/start.md" });
        using var content = PreviewContent.ForMdz(path);

        var response = content.Handle(content.DocumentUrl);
        Assert.Equal(200, response.StatusCode);
        Assert.Equal(PreviewContent.ContentSecurityPolicy, response.Headers["Content-Security-Policy"]);

        var page = Encoding.UTF8.GetString(response.Body);
        Assert.Contains($"<script src=\"{PreviewContent.AppOrigin}/preview.js\" defer></script>", page);
        var config = Config(page);
        Assert.Equal(PreviewContent.AppOrigin + PreviewContent.FilePath, config.GetProperty("file").GetString());
        Assert.Equal(Path.GetFileName(path), config.GetProperty("fileName").GetString());
        Assert.False(config.GetProperty("project").GetBoolean());
    }

    [Fact]
    public void Mdz_FileIsServedFromMemoryToThePageOnly()
    {
        var path = Archive([("index.md", Text("# A")), ("a.png", Png)]);
        using var content = PreviewContent.ForMdz(path);

        var file = content.Handle(App(PreviewContent.FilePath));
        Assert.Equal(200, file.StatusCode);
        Assert.Equal(File.ReadAllBytes(path), file.Body);
        Assert.Equal(PreviewContent.Origin, file.Headers["Access-Control-Allow-Origin"]);
    }

    [Fact]
    public void Mdz_ProjectIsMarkedForTheView()
    {
        var path = Archive([("a.md", Text("# A")), ("b.md", Text("# B"))],
            new { spec = new { version = "1.1.0" }, mode = "project" });
        using var content = PreviewContent.ForMdz(path);

        var page = Encoding.UTF8.GetString(content.Handle(content.DocumentUrl).Body);
        Assert.True(Config(page).GetProperty("project").GetBoolean());
    }

    [Fact]
    public void Mdz_UnknownModeIsRefusedBeforeAnythingIsShown()
    {
        var path = Archive([("index.md", Text("# A"))], new { spec = new { version = "1.1.0" }, mode = "slides" });
        Assert.Throws<UnsupportedModeException>(() => PreviewContent.ForMdz(path));
    }

    [Fact]
    public void Mdz_ArchiveEntriesAreNotServedNatively()
    {
        // The view reads the archive itself; the origin serves nothing from it.
        var path = Archive([("index.md", Text("# A")), ("a.png", Png), ("notes.txt", Text("x"))]);
        using var content = PreviewContent.ForMdz(path);

        Assert.Equal(404, content.Handle(Url("/a.png")).StatusCode);
        Assert.Equal(404, content.Handle(Url("/notes.txt")).StatusCode);
        Assert.Equal(404, content.Handle(Url("/index.md")).StatusCode);
    }

    [Fact]
    public void Mdz_ExtractsNothingToDisk()
    {
        var path = Archive([("index.md", Text("![x](a.png)")), ("a.png", Png)]);
        var before = Directory.GetFileSystemEntries(Path.GetTempPath()).ToHashSet();
        using (var content = PreviewContent.ForMdz(path))
        {
            content.Handle(content.DocumentUrl);
            content.Handle(App(PreviewContent.FilePath));
            content.Handle(App("/preview.js"));
        }
        // Other test classes come and go in the temp folder; leave theirs out.
        var added = Directory.GetFileSystemEntries(Path.GetTempPath())
            .Where(e => !before.Contains(e) && !Path.GetFileName(e).StartsWith("mdz-prev-", StringComparison.Ordinal));
        Assert.Empty(added);
    }

    [Fact]
    public void Mdz_ArchiveStaysRenameableWhilePreviewed()
    {
        var path = Archive([("index.md", Text("# A"))]);
        using var content = PreviewContent.ForMdz(path);

        var moved = path + ".moved";
        File.Move(path, moved);
        Assert.True(File.Exists(moved));
    }

    [Fact]
    public void Scripts_AreServedFromTheDll()
    {
        using var content = PreviewContent.ForMdz(Archive([("index.md", Text("# A"))]));

        var view = content.Handle(App("/preview.js"));
        Assert.Equal(200, view.StatusCode);
        Assert.StartsWith("text/javascript", view.ContentType);
        Assert.True(view.Body.Length > 100_000);
        Assert.Equal(200, content.Handle(App("/mermaid.min.js")).StatusCode);
        Assert.Equal(404, content.Handle(App("/other.js")).StatusCode);
        // Not from the page's origin, where a folder could have the same name.
        Assert.Equal(404, content.Handle(Url("/preview.js")).StatusCode);
    }

    [Fact]
    public void ReadCapped_StopsAtLimit()
    {
        Assert.Null(PreviewContent.ReadCapped(new MemoryStream(new byte[101]), 100));
        Assert.Equal(100, PreviewContent.ReadCapped(new MemoryStream(new byte[100]), 100)!.Length);
    }

    [Fact]
    public void OtherOriginsAreRefused()
    {
        var path = Archive([("index.md", Text("# A")), ("a.png", Png)]);
        using var content = PreviewContent.ForMdz(path);

        Assert.Equal(403, content.Handle(new Uri("https://example.com/a.png")).StatusCode);
        Assert.Equal(403, content.Handle(new Uri("http://preview.mdzip.invalid/a.png")).StatusCode);
        Assert.Equal(403, content.Handle(new Uri("http://app.mdzip.invalid/preview.js")).StatusCode);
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
        File.WriteAllText(md, "# Notes\n\n![a](pics/a.png) ![b](../shared/b.png)");

        using var content = PreviewContent.ForMarkdownFile(md);
        var docUrl = content.DocumentUrl;
        Assert.EndsWith("/notes/read%20me.md", docUrl.AbsoluteUri);

        Assert.Equal(File.ReadAllBytes(md), content.Handle(App(PreviewContent.FilePath)).Body);
        Assert.Equal(Png, content.Handle(new Uri(docUrl, "pics/a.png")).Body);
        Assert.Equal(Png, content.Handle(new Uri(docUrl, "../shared/b.png")).Body);
        Assert.Equal(404, content.Handle(new Uri(docUrl, "secret.txt")).StatusCode);
        Assert.Equal(404, content.Handle(new Uri(docUrl, "../shared/nothing.png")).StatusCode);
    }

    [Theory]
    [InlineData("notes.md", "notes.md")]
    [InlineData("notes.markdown", "notes.markdown")]
    [InlineData("notes.mdown", "notes.md")]
    [InlineData("notes.mdtext", "notes.md")]
    public void Markdown_ViewIsToldItIsMarkdown(string name, string expected)
    {
        var md = Path.Combine(_dir, name);
        File.WriteAllText(md, "# A");
        using var content = PreviewContent.ForMarkdownFile(md);

        var page = Encoding.UTF8.GetString(content.Handle(content.DocumentUrl).Body);
        Assert.Equal(expected, Config(page).GetProperty("fileName").GetString());
    }

    [Fact]
    public void Markdown_OtherMarkdownFilesAreNotServed()
    {
        var md = Path.Combine(_dir, "a.md");
        File.WriteAllText(md, "[b](b.md)");
        File.WriteAllText(Path.Combine(_dir, "b.md"), "# B");
        using var content = PreviewContent.ForMarkdownFile(md);

        Assert.Equal(404, content.Handle(new Uri(content.DocumentUrl, "b.md")).StatusCode);
    }

    [Fact]
    public void Page_FileNameCannotCloseItsScriptElement()
    {
        var html = HtmlDocument.Shell("t", "s.js", new { fileName = "</script><script>alert(1)</script>" });
        Assert.DoesNotContain("</script><script>alert", html);
        Assert.Single(System.Text.RegularExpressions.Regex.Matches(html, "<script src="));
    }

    // -------------------------------------------------------------------------
    // Navigation
    // -------------------------------------------------------------------------

    [Theory]
    [InlineData("https://preview.mdzip.invalid/index.md", true, false, "Allow")]
    [InlineData("https://preview.mdzip.invalid/other.md", false, true, "Block")]
    [InlineData("https://app.mdzip.invalid/file", false, true, "Block")]
    [InlineData("https://mdzip.org/", false, true, "OpenExternally")]
    [InlineData("mailto:someone@example.com", false, true, "OpenExternally")]
    [InlineData("https://mdzip.org/", false, false, "Block")]
    [InlineData("file:///C:/Windows/win.ini", false, true, "Block")]
    [InlineData("javascript:alert(1)", false, true, "Block")]
    public void NavigationPolicy_Decides(string url, bool isDocument, bool userInitiated, string expected)
    {
        Uri.TryCreate(url, UriKind.Absolute, out var uri);
        Assert.Equal(Enum.Parse<NavigationDecision>(expected), NavigationPolicy.Decide(uri, isDocument, userInitiated));
    }

    [Fact]
    public void Csp_RunsOnlyThePreviewsOwnScripts()
    {
        var csp = PreviewContent.ContentSecurityPolicy;
        Assert.StartsWith("default-src 'none'", csp);
        Assert.Contains("script-src " + PreviewContent.AppOrigin + ";", csp);
        Assert.DoesNotContain("unsafe-eval", csp);
        Assert.DoesNotContain("'unsafe-inline' " + PreviewContent.AppOrigin + ";", csp.Split("script-src")[1].Split(';')[0]);
        Assert.Contains("connect-src " + PreviewContent.AppOrigin + ";", csp);
        Assert.DoesNotContain("https:;", csp);
        Assert.DoesNotContain("*", csp);
    }
}
