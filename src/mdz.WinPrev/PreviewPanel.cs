using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;
using MDZip.WinPrev.Preview;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

namespace MDZip.WinPrev;

/// <summary>
/// The preview surface: a WebView2 that shows one <see cref="PreviewContent"/>,
/// answering every request itself from memory, with scripts, navigation,
/// downloads and the network shut off. Falls back to a plain text message when
/// the WebView2 runtime is missing or fails. Lives on <see cref="PreviewUiThread"/>.
/// </summary>
internal sealed class PreviewPanel : UserControl
{
    private static readonly HashSet<string> MenuItemsKept = new(StringComparer.Ordinal)
    {
        "copy", "selectAll", "copyImage", "copyLinkLocation",
    };

    private readonly Color _background;
    private WebView2? _webView;
    private Label? _fallback;
    private PreviewContent? _content;
    private bool _initializing;
    private bool _ready;
    private bool _closed;

    public PreviewPanel()
    {
        var dark = WebViewHost.SystemUsesDarkTheme();
        _background = dark ? Color.FromArgb(0x1e, 0x1e, 0x1e) : Color.White;
        BackColor = _background;
        ForeColor = dark ? Color.FromArgb(0xd4, 0xd4, 0xd4) : Color.FromArgb(0x1a, 0x1a, 0x1a);
        Dock = DockStyle.Fill;
    }

    /// <summary>Shows <paramref name="content"/>, which the panel then owns and disposes.</summary>
    public void Show(PreviewContent content)
    {
        if (_closed)
        {
            content.Dispose();
            return;
        }

        _content?.Dispose();
        _content = content;

        if (_ready)
            Navigate();
        else if (_fallback is null && !_initializing)
            StartWebView();
    }

    /// <summary>Shows a message: in the page when WebView2 works, else as plain text.</summary>
    public void ShowMessage(string heading, string detail)
    {
        if (_fallback is not null)
            ShowFallback(heading + Environment.NewLine + Environment.NewLine + detail);
        else
            Show(PreviewContent.ForMessage(heading, detail));
    }

    private async void StartWebView()
    {
        _initializing = true;
        try
        {
            if (WebViewHost.RuntimeVersion() is null)
            {
                Log.Write("WebView2 runtime not found");
                ShowFallback(
                    "Preview unavailable" + Environment.NewLine + Environment.NewLine +
                    "File Explorer previews of Markdown and MDZip files need the Microsoft Edge WebView2 Runtime, " +
                    "which isn't installed on this PC. It comes with Windows 11; on Windows 10 you can get it " +
                    "from Microsoft at https://developer.microsoft.com/microsoft-edge/webview2/.");
                return;
            }

            var env = await WebViewHost.GetEnvironmentAsync();
            if (_closed)
                return;

            _webView = new WebView2
            {
                Dock = DockStyle.Fill,
                DefaultBackgroundColor = _background,
            };
            Controls.Add(_webView);

            await _webView.EnsureCoreWebView2Async(env);
            if (_closed)
                return;

            Configure(_webView.CoreWebView2, env);
            _ready = true;
            Log.Write("WebView2 controller ready");
            Navigate();
        }
        catch (Exception ex) when (_closed)
        {
            Log.Write("WebView2 initialization ended by unload: " + ex.GetType().Name);
        }
        catch (Exception ex)
        {
            Log.Write("WebView2 initialization failed: " + ex);
            _webView?.Dispose();
            _webView = null;
            ShowFallback(
                "Preview unavailable" + Environment.NewLine + Environment.NewLine +
                "The Microsoft Edge WebView2 Runtime could not start: " + ex.Message);
        }
        finally
        {
            _initializing = false;
        }
    }

