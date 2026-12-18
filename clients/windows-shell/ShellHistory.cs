namespace WinFall.WindowsShell;

/// <summary>
/// Local run history stores only a redacted task preview, mode, timestamp,
/// and outcome. It never stores arguments, credentials, or provider tokens.
/// </summary>
public sealed record ShellHistoryEntry(
    DateTimeOffset StartedAt,
    ShellMode Mode,
    string Outcome,
    string TaskPreview)
{
    public override string ToString() =>
        $"{StartedAt.LocalDateTime:g}  {Mode.DisplayName()}  {Outcome}  {TaskPreview}";
}
