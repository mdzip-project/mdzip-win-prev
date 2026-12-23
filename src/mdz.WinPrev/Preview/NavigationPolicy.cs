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
/// The preview shows its one page; the view moves between an archive's documents
/// within it. A link the user clicks to a web page or an email address opens
/// outside the preview; anything else (other files, other schemes, navigation
/// the page starts itself) is blocked.
/// </summary>
internal static class NavigationPolicy
{
    /// <param name="isDocument">The URL is the opening page.</param>
    public static NavigationDecision Decide(Uri? uri, bool isDocument, bool isUserInitiated)
    {
        if (uri is null || !uri.IsAbsoluteUri)
            return NavigationDecision.Block;

        if (isDocument)
            return NavigationDecision.Allow;

        if (!isUserInitiated)
            return NavigationDecision.Block;

        return uri.Scheme is "http" or "https" or "mailto" && !PreviewContent.IsOwnOrigin(uri)
            ? NavigationDecision.OpenExternally
            : NavigationDecision.Block;
    }
}
