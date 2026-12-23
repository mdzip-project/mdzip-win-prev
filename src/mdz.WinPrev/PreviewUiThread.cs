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
                    // prevhost.exe declares no DPI awareness, and a running
                    // process can't take one on (Application.SetHighDpiMode has
                    // no effect there). Without this the thread is DPI-unaware:
                    // Explorer's rectangle arrives in physical pixels but the
                    // WebView2 controller is sized in scaled ones, and on a
                    // scaled monitor the page fills only part of the pane. Set
                    // it per thread, before this thread creates any window.
                    var previous = SetThreadDpiAwarenessContext(DpiAwarenessContextPerMonitorAwareV2);
                    Log.Write(previous == IntPtr.Zero
                        ? "Per-monitor DPI awareness unavailable"
                        : "Preview UI thread is per-monitor DPI aware");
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
