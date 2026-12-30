//! Where the preview may navigate (`NavigationPolicy.cs`).
//!
//! The preview shows its one page; the view moves between an archive's
//! documents within it. A link the user clicks to a web page or an email
//! address opens outside the preview, and the page's own links open the
//! previewed file in MDZip Studio; anything else (other files, other
//! schemes, navigation the page starts itself) is blocked.

use url::Url;

use crate::content;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Load it in the preview (only the page itself).
    Allow,
    /// Cancel it and open the link in the user's default browser or mail app.
    OpenExternally,
    /// Cancel it and open the previewed file in MDZip Studio.
    OpenInStudio,
    /// The same, going straight to saving its web images in an .mdz.
    SaveWebImagesInStudio,
    /// Cancel it.
    Block,
}

/// `is_document`: the URL is the opening page.
pub fn decide(url: Option<&Url>, is_document: bool, is_user_initiated: bool) -> Decision {
    let Some(url) = url else { return Decision::Block };
    if is_document {
        return Decision::Allow;
    }
    if !is_user_initiated {
        return Decision::Block;
    }
    // A document could link here too: all it can do is open its own file.
    if url.as_str() == content::OPEN_IN_STUDIO_URL {
        return Decision::OpenInStudio;
    }
    if url.as_str() == content::SAVE_WEB_IMAGES_URL {
        return Decision::SaveWebImagesInStudio;
    }
    if matches!(url.scheme(), "http" | "https" | "mailto") && !content::is_own_origin(url) {
        Decision::OpenExternally
    } else {
        Decision::Block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decides() {
        let cases = [
            ("https://preview.mdzip.invalid/index.md", true, false, Decision::Allow),
            ("https://preview.mdzip.invalid/other.md", false, true, Decision::Block),
            ("https://app.mdzip.invalid/file", false, true, Decision::Block),
            ("https://app.mdzip.invalid/open-in-studio", false, true, Decision::OpenInStudio),
            ("https://app.mdzip.invalid/open-in-studio", false, false, Decision::Block),
            ("https://app.mdzip.invalid/save-web-images-in-studio", false, true, Decision::SaveWebImagesInStudio),
            ("https://app.mdzip.invalid/save-web-images-in-studio", false, false, Decision::Block),
            ("https://app.mdzip.invalid/open-in-studio?file=C:/other.md", false, true, Decision::Block),
            ("https://mdzip.org/", false, true, Decision::OpenExternally),
            ("mailto:someone@example.com", false, true, Decision::OpenExternally),
            ("https://mdzip.org/", false, false, Decision::Block),
            ("file:///C:/Windows/win.ini", false, true, Decision::Block),
            ("javascript:alert(1)", false, true, Decision::Block),
        ];
        for (url, is_document, user, expected) in cases {
            let parsed = Url::parse(url).ok();
            assert_eq!(decide(parsed.as_ref(), is_document, user), expected, "{url}");
        }
    }

    #[test]
    fn unparseable_is_blocked() {
        assert_eq!(decide(None, false, true), Decision::Block);
    }
}
