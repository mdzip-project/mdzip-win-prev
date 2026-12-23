namespace MDZip.WinPrev;

/// <summary>
/// Appends a line to <c>%TEMP%\mdz-win-prev.log</c>. Preview activation fails
/// silently in Explorer, so this is the first place to look.
/// </summary>
internal static class Log
{
    public static void Write(string message)
    {
        try
        {
            var line = $"{DateTimeOffset.Now:O} pid={Environment.ProcessId} tid={Environment.CurrentManagedThreadId} {message}{Environment.NewLine}";
            File.AppendAllText(Path.Combine(Path.GetTempPath(), "mdz-win-prev.log"), line);
        }
        catch
        {
            // Logging must never affect preview activation.
        }
    }
}
