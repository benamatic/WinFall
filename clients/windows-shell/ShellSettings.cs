namespace WinFall.WindowsShell;

/// <summary>
/// Session-local presentation settings. No credentials or tokens belong here.
/// </summary>
public sealed record ShellSettings(
    string BrainEndpoint,
    uint Seconds,
    string? PrivateApp,
    string Provider = "local",
    string Model = "local-default",
    string? MicrophoneDeviceId = null,
    bool SpeakReplies = true,
    bool MemoryEnabled = true,
    string? LastOllamaModel = null,
    string? LastChatGPTModel = null,
    string? Shortcut = null,
    string? ShortcutAction = null,
    uint ActionRatePerMinute = ShellSettingsDefaults.NormalActionRate);

public static class ShellSettingsDefaults
{
    public const string BrainEndpoint = "ws://127.0.0.1:8765/v1/session";
    public const uint Seconds = 30;
    public const uint NormalActionRate = 60;
    public const uint FastActionRate = 120;

    public static bool IsSupportedActionRate(uint rate) => rate is NormalActionRate or FastActionRate;

    public static uint NormalizeActionRate(uint rate) => IsSupportedActionRate(rate) ? rate : NormalActionRate;

    public static ShellSettings Create() =>
        new(BrainEndpoint, Seconds, PrivateApp: null, Provider: "local", Model: "local-default");
}
