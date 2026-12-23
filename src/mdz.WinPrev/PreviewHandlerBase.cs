using System.Runtime.InteropServices;
using MDZip.WinPrev.ComInterop;
using MDZip.WinPrev.Preview;

namespace MDZip.WinPrev;

/// <summary>
/// The shell preview-handler COM plumbing shared by the .mdz and .md handlers:
/// <see cref="IPreviewHandler"/>, <see cref="IInitializeWithFile"/>,
/// <see cref="IOleWindow"/>, <see cref="IObjectWithSite"/> and
/// <see cref="IPreviewHandlerVisuals"/>. A subclass says only how a file becomes
/// a <see cref="PreviewContent"/>.
/// </summary>
/// <remarks>
/// The handler is an InprocServer32 loaded into prevhost.exe (AppID
/// <c>DllSurrogate</c>). Its panel lives on <see cref="PreviewUiThread"/> and is
/// parented into the window Explorer gives it. Registration never happens here:
/// install scripts or an installer do it, so the handler makes no machine changes.
/// </remarks>
// Not ComVisible itself (comhost would want a CLSID for it); the sealed
// subclasses are, and expose these interfaces.
public abstract class PreviewHandlerBase :
    IPreviewHandler,
    IInitializeWithFile,
    IOleWindow,
    IObjectWithSite,
    IPreviewHandlerVisuals
{
    private string? _filePath;
    private IntPtr _parentHwnd;
    private RECT _previewRect;
    private PreviewPanel? _panel;
    private IntPtr _panelHandle;
    private object? _site;

    protected PreviewHandlerBase()
    {
        Log.Write($"{GetType().Name} constructed");
    }

    /// <summary>Renders the file. Runs on the COM thread; may throw.</summary>
    private protected abstract PreviewContent CreateContent(string filePath);

    // -------------------------------------------------------------------------
    // IInitializeWithFile
    // -------------------------------------------------------------------------

    void IInitializeWithFile.Initialize(string pszFilePath, uint grfMode)
    {
        Log.Write($"Initialize file='{pszFilePath}' mode={grfMode}");
        _filePath = pszFilePath;
    }

    // -------------------------------------------------------------------------
    // IPreviewHandler
    // -------------------------------------------------------------------------

    void IPreviewHandler.SetWindow(IntPtr hwnd, ref RECT prc)
    {
        Log.Write($"SetWindow hwnd={hwnd} rect={FormatRect(prc)}");
        _parentHwnd = hwnd;
        _previewRect = prc;
        if (_panel is not null && hwnd != IntPtr.Zero)
            SetParent(_panelHandle, hwnd);
        UpdatePanelBounds();
    }

    void IPreviewHandler.SetRect(ref RECT prc)
    {
        _previewRect = prc;
        UpdatePanelBounds();
    }

    void IPreviewHandler.DoPreview()
    {
        Log.Write($"DoPreview file='{_filePath ?? "<null>"}'");
        if (string.IsNullOrEmpty(_filePath))
            return;

        try
        {
            EnsurePanelCreated();
        }
        catch (Exception ex)
        {
            // Explorer drops the error; without this line a blank pane leaves no trace.
            Log.Write("Panel creation failed: " + ex);
            throw;
        }
        var panel = _panel!;

        PreviewContent? content = null;
        string? heading = null, detail = null;
        try
        {
            content = CreateContent(_filePath);
        }
        catch (UnsupportedModeException ex)
        {
            heading = "Unsupported archive mode";
            detail = ex.Message;
        }
        catch (Exception ex)
        {
            Log.Write("Render failed: " + ex);
            heading = "Preview unavailable";
            detail = "The file could not be previewed: " + ex.Message;
        }

        PreviewUiThread.Post(() =>
        {
            if (panel.IsDisposed)
            {
                content?.Dispose();
                return;
            }
            if (content is not null)
                panel.Show(content);
            else
                panel.ShowMessage(heading!, detail!);
        });
    }

    void IPreviewHandler.Unload()
    {
        Log.Write("Unload");
        DisposePanel();
        _filePath = null;
    }

    void IPreviewHandler.SetFocus()
    {
        var panel = _panel;
        if (panel is not null)
            PreviewUiThread.Post(() => { if (!panel.IsDisposed) panel.Focus(); });
    }

    void IPreviewHandler.QueryFocus(out IntPtr phwnd)
    {
        phwnd = _panelHandle;
    }

    [PreserveSig]
    uint IPreviewHandler.TranslateAccelerator(ref MSG pmsg)
    {
        // S_FALSE: not handled; let the host have it.
        return 1;
    }

    // -------------------------------------------------------------------------
    // IOleWindow
    // -------------------------------------------------------------------------

    void IOleWindow.GetWindow(out IntPtr phwnd)
    {
        phwnd = _panelHandle;
    }

    void IOleWindow.ContextSensitiveHelp(bool fEnterMode) { /* not implemented */ }

    // -------------------------------------------------------------------------
    // IObjectWithSite
    // -------------------------------------------------------------------------

    void IObjectWithSite.SetSite(object? pUnkSite)
    {
        _site = pUnkSite;
    }

    void IObjectWithSite.GetSite(ref Guid riid, out IntPtr ppvSite)
    {
        ppvSite = IntPtr.Zero;

        if (_site is null)
        {
            Marshal.ThrowExceptionForHR(unchecked((int)0x80004005)); // E_FAIL
            return;
        }

        var unknown = Marshal.GetIUnknownForObject(_site);
        try
        {
            Marshal.QueryInterface(unknown, ref riid, out ppvSite);
        }
        finally
        {
            Marshal.Release(unknown);
        }
    }

    // -------------------------------------------------------------------------
    // IPreviewHandlerVisuals: the page follows the system theme itself
    // (prefers-color-scheme), so the host's colours and font aren't needed.
    // -------------------------------------------------------------------------

    void IPreviewHandlerVisuals.SetBackgroundColor(uint color) { }

    void IPreviewHandlerVisuals.SetFont(ref LOGFONT plf) { }

    void IPreviewHandlerVisuals.SetTextColor(uint color) { }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    private void EnsurePanelCreated()
    {
        if (_panel is not null)
            return;

        var parent = _parentHwnd;
        Log.Write($"Creating panel in hwnd={parent}");
        var started = System.Diagnostics.Stopwatch.StartNew();
        // Creating a window inside another process's window waits on that
        // process's UI thread: say so in the log if it takes unusually long.
        using var slow = new System.Threading.Timer(_ => Log.Write($"Panel creation still waiting after {started.ElapsedMilliseconds} ms"),
            null, 2000, 5000);
        _panel = PreviewUiThread.Invoke(() =>
        {
            // The panel's windows (and the WebView2 ones created inside it later)
            // take the DPI awareness of the window they will live in.
            PreviewUiThread.MatchDpiAwareness(parent);
            // Created straight inside the host's window, not in WinForms' parking
            // window: that one is at the system DPI, and moving the panel to a
            // window at another DPI made WinForms rescale it.
            var panel = new PreviewPanel(parent);
            panel.CreateControl();
            return panel;
        });
        _panelHandle = PreviewUiThread.Invoke(() => _panel.Handle);
        Log.Write($"PreviewPanel handle={_panelHandle}");

        if (_parentHwnd != IntPtr.Zero)
        {
            SetParent(_panelHandle, _parentHwnd);
            UpdatePanelBounds();
            var panel = _panel;
            PreviewUiThread.Post(() => { if (!panel.IsDisposed) panel.Show(); });
        }
    }

    private void UpdatePanelBounds()
    {
        var panel = _panel;
        if (panel is null)
            return;

        var rect = _previewRect;
        var parent = _parentHwnd;

        // On the UI thread, which is per-monitor DPI aware (see PreviewUiThread),
        // so the parent's client rectangle comes back in the same physical
        // pixels as Explorer's rectangle.
        PreviewUiThread.Post(() =>
        {
            if (panel.IsDisposed)
                return;
            if ((rect.Right - rect.Left <= 0 || rect.Bottom - rect.Top <= 0) && parent != IntPtr.Zero)
            {
                PreviewUiThread.InDpiContextOf(parent, () =>
                {
                    if (GetClientRect(parent, out var parentRect))
                        rect = parentRect;
                });
            }
            // Raw pixels, as the host gave them, set in the panel's own DPI
            // context: WinForms' SetBounds, or a call under the context WinForms
            // leaves on the thread, rescaled them (530x613 became 353x409).
            PreviewUiThread.InDpiContextOf(panel.Handle, () =>
            {
                PreviewPanel.SetWindowPos(panel.Handle, IntPtr.Zero, rect.Left, rect.Top,
                    Math.Max(0, rect.Right - rect.Left), Math.Max(0, rect.Bottom - rect.Top),
                    PreviewPanel.SwpNoZOrder | PreviewPanel.SwpNoActivate);
            });
        });
    }

    private void DisposePanel()
    {
        var panel = _panel;
        if (panel is null)
            return;
        _panel = null;
        _panelHandle = IntPtr.Zero;

        // Waits briefly so the old page is gone before the next file's appears,
        // without blocking Explorer if the UI thread is busy.
        // A monitor, not an event: nothing to dispose (and no kernel handle to
        // leak) if the wait times out before the callback runs.
        var gate = new object();
        var done = false;
        PreviewUiThread.Post(() =>
        {
            try { panel.Dispose(); }
            catch (Exception ex) { Log.Write("Panel dispose failed: " + ex.Message); }
            finally
            {
                lock (gate) { done = true; Monitor.PulseAll(gate); }
            }
        });
        lock (gate)
        {
            if (!done && !Monitor.Wait(gate, TimeSpan.FromSeconds(2)))
                Log.Write("Panel dispose still running after 2s");
        }
    }

    [DllImport("user32.dll", EntryPoint = "SetParent", SetLastError = true)]
    private static extern IntPtr SetParentNative(IntPtr hWndChild, IntPtr hWndNewParent);

    /// <summary>Parents the panel, logging a failure (for example a DPI awareness mismatch).</summary>
    private static void SetParent(IntPtr child, IntPtr parent)
    {
        if (SetParentNative(child, parent) == IntPtr.Zero && Marshal.GetLastPInvokeError() is var error and not 0)
            Log.Write($"SetParent failed: error {error}");
    }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);

    private static string FormatRect(RECT rect) =>
        $"{rect.Left},{rect.Top},{rect.Right},{rect.Bottom}";
}
