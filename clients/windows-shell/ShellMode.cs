namespace WinFall.WindowsShell;

public enum ShellMode
{
    DryRun,
    Background,
    Guide,
    Drive
}

public static class ShellModeExtensions
{
    public static string DisplayName(this ShellMode mode) => mode switch
    {
        ShellMode.DryRun => "Dry-run",
        ShellMode.Background => "Background",
        ShellMode.Guide => "Guide",
        ShellMode.Drive => "Drive",
        _ => mode.ToString()
    };

    public static string ToCliValue(this ShellMode mode) => mode switch
    {
        ShellMode.DryRun => "dry-run",
        ShellMode.Background => "background",
        ShellMode.Guide => "guide",
        ShellMode.Drive => "drive",
        _ => throw new ArgumentOutOfRangeException(nameof(mode), mode, null)
    };
}
