using System.IO.Compression;

namespace MDZip.WinPrev.Preview;

/// <summary>Reads a preview's assets by path, into memory.</summary>
internal interface IAssetSource : IDisposable
{
    /// <summary>The bytes at <paramref name="relativePath"/>, or null if there are none.</summary>
    byte[]? Read(string relativePath);
}

/// <summary>
/// Serves entries of an .mdz archive. The archive stays open, shared for reading,
/// writing and deletion, so the preview doesn't stop the user renaming, moving or
/// saving the file, and closes when the preview unloads.
/// </summary>
internal sealed class ZipAssetSource : IAssetSource
{
    /// <summary>Larger entries are not served (a preview has no use for them).</summary>
    internal const long MaxEntryBytes = 64L * 1024 * 1024;

    private readonly string _path;
    private ZipArchive? _zip;

    public ZipAssetSource(string mdzFilePath)
    {
        _path = mdzFilePath;
    }

    public byte[]? Read(string relativePath)
    {
        var zip = _zip ??= Open();
        var name = relativePath.Replace('\\', '/');
        var entry = zip.GetEntry(name)
            ?? zip.Entries.FirstOrDefault(e => string.Equals(e.FullName, name, StringComparison.OrdinalIgnoreCase));
        if (entry is null || entry.FullName.EndsWith('/') || entry.Length > MaxEntryBytes)
            return null;

        using var stream = entry.Open();
        return ReadCapped(stream, MaxEntryBytes);
    }

    /// <summary>
    /// Reads at most <paramref name="max"/> bytes, counting what is actually
    /// inflated: an entry's declared size can be forged.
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

    private ZipArchive Open()
    {
        var file = new FileStream(_path, FileMode.Open, FileAccess.Read,
            FileShare.ReadWrite | FileShare.Delete);
        return new ZipArchive(file, ZipArchiveMode.Read, leaveOpen: false);
    }

    public void Dispose()
    {
        _zip?.Dispose();
        _zip = null;
    }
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
