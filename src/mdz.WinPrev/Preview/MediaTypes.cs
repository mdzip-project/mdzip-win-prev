namespace MDZip.WinPrev.Preview;

/// <summary>The file types a preview page may load, by extension.</summary>
internal static class MediaTypes
{
    private static readonly Dictionary<string, string> Types = new(StringComparer.OrdinalIgnoreCase)
    {
        [".png"] = "image/png",
        [".jpg"] = "image/jpeg",
        [".jpeg"] = "image/jpeg",
        [".gif"] = "image/gif",
        [".webp"] = "image/webp",
        [".avif"] = "image/avif",
        [".bmp"] = "image/bmp",
        [".ico"] = "image/x-icon",
        // SVG in <img> never runs script; the page's CSP and WebView2's script
        // switch cover SVG opened any other way.
        [".svg"] = "image/svg+xml",
        [".css"] = "text/css",
        [".woff"] = "font/woff",
        [".woff2"] = "font/woff2",
        [".ttf"] = "font/ttf",
        [".otf"] = "font/otf",
        [".mp4"] = "video/mp4",
        [".webm"] = "video/webm",
        [".mp3"] = "audio/mpeg",
        [".ogg"] = "audio/ogg",
        [".wav"] = "audio/wav",
    };

    /// <summary>The media type to serve <paramref name="path"/> as, or null if it isn't served.</summary>
    public static string? ForAsset(string path)
    {
        var ext = Path.GetExtension(path);
        return Types.TryGetValue(ext, out var type) ? type : null;
    }
}
