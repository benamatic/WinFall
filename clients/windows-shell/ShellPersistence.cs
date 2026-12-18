using System.IO;
using System.Text.Json;

namespace WinFall.WindowsShell;

public sealed record SettingsLoadResult(
    ShellSettings Settings,
    bool LoadedFromDisk,
    string? Diagnostic);

/// <summary>
/// Persists only non-secret settings beneath the user's LocalApplicationData.
/// Endpoint URLs containing user info, query strings, or fragments are not
/// written because those locations can carry credentials or tokens.
/// </summary>
public sealed class ShellSettingsStore
{
    private readonly string _settingsPath;
    private readonly JsonSerializerOptions _jsonOptions = new() { WriteIndented = true };

    public ShellSettingsStore()
    {
        _settingsPath = Path.Combine(GetStorageDirectory(), "settings.json");
    }

    /// <summary>
    /// Explicit credential boundary. Credentials are never part of
    /// <c>settings.json</c>; callers must deliberately call this store and
    /// select session-only or persistent Windows Credential Manager retention.
    /// No current shell UI invokes this boundary.
    /// </summary>
    public ShellCredentialStore Credentials { get; } = new();

    public SettingsLoadResult Load()
    {
        try
        {
            if (!File.Exists(_settingsPath))
            {
                return new(ShellSettingsDefaults.Create(), false, null);
            }

            var persisted = JsonSerializer.Deserialize<PersistedSettings>(
                File.ReadAllText(_settingsPath), _jsonOptions);
            if (persisted is null || !IsSafeEndpoint(persisted.BrainEndpoint))
            {
                return new(
                    ShellSettingsDefaults.Create(),
                    false,
                    "Saved settings were invalid or contained credential-like URL components; defaults were used.");
            }

            return new(
                new ShellSettings(
                    persisted.BrainEndpoint,
                    persisted.Seconds is 0 ? ShellSettingsDefaults.Seconds : persisted.Seconds,
                    PrivateApp: null,
                    Provider: ShellSafetyBoundary.IsSafeSettingValue(persisted.Provider) ? persisted.Provider : "local",
                    Model: ShellSafetyBoundary.IsSafeSettingValue(persisted.Model) ? persisted.Model : "local-default",
                    MicrophoneDeviceId: MicrophoneDeviceService.IsValidId(persisted.MicrophoneDeviceId)
                        ? persisted.MicrophoneDeviceId : "default",
                    SpeakReplies: persisted.SpeakReplies ?? true,
                    MemoryEnabled: persisted.MemoryEnabled ?? true,
                    LastOllamaModel: ShellSafetyBoundary.IsSafeSettingValue(persisted.LastOllamaModel)
                        ? persisted.LastOllamaModel
                        : persisted.Provider == "ollama" && ShellSafetyBoundary.IsSafeSettingValue(persisted.Model)
                            ? persisted.Model : null,
                    LastChatGPTModel: ShellSafetyBoundary.IsSafeSettingValue(persisted.LastChatGPTModel)
                        ? persisted.LastChatGPTModel
                        : persisted.Provider == "chatgpt" && ShellSafetyBoundary.IsSafeSettingValue(persisted.Model)
                            ? persisted.Model : null,
                    Shortcut: GlobalShortcutManager.NormalizeShortcut(persisted.Shortcut),
                    ShortcutAction: GlobalShortcutManager.NormalizeAction(persisted.ShortcutAction),
                    ActionRatePerMinute: ShellSettingsDefaults.NormalizeActionRate(persisted.ActionRatePerMinute)),
                true,
                null);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return new(
                ShellSettingsDefaults.Create(),
                false,
                $"Saved settings could not be loaded; defaults were used ({ex.GetType().Name}).");
        }
    }

    public bool TrySave(ShellSettings settings, out string diagnostic)
    {
        if (!IsSafeEndpoint(settings.BrainEndpoint))
        {
            diagnostic = "Settings were not persisted because the brain endpoint contains credential-like URL components.";
            return false;
        }

        if (!ShellSettingsDefaults.IsSupportedActionRate(settings.ActionRatePerMinute))
        {
            diagnostic = "Settings were not saved because action speed was invalid.";
            return false;
        }

        var temporaryPath = _settingsPath + ".tmp";
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(_settingsPath)!);
            if (!ShellSafetyBoundary.IsSafeSettingValue(settings.Provider)
                || !ShellSafetyBoundary.IsSafeSettingValue(settings.Model))
            {
                diagnostic = "Settings were not persisted because provider or model text was invalid or secret-like.";
                return false;
            }

