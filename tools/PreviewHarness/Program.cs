using System.Diagnostics;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

namespace PreviewHarness;

/// <summary>
/// Loads the handler DLL with LoadLibrary + DllGetClassObject (no registry) and
/// drives the preview handler through its COM vtables, as prevhost.exe does. The
/// DLL is the .NET build's mdz.WinPrev.comhost.dll or the Rust build's
/// mdz_win_prev.dll: both export DllGetClassObject for the same CLSIDs.
///
///   PreviewHarness.exe --comhost path\mdz.WinPrev.comhost.dll [options] file...
///   PreviewHarness.exe --dll path\mdz_win_prev.dll [options] file...     (--dll is --comhost by another name)
///     --stress N        select the files in turn N times, every --interval ms, then exit
///     --interval MS     (default 150)
///     --screenshot P    after the first file loads (--wait ms), save the window to P and exit
///     --wait MS         (default 2500)
///     --report P        append results to P
///     --surrogate       activate through COM (CLSCTX_LOCAL_SERVER) instead of the DLL:
///                       uses the registered handler in its prevhost.exe surrogate, as Explorer does
/// Without --stress or --screenshot it stays open: click a file to preview it.
/// </summary>
internal static class Program
{
    private static readonly Guid MdzClsid = new("CA7A244F-7A83-4B5E-9D7A-9F13EF5E8B3A");
    private static readonly Guid MarkdownClsid = new("5B4B0C7E-2B53-4E43-9C3E-3F7C1A6D2E91");

    [STAThread]
    private static int Main(string[] args)
    {
        string? comhost = null, screenshot = null, report = null;
        var surrogate = false;
        int stress = 0, interval = 150, wait = 2500;
        var files = new List<string>();
        for (var i = 0; i < args.Length; i++)
        {
            switch (args[i])
            {
                case "--comhost":
                case "--dll": comhost = args[++i]; break;
                case "--stress": stress = int.Parse(args[++i]); break;
                case "--interval": interval = int.Parse(args[++i]); break;
                case "--screenshot": screenshot = args[++i]; break;
                case "--wait": wait = int.Parse(args[++i]); break;
                case "--report": report = args[++i]; break;
                case "--surrogate": surrogate = true; break;
                default: files.Add(Path.GetFullPath(args[i])); break;
            }
        }
        if ((comhost is null && !surrogate) || files.Count == 0)
        {
            Console.Error.WriteLine("usage: PreviewHarness --comhost <comhost.dll> | --dll <mdz_win_prev.dll> [--stress N] [--screenshot png] file...");
            return 2;
        }

        ApplicationConfiguration.Initialize();
        var host = new ComHost(surrogate ? null : Path.GetFullPath(comhost!));
        using var form = new HarnessForm(host, files);

        void Report(string line)
        {
            Console.WriteLine(line);
            if (report is not null) File.AppendAllText(report, line + Environment.NewLine);
        }

        if (screenshot is not null)
        {
            form.TopMost = true;
            form.Shown += async (_, _) =>
            {
                form.Select(0);
                await Task.Delay(wait);
                form.Activate();
                await Task.Delay(200);
                form.SaveScreenshot(screenshot);
                Report($"screenshot {screenshot}");
                form.Close();
            };
        }
        else if (stress > 0)
        {
            form.Shown += async (_, _) =>
            {
                form.Select(0);
                await Task.Delay(wait);
                var before = Snapshot();
                Report($"before: {before}");
                for (var round = 0; round < stress; round++)
                {
                    for (var f = 0; f < files.Count; f++)
                    {
                        form.Select(f);
                        await Task.Delay(interval);
                    }
                    if (round == stress / 2 - 1 || round == stress - 1)
                    {
                        await Task.Delay(wait);
                        GC.Collect();
                        GC.WaitForPendingFinalizers();
                        Report($"after {(round + 1) * files.Count} previews: {Snapshot()}");
                    }
                }
                form.Close();
            };
        }

        Application.Run(form);
        form.UnloadCurrent();
        return 0;
    }

    private static string Snapshot()
    {
        using var self = Process.GetCurrentProcess();
        self.Refresh();
        var webviews = Process.GetProcessesByName("msedgewebview2");
        var count = webviews.Length;
        foreach (var p in webviews) p.Dispose();
        var hosts = Process.GetProcessesByName("prevhost");
        var hostInfo = string.Join(",", hosts.Select(h => { try { h.Refresh(); return $"{h.Id}:{h.HandleCount}h/{h.PrivateMemorySize64 / 1048576}MB"; } catch { return h.Id.ToString(); } }));
        foreach (var h in hosts) h.Dispose();
        return $"prevhost=[{hostInfo}] handles={self.HandleCount} gdi={GetGuiResources(self.Handle, 0)} user={GetGuiResources(self.Handle, 1)} " +
               $"privateMB={self.PrivateMemorySize64 / 1048576} threads={self.Threads.Count} msedgewebview2={count}";
    }

    [DllImport("user32.dll")]
    private static extern uint GetGuiResources(IntPtr hProcess, uint uiFlags);

    internal static Guid ClsidFor(string file) =>
        Path.GetExtension(file).Equals(".mdz", StringComparison.OrdinalIgnoreCase) ? MdzClsid : MarkdownClsid;
}

internal sealed class HarnessForm : Form
{
    private readonly ComHost _host;
    private readonly ListBox _list = new() { Dock = DockStyle.Left, Width = 260 };
    private readonly Panel _previewArea = new() { Dock = DockStyle.Fill };
    private PreviewHandlerRef? _current;

