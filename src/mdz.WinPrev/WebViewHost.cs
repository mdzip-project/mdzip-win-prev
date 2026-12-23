using Microsoft.Web.WebView2.Core;
using Microsoft.Win32;

namespace MDZip.WinPrev;

/// <summary>
/// The WebView2 environment shared by every preview in this process. UI thread only.
/// </summary>
internal static class WebViewHost
{
    private static readonly Dictionary<int, Task<CoreWebView2Environment>> Environments = new();

    /// <summary>
    /// WebView2's profiles and caches, under the user's LocalAppData. Never next to
    /// the DLL: that is Program Files, or a read-only MSIX package folder.
    /// </summary>
    public static string UserDataFolder { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData, Environment.SpecialFolderOption.DoNotVerify),
        "MDZip", "PreviewHandler", "WebView2");

    /// <summary>
    /// One user data folder per DPI awareness. Hosts in different processes share
    /// a folder's browser process, and WebView2 refuses a controller
    /// (0x8007139F, invalid state) to a host whose DPI awareness differs from the
    /// ones already using it: seen with Explorer's per-monitor-aware preview
    /// host and a system-aware one open at the same time.
    /// </summary>
    private static string UserDataFolderFor(int dpiAwareness) => Path.Combine(UserDataFolder, dpiAwareness switch
    {
        0 => "Unaware",
        1 => "System",
        _ => "PerMonitor",
    });

    /// <summary>The installed WebView2 runtime's version, or null if there is none.</summary>
    public static string? RuntimeVersion()
    {
        try
        {
            return CoreWebView2Environment.GetAvailableBrowserVersionString();
        }
        catch (WebView2RuntimeNotFoundException)
        {
            return null;
        }
    }

    /// <param name="dpiAwareness">The DPI awareness of the window the WebView2 goes
    /// in: 0 unaware, 1 system, 2 per-monitor.</param>
    public static Task<CoreWebView2Environment> GetEnvironmentAsync(int dpiAwareness)
    {
        if (!Environments.TryGetValue(dpiAwareness, out var environment))
        {
            environment = CreateAsync(dpiAwareness);
            Environments[dpiAwareness] = environment;
        }
        return environment;

        static async Task<CoreWebView2Environment> CreateAsync(int dpiAwareness)
        {
            var userDataFolder = UserDataFolderFor(dpiAwareness);
            try
            {
                var options = new CoreWebView2EnvironmentOptions
                {
                    // Belt and braces for the request filter: no host name
                    // resolves, so nothing on the network is reachable.
                    AdditionalBrowserArguments = "--host-resolver-rules=\"MAP * ~NOTFOUND\"",
                    AllowSingleSignOnUsingOSPrimaryAccount = false,
                    AreBrowserExtensionsEnabled = false,
                };
                Log.Write($"WebView2 environment: creating, userData='{userDataFolder}'");
                var env = await CoreWebView2Environment.CreateAsync(null, userDataFolder, options);
                Log.Write($"WebView2 environment: ready, version={env.BrowserVersionString}");
                env.BrowserProcessExited += (_, e) =>
                {
                    Log.Write($"WebView2 browser process exited kind={e.BrowserProcessExitKind}");
                    Environments.Remove(dpiAwareness);
                };
                return env;
            }
            catch
            {
                Environments.Remove(dpiAwareness); // try again with the next preview
                throw;
            }
        }
    }

    /// <summary>Forgets the environments, after a browser process failed.</summary>
    public static void Reset() => Environments.Clear();

    /// <summary>Whether Windows apps are set to the dark theme.</summary>
    public static bool SystemUsesDarkTheme()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
            return key?.GetValue("AppsUseLightTheme") is int light && light == 0;
        }
        catch
        {
            return false;
        }
    }
}
