namespace MDZip.WinPrev.Preview;

/// <summary>Reads a preview's assets by path, into memory.</summary>
internal interface IAssetSource : IDisposable
{
    /// <summary>The bytes at <paramref name="relativePath"/>, or null if there are none.</summary>
    byte[]? Read(string relativePath);
}

/// <summary>
/// Serves image and media files for a plain Markdown file. Paths are relative to
/// the volume root (<c>C:\</c> or <c>\\server\share\</c>) so that <c>../</c> links
/// keep working; only the file types <see cref="MediaTypes.ForAsset"/> allows are
/// served, so a page cannot pull other files into view.
/// </summary>
internal sealed class FolderAssetSource : IAssetSource
{
    internal const long MaxFileBytes = 64L * 1024 * 1024;

    private readonly string _root;

    public FolderAssetSource(string markdownFilePath)
    {
        var full = Path.GetFullPath(markdownFilePath);
        _root = Path.GetPathRoot(full) ?? throw new ArgumentException("Path has no root.", nameof(markdownFilePath));
        if (!_root.EndsWith(Path.DirectorySeparatorChar) && !_root.EndsWith(Path.AltDirectorySeparatorChar))
            _root += Path.DirectorySeparatorChar;
    }

    /// <summary>The path of <paramref name="fullPath"/> below the root, with forward slashes.</summary>
    public string VirtualPathOf(string fullPath) =>
        Path.GetRelativePath(_root, fullPath).Replace('\\', '/');

    public byte[]? Read(string relativePath)
    {
        if (MediaTypes.ForAsset(relativePath) is null)
            return null;

        string full;
        try
        {
            full = Path.GetFullPath(Path.Combine(_root, relativePath.Replace('/', Path.DirectorySeparatorChar)));
        }
        catch (Exception ex) when (ex is ArgumentException or NotSupportedException or PathTooLongException)
        {
            return null;
        }

        if (!full.StartsWith(_root, StringComparison.OrdinalIgnoreCase))
            return null;

        try
        {
            var info = new FileInfo(full);
            if (!info.Exists || info.Length > MaxFileBytes)
                return null;
            return File.ReadAllBytes(full);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return null;
        }
    }

    public void Dispose() { }
}
