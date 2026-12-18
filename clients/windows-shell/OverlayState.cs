namespace WinFall.WindowsShell;

public sealed record SafetyTargetPreview(double X, double Y, double Width, double Height, string Label)
{
    public static bool TryParse(string? text, out SafetyTargetPreview? preview)
    {
        preview = null;
        if (string.IsNullOrWhiteSpace(text))
        {
            return false;
        }

        var pieces = text.Split('|', 2, StringSplitOptions.TrimEntries);
        var coordinates = pieces[0].Split(',', StringSplitOptions.TrimEntries);
        if (coordinates.Length != 4
            || !double.TryParse(coordinates[0], System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var x)
            || !double.TryParse(coordinates[1], System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var y)
            || !double.TryParse(coordinates[2], System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var width)
            || !double.TryParse(coordinates[3], System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var height)
            || width <= 0
            || height <= 0
            || width > 10_000
            || height > 10_000)
        {
            return false;
        }

        var label = pieces.Length == 2 && pieces[1].Length > 0 ? pieces[1] : "Safety target";
        preview = new SafetyTargetPreview(x, y, width, height, label[..Math.Min(label.Length, 100)]);
        return true;
    }
}

public enum OverlayState
{
    Idle,
    Listening,
    Thinking,
    Working,
    Waiting,
    Paused,
    Error,
    Done
}

public static class OverlayStateExtensions
{
    public static string DisplayName(this OverlayState state) => state switch
    {
        OverlayState.Idle => "Idle",
        OverlayState.Listening => "Listening",
        OverlayState.Thinking => "Thinking",
        OverlayState.Working => "Working",
        OverlayState.Waiting => "Waiting for you",
        OverlayState.Paused => "Paused",
        OverlayState.Error => "Error",
        OverlayState.Done => "Done",
        _ => state.ToString()
    };
}
