using System.Reflection;

namespace MDZip.WinPrev.Preview;

/// <summary>
/// The page's scripts, embedded in this DLL (built from web/ into Web/, see
/// Web/README.md) and served from memory.
/// </summary>
internal static class WebAssets
{
    public const string PreviewScript = "preview.js";
    public const string MermaidScript = "mermaid.min.js";

    private static readonly Dictionary<string, Lazy<byte[]?>> Files = new(StringComparer.Ordinal)
    {
        [PreviewScript] = new(() => Load(PreviewScript)),
        [MermaidScript] = new(() => Load(MermaidScript)),
    };

    /// <summary>The bytes of one of the page's scripts, or null for any other name.</summary>
    public static byte[]? Read(string name) =>
        Files.TryGetValue(name, out var file) ? file.Value : null;

    private static byte[]? Load(string name)
    {
        using var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("MDZip.WinPrev.Web." + name);
        if (stream is null)
            return null;
        using var buffer = new MemoryStream();
        stream.CopyTo(buffer);
        return buffer.ToArray();
    }
}
