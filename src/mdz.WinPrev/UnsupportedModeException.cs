namespace MDZip.WinPrev;

/// <summary>
/// Thrown when an .mdz manifest declares a <c>mode</c> other than <c>"document"</c>
/// or <c>"project"</c>. MDZip spec 6: consumers must not silently fall back to
/// document mode for an unrecognised value.
/// </summary>
public sealed class UnsupportedModeException : NotSupportedException
{
    /// <inheritdoc />
    public UnsupportedModeException(string message) : base(message) { }
}
