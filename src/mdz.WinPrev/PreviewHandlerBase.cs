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
    private PanelSlot? _slot;
    private object? _site;

    /// <summary>
    /// One preview's panel, which the UI thread creates later: <see cref="DoPreview"/>
    /// queues its creation and returns. The panel is created inside the host's
    /// window, and creating a window inside another process's window waits for
    /// that process to answer; the host is itself waiting for DoPreview, so
    /// waiting here could hang the preview for good (seen in File Explorer when
    /// it passed an empty rectangle). Everything done to the panel later is
    /// queued on the same thread, so it runs after the panel exists.
    /// </summary>
    private sealed class PanelSlot
    {
        public PreviewPanel? Panel;   // UI thread only
        public volatile bool Closed;
        private long _handle;

        public IntPtr Handle
        {
            get => new(Interlocked.Read(ref _handle));
            set => Interlocked.Exchange(ref _handle, value);
        }

        /// <summary>The panel, when it exists and is still in use. UI thread only.</summary>
        public PreviewPanel? Live => Panel is { IsDisposed: false } panel && !Closed ? panel : null;
    }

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
        if (_slot is { } slot && hwnd != IntPtr.Zero)
        {
            PreviewUiThread.Post(() =>
            {
                if (slot.Live is not null)
                    SetParent(slot.Handle, hwnd);
            });
        }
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

        var slot = EnsurePanelCreated();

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
            var panel = slot.Live;
            if (panel is null)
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
        if (_slot is { } slot)
            PreviewUiThread.Post(() => slot.Live?.Focus());
    }

    void IPreviewHandler.QueryFocus(out IntPtr phwnd)
    {
        phwnd = _slot?.Handle ?? IntPtr.Zero;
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
        phwnd = _slot?.Handle ?? IntPtr.Zero;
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

    /// <summary>Queues the panel's creation, if it isn't already, without waiting for it.</summary>
    private PanelSlot EnsurePanelCreated()
    {
        if (_slot is { } existing)
            return existing;

        var slot = new PanelSlot();
        _slot = slot;
        var parent = _parentHwnd;
        Log.Write($"Creating panel in hwnd={parent}");
        PreviewUiThread.Post(() =>
        {
            if (slot.Closed)
                return;
            var started = System.Diagnostics.Stopwatch.StartNew();
            try
            {
                // The panel's windows (and the WebView2 ones created inside it later)
                // take the DPI awareness of the window they will live in.
                PreviewUiThread.MatchDpiAwareness(parent);
                // Created straight inside the host's window, not in WinForms' parking
                // window: that one is at the system DPI, and moving the panel to a
                // window at another DPI made WinForms rescale it.
                var panel = new PreviewPanel(parent);
                panel.CreateControl();
                slot.Panel = panel;
                slot.Handle = panel.Handle;
            }
            catch (Exception ex)
            {
                // Explorer would never know; without this a blank pane leaves no trace.
                Log.Write("Panel creation failed: " + ex);
                return;
            }
            Log.Write($"PreviewPanel handle={slot.Handle} ({started.ElapsedMilliseconds} ms)");

            if (slot.Closed)
                return; // unloaded meanwhile: the queued dispose takes it
            if (parent != IntPtr.Zero)
            {
                SetParent(slot.Handle, parent);
                slot.Panel.Show();
            }
        });
        // Sized with the latest rectangle, after the panel is created.
        UpdatePanelBounds();
        return slot;
    }

    private void UpdatePanelBounds()
    {
        var slot = _slot;
        if (slot is null)
            return;

        var rect = _previewRect;
        var parent = _parentHwnd;

        // On the UI thread, which is per-monitor DPI aware (see PreviewUiThread),
        // so the parent's client rectangle comes back in the same physical
        // pixels as Explorer's rectangle.
        PreviewUiThread.Post(() =>
        {
            var panel = slot.Live;
            if (panel is null)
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
        var slot = _slot;
        if (slot is null)
            return;
        _slot = null;
        slot.Closed = true;

        // Waits briefly so the old page is gone before the next file's appears,
        // without blocking Explorer if the UI thread is busy.
        // A monitor, not an event: nothing to dispose (and no kernel handle to
        // leak) if the wait times out before the callback runs.
        var gate = new object();
        var done = false;
        PreviewUiThread.Post(() =>
        {
            try { slot.Panel?.Dispose(); }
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
