namespace MDZip.WinPrev.Preview;

internal enum NavigationDecision
{
    /// <summary>Load it in the preview (only the page itself).</summary>
    Allow,

    /// <summary>Cancel it and open the link in the user's default browser or mail app.</summary>
    OpenExternally,

    /// <summary>Cancel it.</summary>
    Block,
}

/// <summary>
/// The preview shows its opening page and, when the user clicks a link to one,
/// another Markdown file of the same archive. A link the user clicks to a web
/// page or an email address opens outside the preview; anything else (other
/// files, other schemes, navigation the page starts itself) is blocked.
/// </summary>
internal static class NavigationPolicy
{
    /// <param name="isDocument">The URL is the opening page.</param>
    /// <param name="isPage">The URL is another Markdown page of the preview.</param>
    public static NavigationDecision Decide(Uri? uri, bool isDocument, bool isUserInitiated, bool isPage = false)
    {
        if (uri is null || !uri.IsAbsoluteUri)
            return NavigationDecision.Block;

        if (isDocument)
            return NavigationDecision.Allow;

        if (!isUserInitiated)
            return NavigationDecision.Block;

        if (isPage)
            return NavigationDecision.Allow;

        return uri.Scheme is "http" or "https" or "mailto" && !PreviewContent.IsOwnOrigin(uri)
            ? NavigationDecision.OpenExternally
            : NavigationDecision.Block;
    }
}