            var persisted = new PersistedSettings(
                settings.BrainEndpoint,
                settings.Seconds,
                settings.Provider,
                settings.Model,
                settings.SpeakReplies,
                settings.MemoryEnabled,
                ShellSafetyBoundary.IsSafeSettingValue(settings.LastOllamaModel)
                    ? settings.LastOllamaModel : null,
                ShellSafetyBoundary.IsSafeSettingValue(settings.LastChatGPTModel)
                    ? settings.LastChatGPTModel : null,
                MicrophoneDeviceService.IsValidId(settings.MicrophoneDeviceId)
                    ? settings.MicrophoneDeviceId : "default",
                GlobalShortcutManager.NormalizeShortcut(settings.Shortcut),
                GlobalShortcutManager.NormalizeAction(settings.ShortcutAction),
                settings.ActionRatePerMinute);
            File.WriteAllText(temporaryPath, JsonSerializer.Serialize(persisted, _jsonOptions));
            File.Move(temporaryPath, _settingsPath, overwrite: true);
            diagnostic = "Non-secret settings saved under the per-user app data directory.";
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            diagnostic = $"Non-secret settings could not be saved ({ex.GetType().Name}).";
            TryDeleteTemporaryFile(temporaryPath);
            return false;
        }
    }

    public bool TrySaveSpeechPreference(bool enabled, out string diagnostic) =>
        TrySave(Load().Settings with { SpeakReplies = enabled }, out diagnostic);

    public bool TrySaveMemoryPreference(bool enabled, out string diagnostic) =>
        TrySave(Load().Settings with { MemoryEnabled = enabled }, out diagnostic);

    public bool TrySaveMicrophonePreference(string deviceId, out string diagnostic) =>
        TrySave(Load().Settings with { MicrophoneDeviceId = deviceId }, out diagnostic);

    public bool TrySaveShortcutPreference(string shortcut, string action, out string diagnostic) =>
        TrySave(Load().Settings with { Shortcut = shortcut, ShortcutAction = action }, out diagnostic);

    public bool TrySaveActionRatePreference(uint rate, out string diagnostic) =>
        TrySave(Load().Settings with { ActionRatePerMinute = rate }, out diagnostic);

    private static string GetStorageDirectory()
    {
        var localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        return Path.Combine(localAppData, "WinFall");
    }

    private static bool IsSafeEndpoint(string endpoint)
    {
        if (string.IsNullOrWhiteSpace(endpoint)
            || !Uri.TryCreate(endpoint, UriKind.Absolute, out var uri))
        {
            return false;
        }

        var endpointLower = endpoint.ToLowerInvariant();
        var hasSecretMarker = endpointLower.Contains("token")
            || endpointLower.Contains("api-key")
            || endpointLower.Contains("api_key")
            || endpointLower.Contains("password")
            || endpointLower.Contains("secret")
            || endpointLower.Contains("credential")
            || endpointLower.Contains("bearer")
            || endpointLower.Contains("sk-");

        return uri.Scheme is "ws" or "wss"
            && string.IsNullOrEmpty(uri.UserInfo)
            && string.IsNullOrEmpty(uri.Query)
            && string.IsNullOrEmpty(uri.Fragment)
            && !hasSecretMarker;
    }

    private static void TryDeleteTemporaryFile(string path)
    {
        try
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
        catch (IOException)
        {
        }
        catch (UnauthorizedAccessException)
        {
        }
    }

    private sealed record PersistedSettings(
        string BrainEndpoint,
        uint Seconds,
        string Provider = "local",
        string Model = "local-default",
        bool? SpeakReplies = null,
        bool? MemoryEnabled = null,
        string? LastOllamaModel = null,
        string? LastChatGPTModel = null,
        string? MicrophoneDeviceId = null,
        string? Shortcut = null,
        string? ShortcutAction = null,
        uint ActionRatePerMinute = ShellSettingsDefaults.NormalActionRate);
}

/// <summary>
/// Stores a bounded, redacted local history in the same per-user app data
/// directory. The file never receives raw task text or command arguments.
/// </summary>
public sealed class ShellHistoryStore
{
    public const int MaxEntries = 20;

    private readonly string _historyPath;
    private readonly JsonSerializerOptions _jsonOptions = new() { WriteIndented = true };

    public ShellHistoryStore()
    {
        var directory = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "WinFall");
        _historyPath = Path.Combine(directory, "history.json");
    }

    public IReadOnlyList<ShellHistoryEntry> Load(out string? diagnostic)
    {
        try
        {
            if (!File.Exists(_historyPath))
            {
                diagnostic = null;
                return [];
            }

            var entries = JsonSerializer.Deserialize<List<ShellHistoryEntry>>(
                File.ReadAllText(_historyPath), _jsonOptions) ?? [];
            diagnostic = null;
            return entries
                .Take(MaxEntries)
                .Select(entry => entry with
                {
                    TaskPreview = SecretRedactor.RedactTaskPreview(entry.TaskPreview)
                })
                .ToList();
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            diagnostic = $"Local history could not be loaded ({ex.GetType().Name}); starting with an empty history.";
            return [];
        }
    }

    public bool TrySave(IEnumerable<ShellHistoryEntry> entries, out string diagnostic)
    {
        var temporaryPath = _historyPath + ".tmp";
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(_historyPath)!);
            var bounded = entries
                .Take(MaxEntries)
                .Select(entry => entry with
                {
                    TaskPreview = SecretRedactor.RedactTaskPreview(entry.TaskPreview)
                })
                .ToList();
            File.WriteAllText(temporaryPath, JsonSerializer.Serialize(bounded, _jsonOptions));
            File.Move(temporaryPath, _historyPath, overwrite: true);
            diagnostic = "Bounded redacted history saved under the per-user app data directory.";
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            diagnostic = $"Local history could not be saved ({ex.GetType().Name}).";
            TryDeleteTemporaryFile(temporaryPath);
            return false;
        }
    }

    public bool TryClear(out string diagnostic)
    {
        try
        {
            if (File.Exists(_historyPath))
            {
                File.Delete(_historyPath);
            }

            diagnostic = "Local history cleared.";
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            diagnostic = $"Local history could not be cleared ({ex.GetType().Name}).";
            return false;
        }
    }

    private static void TryDeleteTemporaryFile(string path)
    {
        try
        {
            if (File.Exists(path))
            {
                File.Delete(path);
            }
        }
        catch (IOException)
        {
        }
        catch (UnauthorizedAccessException)
        {
        }
    }
}
