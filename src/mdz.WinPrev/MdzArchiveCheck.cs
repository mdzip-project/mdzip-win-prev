using MDZip.Core;
using MDZip.Core.Models;

namespace MDZip.WinPrev;

/// <summary>
/// What the native side checks before an .mdz is shown: its mode and its entry
/// point. The page itself (MDZip's reading view, see Web/README.md) does the
/// rendering, project navigation included.
/// </summary>
/// <remarks>
/// <para><b>Document mode</b> (the default) needs an entry point.</para>
/// <para><b>Project mode</b>: each Markdown file is a document of its own (MDZip
/// spec 5.7.3); the view lists them. An archive with no entry point is fine.</para>
/// <para>Any other <c>mode</c> value, including wrong casing such as
/// <c>"PROJECT"</c>, is refused with <see cref="UnsupportedModeException"/>:
/// the spec forbids falling back to document mode silently.</para>
/// </remarks>
internal static class MdzArchiveCheck
{
    /// <summary>Checks the archive and says whether it is a project.</summary>
    /// <exception cref="UnsupportedModeException">The manifest's mode is not one the spec defines.</exception>
    /// <exception cref="InvalidOperationException">A document-mode archive has no unambiguous entry point.</exception>
    public static bool Inspect(string mdzFilePath)
    {
        var manifest = MdzArchive.ReadManifest(mdzFilePath);
        var project = IsProject(manifest);
        if (!project && MdzArchive.ResolveEntryPoint(mdzFilePath) is null)
        {
            throw new InvalidOperationException(
                "No unambiguous entry point found in the .mdz archive. " +
                "The archive must contain an 'index.md', a single root-level Markdown file, " +
                "or a manifest.json with an 'entryPoint' field.");
        }
        return project;
    }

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
}
