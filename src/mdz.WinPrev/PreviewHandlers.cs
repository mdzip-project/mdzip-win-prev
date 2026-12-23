using System.Runtime.InteropServices;
using MDZip.WinPrev.Preview;

namespace MDZip.WinPrev;

/// <summary>
/// Preview handler for .mdz (MarkdownZip) files: renders the archive's entry point
/// and serves its images from the archive in memory.
/// </summary>
/// <remarks>
/// Only <b>document mode</b> archives are rendered; a project-mode archive shows a
/// message. Registered for <c>.mdz</c> (and its ProgID) under the preview-handler
/// shell extension <c>{8895b1c6-b41f-4c1c-a562-0d564250836f}</c>. Do not change
/// the CLSID: installers and existing machines depend on it.
/// </remarks>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.None)]
[Guid(Clsid)]
[ProgId("MDZip.WinPrev.MdzPreviewHandler")]
public sealed class MdzPreviewHandler : PreviewHandlerBase
{
    public const string Clsid = "CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A";

    private protected override PreviewContent CreateContent(string filePath) =>
        PreviewContent.ForMdz(filePath);
}

/// <summary>
/// Preview handler for plain Markdown files (.md, .markdown, .mdown, .mkdn, .mkd,
/// .mdwn, .mdtxt, .mdtext; see scripts/install.ps1): renders the file and
/// serves images relative to its folder. A CLSID of its own, so .md is registered
/// on its own ProgID and never picks up .mdz behaviour (archive reading, the
/// project-mode check).
/// </summary>
[ComVisible(true)]
[ClassInterface(ClassInterfaceType.None)]
[Guid(Clsid)]
[ProgId("MDZip.WinPrev.MarkdownPreviewHandler")]
public sealed class MarkdownPreviewHandler : PreviewHandlerBase
{
    public const string Clsid = "5B4B0C7E-2B53-4E43-9C3E-3F7C1A6D2E91";

    private protected override PreviewContent CreateContent(string filePath) =>
        PreviewContent.ForMarkdownFile(filePath);
}
