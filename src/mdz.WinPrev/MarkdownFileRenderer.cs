namespace MDZip.WinPrev;

/// <summary>Renders a plain Markdown file (.md, .markdown and the like) to a complete HTML document.</summary>
internal static class MarkdownFileRenderer
{
    /// <summary>Files larger than this are shown truncated, with a note.</summary>
    internal const int MaxChars = 4 * 1024 * 1024;

    public static string Render(string markdownFilePath)
    {
        string markdown;
        using (var stream = new FileStream(markdownFilePath, FileMode.Open, FileAccess.Read,
                   FileShare.ReadWrite | FileShare.Delete))
        using (var reader = new StreamReader(stream, detectEncodingFromByteOrderMarks: true))
        {
            var buffer = new char[MaxChars + 1];
            var read = reader.ReadBlock(buffer, 0, buffer.Length);
            markdown = new string(buffer, 0, Math.Min(read, MaxChars));
            if (read > MaxChars)
                markdown += "\n\n---\n\n*The preview shows the first part of this file only.*\n";
        }

        var title = Path.GetFileNameWithoutExtension(markdownFilePath);
        return HtmlDocument.Build(title, HtmlDocument.MarkdownToHtml(markdown));
    }
}
