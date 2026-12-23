using System.IO.Compression;
using System.Text;
using System.Text.Json;

namespace MDZip.WinPrev.Tests;

/// <summary>What the native side checks before an .mdz is shown.</summary>
public sealed class MdzArchiveCheckTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "mdz-prev-check-" + Guid.NewGuid().ToString("N"));

    public MdzArchiveCheckTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        if (Directory.Exists(_dir))
            Directory.Delete(_dir, recursive: true);
    }

    private string Archive((string path, string content)[] entries, object? manifest = null)
    {
        var path = Path.Combine(_dir, Guid.NewGuid().ToString("N") + ".mdz");
        using var zip = ZipFile.Open(path, ZipArchiveMode.Create);
        foreach (var (name, content) in entries)
        {
            using var s = zip.CreateEntry(name).Open();
            s.Write(Encoding.UTF8.GetBytes(content));
        }
        if (manifest is not null)
        {
            using var s = zip.CreateEntry("manifest.json").Open();
            s.Write(JsonSerializer.SerializeToUtf8Bytes(manifest));
        }
        return path;
    }

    [Fact]
    public void NoManifest_IsADocument() =>
        Assert.False(MdzArchiveCheck.Inspect(Archive([("index.md", "# A")])));

    [Fact]
    public void SingleRootMarkdownFile_IsTheEntryPoint() =>
        Assert.False(MdzArchiveCheck.Inspect(Archive([("notes.md", "# A"), ("img/a.png", "x")])));

    [Fact]
    public void DocumentModeExplicit_IsADocument() =>
        Assert.False(MdzArchiveCheck.Inspect(Archive([("index.md", "# A")],
            new { spec = new { version = "1.1.0" }, mode = "document" })));

    [Fact]
    public void ProjectMode_IsAProject() =>
        Assert.True(MdzArchiveCheck.Inspect(Archive([("index.md", "# A"), ("guide/b.md", "# B")],
            new { spec = new { version = "1.1.0" }, mode = "project" })));

    [Fact]
    public void ProjectModeWithoutEntryPoint_IsFine() =>
        Assert.True(MdzArchiveCheck.Inspect(Archive([("a.md", "# A"), ("b.md", "# B")],
            new { spec = new { version = "1.1.0" }, mode = "project" })));

    [Fact]
    public void ModeWithWrongCase_IsRefused() =>
        // Spec: an unrecognised mode (case-sensitive) must not fall back to document mode.
        Assert.Throws<UnsupportedModeException>(() => MdzArchiveCheck.Inspect(Archive([("index.md", "# A")],
            new { spec = new { version = "1.1.0" }, mode = "PROJECT" })));

    [Fact]
    public void UnknownMode_IsRefused() =>
        Assert.Throws<UnsupportedModeException>(() => MdzArchiveCheck.Inspect(Archive([("index.md", "# A")],
            new { spec = new { version = "1.1.0" }, mode = "slides" })));

    [Fact]
    public void DocumentWithSeveralRootFilesAndNoIndex_IsRefused() =>
        Assert.Throws<InvalidOperationException>(() =>
            MdzArchiveCheck.Inspect(Archive([("doc1.md", "# 1"), ("doc2.md", "# 2")])));

    [Fact]
    public void NoMarkdownFiles_IsRefused() =>
        Assert.Throws<InvalidOperationException>(() => MdzArchiveCheck.Inspect(Archive([("README.txt", "x")])));
}