    public HarnessForm(ComHost host, List<string> files)
    {
        _host = host;
        Text = "MDZip preview harness";
        Width = 1200;
        Height = 860;
        StartPosition = FormStartPosition.Manual;
        Location = new Point(40, 40);
        Controls.Add(_previewArea);
        Controls.Add(_list);
        foreach (var f in files) _list.Items.Add(f);
        _list.SelectedIndexChanged += (_, _) => Preview((string)_list.SelectedItem!);
        _previewArea.Resize += (_, _) => _current?.SetRect(_previewArea.ClientRectangle);
    }

    public void Select(int index) => _list.SelectedIndex = index;

    private void Preview(string file)
    {
        try
        {
            UnloadCurrent();
            _current = _host.Create(Program.ClsidFor(file));
            _current.Initialize(file);
            _current.SetWindow(_previewArea.Handle, _previewArea.ClientRectangle);
            _current.DoPreview();
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"preview of {file} failed: {ex.GetType().Name} 0x{ex.HResult:X8} {ex.Message}");
        }
    }

    public void UnloadCurrent()
    {
        _current?.Unload();
        _current?.Dispose();
        _current = null;
    }

    public void SaveScreenshot(string path)
    {
        var bounds = RectangleToScreen(ClientRectangle);
        using var bmp = new Bitmap(bounds.Width, bounds.Height);
        using (var g = Graphics.FromImage(bmp))
            g.CopyFromScreen(bounds.Location, Point.Empty, bounds.Size);
        bmp.Save(path, ImageFormat.Png);
    }
}

/// <summary>DllGetClassObject from the handler DLL (comhost or native).</summary>
internal sealed unsafe class ComHost
{
    private readonly delegate* unmanaged[Stdcall]<Guid*, Guid*, IntPtr*, int> _getClassObject;

    /// <param name="path">The comhost DLL, or null to activate through COM's registration.</param>
    public ComHost(string? path)
    {
        if (path is null)
            return;
        var module = NativeLibrary.Load(path);
        _getClassObject = (delegate* unmanaged[Stdcall]<Guid*, Guid*, IntPtr*, int>)NativeLibrary.GetExport(module, "DllGetClassObject");
    }

    [DllImport("ole32.dll")]
    private static extern int CoCreateInstance(ref Guid clsid, IntPtr outer, uint context, ref Guid iid, out IntPtr ppv);

    public PreviewHandlerRef Create(Guid clsid)
    {
        if (_getClassObject == null)
        {
            var iid = new Guid("00000000-0000-0000-C000-000000000046");
            const uint CLSCTX_LOCAL_SERVER = 0x4;
            Marshal.ThrowExceptionForHR(CoCreateInstance(ref clsid, IntPtr.Zero, CLSCTX_LOCAL_SERVER, ref iid, out var unk));
            return new PreviewHandlerRef(unk);
        }

        var iidFactory = new Guid("00000001-0000-0000-C000-000000000046");
        IntPtr factory;
        Marshal.ThrowExceptionForHR(_getClassObject(&clsid, &iidFactory, &factory));
        try
        {
            var iidUnknown = new Guid("00000000-0000-0000-C000-000000000046");
            IntPtr unknown;
            var createInstance = (delegate* unmanaged[Stdcall]<IntPtr, IntPtr, Guid*, IntPtr*, int>)(*(IntPtr**)factory)[3];
            Marshal.ThrowExceptionForHR(createInstance(factory, IntPtr.Zero, &iidUnknown, &unknown));
            return new PreviewHandlerRef(unknown);
        }
        finally
        {
            Marshal.Release(factory);
        }
    }
}

[StructLayout(LayoutKind.Sequential)]
internal struct RECT { public int Left, Top, Right, Bottom; }

/// <summary>Calls IPreviewHandler and IInitializeWithFile through raw vtables.</summary>
internal sealed unsafe class PreviewHandlerRef : IDisposable
{
    private IntPtr _handler, _init, _unknown;

    public PreviewHandlerRef(IntPtr unknown)
    {
        _unknown = unknown;
        _handler = Query(new Guid("8895b1c6-b41f-4c1c-a562-0d564250836f"));
        _init = Query(new Guid("b7d14566-0509-4cce-a71f-0a554233bd9b"));
    }

    private IntPtr Query(Guid iid)
    {
        Marshal.ThrowExceptionForHR(Marshal.QueryInterface(_unknown, ref iid, out var p));
        return p;
    }

    private static IntPtr Slot(IntPtr itf, int index) => (*(IntPtr**)itf)[index];

    public void Initialize(string file)
    {
        fixed (char* p = file)
            Check(((delegate* unmanaged[Stdcall]<IntPtr, char*, uint, int>)Slot(_init, 3))(_init, p, 0));
    }

    public void SetWindow(IntPtr hwnd, Rectangle r)
    {
        var rect = new RECT { Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom };
        Check(((delegate* unmanaged[Stdcall]<IntPtr, IntPtr, RECT*, int>)Slot(_handler, 3))(_handler, hwnd, &rect));
    }

    public void SetRect(Rectangle r)
    {
        var rect = new RECT { Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom };
        Check(((delegate* unmanaged[Stdcall]<IntPtr, RECT*, int>)Slot(_handler, 4))(_handler, &rect));
    }

    public void DoPreview() => Check(((delegate* unmanaged[Stdcall]<IntPtr, int>)Slot(_handler, 5))(_handler));

    public void Unload() => Check(((delegate* unmanaged[Stdcall]<IntPtr, int>)Slot(_handler, 6))(_handler));

    private static void Check(int hr) => Marshal.ThrowExceptionForHR(hr);

    public void Dispose()
    {
        foreach (var p in new[] { _handler, _init, _unknown })
            if (p != IntPtr.Zero) Marshal.Release(p);
        _handler = _init = _unknown = IntPtr.Zero;
    }
}
