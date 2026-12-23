using System.Windows.Forms;

namespace MDZip.WinPrev;

/// <summary>
/// The one STA thread, with its own WinForms message loop, that every preview
/// panel in this process lives on. It starts with the first preview and runs
/// until prevhost.exe exits, so the WebView2 environment (and its browser
/// process) is created once per prevhost and each new preview only needs a new
/// WebView2 controller, which makes clicking through files quick.
/// </summary>
internal static class PreviewUiThread
{
    private static readonly object Gate = new();
    private static Control? _marshal;

    private static readonly IntPtr DpiAwarenessContextPerMonitorAwareV2 = new(-4);

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpiContext);

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern IntPtr GetWindowDpiAwarenessContext(IntPtr hwnd);

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern int GetAwarenessFromDpiAwarenessContext(IntPtr dpiContext);

    /// <summary>The DPI awareness of <paramref name="hwnd"/>: 0 unaware, 1 system, 2 per-monitor.</summary>
    public static int DpiAwarenessOf(IntPtr hwnd) =>
        GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd));

    /// <summary>
    /// Runs <paramref name="action"/> with this thread in <paramref name="hwnd"/>'s
    /// DPI awareness, so sizes read or set on it are the window's own pixels.
    /// WinForms resets the thread's DPI context while it dispatches messages,
    /// so a context set earlier can't be relied on.
    /// </summary>
    public static void InDpiContextOf(IntPtr hwnd, Action action)
    {
        var context = hwnd != IntPtr.Zero ? GetWindowDpiAwarenessContext(hwnd) : IntPtr.Zero;
        if (context == IntPtr.Zero)
            context = DpiAwarenessContextPerMonitorAwareV2;
        var previous = SetThreadDpiAwarenessContext(context);
        try
        {
            action();
        }
        finally
        {
            if (previous != IntPtr.Zero)
                SetThreadDpiAwarenessContext(previous);
        }
    }

    /// <summary>
    /// Call on the UI thread before creating a preview panel: makes the windows
    /// this thread creates from now on as DPI aware as <paramref name="parent"/>.
    /// </summary>
    /// <remarks>
    /// prevhost.exe declares no DPI awareness and a running process can't take
    /// one on (Application.SetHighDpiMode does nothing there), so left alone the
    /// thread is DPI-unaware. Explorer's pane is per-monitor aware: its
    /// rectangle came in physical pixels while the WebView2 controller was
    /// sized in scaled ones, and with a scaled primary monitor the page filled
    /// only part of the pane. Plain per-monitor awareness fixes Explorer but
    /// breaks hosts that aren't per-monitor aware (Windows won't parent a window
    /// under one of a different awareness), so the panel takes its parent's.
    /// </remarks>
    public static void MatchDpiAwareness(IntPtr parent)
    {
        var context = parent != IntPtr.Zero ? GetWindowDpiAwarenessContext(parent) : IntPtr.Zero;
        if (context == IntPtr.Zero)
            context = DpiAwarenessContextPerMonitorAwareV2;
        var ok = SetThreadDpiAwarenessContext(context) != IntPtr.Zero;
        Log.Write(ok
            ? $"Preview panel DPI awareness={GetAwarenessFromDpiAwarenessContext(context)} (0 unaware, 1 system, 2 per-monitor)"
            : "Could not set the preview panel's DPI awareness");
    }

    /// <summary>Runs <paramref name="func"/> on the UI thread and waits for its result.</summary>
    public static T Invoke<T>(Func<T> func)
    {
        var marshal = EnsureStarted();
        return marshal.InvokeRequired ? (T)marshal.Invoke(func) : func();
    }

    /// <summary>Queues <paramref name="action"/> on the UI thread.</summary>
    public static void Post(Action action)
    {
        var marshal = EnsureStarted();
        try
        {
            marshal.BeginInvoke(action);
        }
        catch (InvalidOperationException ex)
        {
            Log.Write("PreviewUiThread.Post failed: " + ex.Message);
        }
    }

    private static Control EnsureStarted()
    {
        lock (Gate)
        {
            if (_marshal is not null)
                return _marshal;

            using var ready = new ManualResetEventSlim();
            Exception? startup = null;
            Control? marshal = null;

            var thread = new Thread(() =>
            {
                try
                {
                    marshal = new Control();
                    marshal.CreateControl();
                    _ = marshal.Handle;
                    // Installs WindowsFormsSynchronizationContext, so WebView2's
                    // async continuations come back to this thread.
                    SynchronizationContext.SetSynchronizationContext(new WindowsFormsSynchronizationContext());
                }
                catch (Exception ex)
                {
                    startup = ex;
                }
                ready.Set();
                if (startup is null)
                {
                    Log.Write("Preview UI thread started");
                    Application.Run();
                }
            })
            {
                IsBackground = true,
                Name = "MDZip Preview UI",
            };
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();

            if (!ready.Wait(TimeSpan.FromSeconds(10)))
                throw new TimeoutException("Timed out starting the preview UI thread.");
            if (startup is not null)
                throw new InvalidOperationException("The preview UI thread failed to start.", startup);

            _marshal = marshal!;
            return _marshal;
        }
    }
}
