using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;
using MDZip.WinPrev.Preview;
using System.Runtime.InteropServices;
using Microsoft.Web.WebView2.Core;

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
    private CoreWebView2Controller? _controller;
    private Label? _fallback;
    private PreviewContent? _content;
    private bool _initializing;
    private bool _ready;
    private bool _closed;

    private readonly IntPtr _hostWindow;

    /// <param name="hostWindow">The host's window the panel goes in, when known: the
    /// panel is created inside it (see <see cref="CreateParams"/>).</param>
    public PreviewPanel(IntPtr hostWindow)
    {
        _hostWindow = hostWindow;
        var dark = WebViewHost.SystemUsesDarkTheme();
        _background = dark ? Color.FromArgb(0x1e, 0x1e, 0x1e) : Color.White;
        BackColor = _background;
        ForeColor = dark ? Color.FromArgb(0xd4, 0xd4, 0xd4) : Color.FromArgb(0x1a, 0x1a, 0x1a);
        // Sized in raw pixels by the handler (SetWindowPos), never by WinForms
        // layout or DPI scaling: see StartWebView.
        AutoScaleMode = AutoScaleMode.None;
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

            var env = await WebViewHost.GetEnvironmentAsync(PreviewUiThread.DpiAwarenessOf(Handle));
            if (_closed)
                return;

            // The core controller, not the WinForms WebView2 control: WinForms in a
            // DPI-unaware process (prevhost.exe) rescales child bounds on a scaled
            // monitor, and the page came out at 2/3 size per level at 150%. The
            // controller's Bounds are raw pixels, set from this window's Win32
            // client rectangle (see WndProc).
            Task<CoreWebView2Controller>? creating = null;
            PreviewUiThread.InDpiContextOf(Handle, () => creating = env.CreateCoreWebView2ControllerAsync(Handle));
            var controller = await creating!;
            if (_closed)
            {
                controller.Close();
                return;
            }
            _controller = controller;
            controller.DefaultBackgroundColor = _background;
            // Render at the panel's own DPI, not whatever the thread's context says.
            controller.ShouldDetectMonitorScaleChanges = false;
            controller.RasterizationScale = RasterizationScale();
            UpdateControllerBounds();
            controller.IsVisible = true;

            Configure(controller.CoreWebView2, env);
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
            CloseController();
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
        // Only the preview's own scripts run: the page's CSP allows no others
        // (see PreviewContent.ContentSecurityPolicy) and the view sanitizes what
        // it renders.
        settings.IsScriptEnabled = true;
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
            var decision = NavigationPolicy.Decide(uri, isDocument, e.IsUserInitiated);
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
        if (_controller?.CoreWebView2 is { } core && _content is not null)
            core.Navigate(_content.DocumentUrl.AbsoluteUri);
    }

    private void CloseController()
    {
        var controller = _controller;
        _controller = null;
        try
        {
            controller?.Close();
        }
        catch (Exception ex)
        {
            Log.Write("Closing the WebView2 controller failed: " + ex.Message);
        }
    }

    /// <summary>Sizes the WebView2 (or the fallback text) to this window, in raw pixels.</summary>
    private void UpdateControllerBounds()
    {
        if (!IsHandleCreated)
            return;
        PreviewUiThread.InDpiContextOf(Handle, () =>
        {
            if (!GetClientRect(Handle, out var client))
                return;
            var width = Math.Max(0, client.Right - client.Left);
            var height = Math.Max(0, client.Bottom - client.Top);
            if (_controller is { } controller)
                controller.Bounds = new Rectangle(0, 0, width, height);
            if (_fallback is { IsHandleCreated: true } fallback)
                SetWindowPos(fallback.Handle, IntPtr.Zero, 0, 0, width, height, SwpNoZOrder | SwpNoActivate);
        });
    }

    protected override void WndProc(ref Message m)
    {
        base.WndProc(ref m);
        switch (m.Msg)
        {
            case WmSize:
                UpdateControllerBounds();
                break;
            case WmDpiChangedAfterParent:
                if (_controller is { } controller)
                    controller.RasterizationScale = RasterizationScale();
                UpdateControllerBounds();
                break;
            case WmMove:
                _controller?.NotifyParentWindowPositionChanged();
                break;
        }
    }

    protected override void OnGotFocus(EventArgs e)
    {
        base.OnGotFocus(e);
        _controller?.MoveFocus(CoreWebView2MoveFocusReason.Programmatic);
    }

    /// <summary>
    /// Creates the window straight inside the host's. Unparented WinForms controls
    /// start in WinForms' parking window, which is at the system DPI; moved into a
    /// host window at another DPI, the panel was rescaled (530x613 became 353x409).
    /// </summary>
    protected override CreateParams CreateParams
    {
        get
        {
            var cp = base.CreateParams;
            if (_hostWindow != IntPtr.Zero)
            {
                cp.Parent = _hostWindow;
                cp.Style |= WsChild;
            }
            return cp;
        }
    }

    /// <summary>The panel's DPI as a WebView2 rasterization scale.</summary>
    private double RasterizationScale()
    {
        var dpi = IsHandleCreated ? GetDpiForWindow(Handle) : 0;
        return dpi == 0 ? 1.0 : dpi / 96.0;
    }

    private const int WsChild = 0x40000000;
    private const int WmMove = 0x0003;
    private const int WmSize = 0x0005;
    private const int WmDpiChangedAfterParent = 0x02E3;

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr hwnd);
    internal const uint SwpNoZOrder = 0x0004;
    internal const uint SwpNoActivate = 0x0010;

    [StructLayout(LayoutKind.Sequential)]
    private struct Win32Rect { public int Left, Top, Right, Bottom; }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetClientRect(IntPtr hWnd, out Win32Rect rect);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);

    private void ShowFallback(string text)
    {
        if (_closed)
            return;
        CloseController();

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
        UpdateControllerBounds();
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
            CloseController();
            _fallback?.Dispose();
            _content?.Dispose();
            _content = null;
        }
        base.Dispose(disposing);
    }
}
