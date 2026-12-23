using Microsoft.Web.WebView2.Core;
using Microsoft.Win32;

namespace MDZip.WinPrev;

/// <summary>
/// The WebView2 environment shared by every preview in this process. UI thread only.
/// </summary>
internal static class WebViewHost
{
    private static Task<CoreWebView2Environment>? _environment;

    /// <summary>
    /// WebView2's profile and cache, under the user's LocalAppData. Never next to
    /// the DLL: that is Program Files, or a read-only MSIX package folder.
    /// </summary>
    public static string UserDataFolder { get; } = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData, Environment.SpecialFolderOption.DoNotVerify),
        "MDZip", "PreviewHandler", "WebView2");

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

    public static Task<CoreWebView2Environment> GetEnvironmentAsync()
    {
        return _environment ??= CreateAsync();

        static async Task<CoreWebView2Environment> CreateAsync()
        {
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
                Log.Write($"WebView2 environment: creating, userData='{UserDataFolder}'");
                var env = await CoreWebView2Environment.CreateAsync(null, UserDataFolder, options);
                Log.Write($"WebView2 environment: ready, version={env.BrowserVersionString}");
                env.BrowserProcessExited += (_, e) =>
                {
                    Log.Write($"WebView2 browser process exited kind={e.BrowserProcessExitKind}");
                    _environment = null;
                };
                return env;
            }
            catch
            {
                _environment = null; // try again with the next preview
                throw;
            }
        }
    }

    /// <summary>Forgets the environment, after its browser process failed.</summary>
    public static void Reset() => _environment = null;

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