    private void Configure(CoreWebView2 core, CoreWebView2Environment env)
    {
        var settings = core.Settings;
        settings.IsScriptEnabled = false;
        settings.AreDefaultScriptDialogsEnabled = false;
        settings.IsWebMessageEnabled = false;
        settings.AreHostObjectsAllowed = false;
        settings.AreDevToolsEnabled = false;
        settings.IsStatusBarEnabled = false;
        settings.IsBuiltInErrorPageEnabled = false;
        settings.IsPasswordAutosaveEnabled = false;
        settings.IsGeneralAutofillEnabled = false;
        settings.IsSwipeNavigationEnabled = false;
        settings.AreBrowserAcceleratorKeysEnabled = false;
        settings.IsReputationCheckingRequired = false;

        // Every request, whatever its origin, is answered here: the page and its
        // assets from memory, anything else refused.
        core.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
        core.WebResourceRequested += (_, e) =>
        {
            PreviewResponse response;
            try
            {
                var uri = new Uri(e.Request.Uri);
                response = _content?.Handle(uri) ?? PreviewResponse.NotFound();
                if (response.StatusCode == 403)
                    Log.Write("Blocked request: " + e.Request.Uri);
            }
            catch (Exception ex)
            {
                Log.Write("Request failed: " + ex.Message);
                response = PreviewResponse.NotFound();
            }
            e.Response = env.CreateWebResourceResponse(
                new MemoryStream(response.Body), response.StatusCode, response.ReasonPhrase, response.HeaderBlock());
        };

        core.NavigationStarting += (_, e) =>
        {
            var uri = TryUri(e.Uri);
            var isDocument = uri is not null && _content?.IsDocument(uri) == true;
            var isPage = uri is not null && _content?.IsPage(uri) == true;
            var decision = NavigationPolicy.Decide(uri, isDocument, e.IsUserInitiated, isPage);
            if (decision == NavigationDecision.Allow)
                return;
            e.Cancel = true;
            if (decision == NavigationDecision.OpenExternally)
                OpenExternally(uri!);
        };

        core.NewWindowRequested += (_, e) =>
        {
            e.Handled = true;
            var uri = TryUri(e.Uri);
            if (NavigationPolicy.Decide(uri, isDocument: false, e.IsUserInitiated) == NavigationDecision.OpenExternally)
                OpenExternally(uri!);
        };

        core.DownloadStarting += (_, e) => e.Cancel = true;
        core.PermissionRequested += (_, e) => e.State = CoreWebView2PermissionState.Deny;
        core.ContextMenuRequested += (_, e) =>
        {
            var items = e.MenuItems;
            for (var i = items.Count - 1; i >= 0; i--)
            {
                if (!MenuItemsKept.Contains(items[i].Name))
                    items.RemoveAt(i);
            }
            if (items.Count == 0)
                e.Handled = true;
        };

        core.ProcessFailed += (_, e) =>
        {
            Log.Write($"WebView2 process failed kind={e.ProcessFailedKind} reason={e.Reason}");
            if (e.ProcessFailedKind == CoreWebView2ProcessFailedKind.BrowserProcessExited)
            {
                WebViewHost.Reset();
                _ready = false;
                ShowFallback("Preview unavailable" + Environment.NewLine + Environment.NewLine +
                    "The preview stopped unexpectedly. Select the file again to retry.");
            }
            else if (e.ProcessFailedKind == CoreWebView2ProcessFailedKind.RenderProcessExited && _ready)
            {
                Navigate();
            }
        };
    }

    private void Navigate()
    {
        if (_webView?.CoreWebView2 is { } core && _content is not null)
            core.Navigate(_content.DocumentUrl.AbsoluteUri);
    }

    private void ShowFallback(string text)
    {
        if (_closed)
            return;
        if (_webView is not null)
        {
            Controls.Remove(_webView);
            _webView.Dispose();
            _webView = null;
        }

        if (_fallback is null)
        {
            _fallback = new Label
            {
                Dock = DockStyle.Fill,
                Padding = new Padding(24),
                Font = new Font("Segoe UI", 10F),
                BackColor = _background,
                ForeColor = ForeColor,
                AutoSize = false,
            };
            Controls.Add(_fallback);
        }
        _fallback.Text = text;
    }

    private static Uri? TryUri(string? value) =>
        Uri.TryCreate(value, UriKind.Absolute, out var uri) ? uri : null;

    private static void OpenExternally(Uri uri)
    {
        try
        {
            Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute = true })?.Dispose();
        }
        catch (Exception ex)
        {
            Log.Write("Opening link failed: " + ex.Message);
        }
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            _closed = true;
            _webView?.Dispose();
            _webView = null;
            _fallback?.Dispose();
            _content?.Dispose();
            _content = null;
        }
        base.Dispose(disposing);
    }
}
