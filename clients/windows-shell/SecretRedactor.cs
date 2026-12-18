using System.Text.RegularExpressions;

namespace WinFall.WindowsShell;

public static partial class SecretRedactor
{
    private const int MaxPreviewLength = 180;

    public static string RedactTaskPreview(string? taskText)
    {
        if (string.IsNullOrWhiteSpace(taskText))
        {
            return "(no task text)";
        }

        var preview = WhitespaceRegex().Replace(taskText, " ").Trim();
        preview = KeyValueSecretRegex().Replace(preview, "$1=[redacted]");
        preview = FlagSecretRegex().Replace(preview, "$1 [redacted]");
        preview = BearerRegex().Replace(preview, "Bearer [redacted]");
        preview = ApiTokenRegex().Replace(preview, "[redacted]");

        if (preview.Length > MaxPreviewLength)
        {
            preview = preview[..MaxPreviewLength].TrimEnd() + "...";
        }

        return preview;
    }

    [GeneratedRegex(@"\s+", RegexOptions.Compiled)]
    private static partial Regex WhitespaceRegex();

    [GeneratedRegex(@"(?i)\b(api[_-]?key|access[_-]?token|auth(?:orization)?|password|passwd|secret|credential)\s*[:=]\s*[^\s,;]+")]
    private static partial Regex KeyValueSecretRegex();

    [GeneratedRegex(@"(?i)(--(?:api[-_]?key|access[-_]?token|password|secret|credential|authorization)|(?:api[-_]?key|access[-_]?token|password|secret))(?:\s+|=)\s*[^\s]+")]
    private static partial Regex FlagSecretRegex();

    [GeneratedRegex(@"(?i)\bbearer\s+[^\s,;]+")]
    private static partial Regex BearerRegex();

    [GeneratedRegex(@"\b(?:sk-[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9_]{12,}|xox[baprs]-[A-Za-z0-9-]{12,}|AKIA[A-Z0-9]{12,})\b")]
    private static partial Regex ApiTokenRegex();
}
