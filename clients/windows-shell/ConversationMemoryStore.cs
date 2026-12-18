using System.IO;
using System.Text;
using System.Text.Json;

namespace WinFall.WindowsShell;

/// <summary>Bounded local memory of user-origin tasks and stated preferences.</summary>
public sealed class ConversationMemoryStore
{
    public const int MaxTasks = 12;
    public const int MaxPreferences = 12;
    public const int MaxEntryChars = 200;
    public const int MaxContextChars = 1500;
    public const int MaxCustomInstructionChars = 600;

    public sealed record Entry(string Text, DateTimeOffset At);
    private sealed record Contents(int Version, List<Entry> Tasks, List<Entry> Preferences, string? CustomInstructions = null);
    private readonly string _path;
    private readonly JsonSerializerOptions _json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        WriteIndented = true
    };
    private Contents _contents = new(1, [], []);

    public ConversationMemoryStore(string? directory = null)
    {
        _path = Path.Combine(directory ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "WinFall"), "memory.json");
        try
        {
            if (File.Exists(_path) && JsonSerializer.Deserialize<Contents>(File.ReadAllText(_path), _json) is { Version: 1 } saved)
                _contents = new(1, Sanitize(saved.Tasks, MaxTasks), Sanitize(saved.Preferences, MaxPreferences),
                    CleanCustomInstructions(saved.CustomInstructions));
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            // Begin with empty memory if the saved file is unavailable or invalid.
        }
    }

    public string CustomInstructions => _contents.CustomInstructions ?? "";

    public string Context()
    {
        var lines = new List<string>();
        if (CustomInstructions.Length != 0)
            lines.Add("Standing user preferences: " + CustomInstructions);
        if (_contents.Preferences.Count != 0)
            lines.Add("Stated preferences: " + string.Join(" | ", _contents.Preferences.Select(entry => entry.Text)));
        if (_contents.Tasks.Count != 0)
            lines.Add("Recent tasks (newest first): " + string.Join(" | ", _contents.Tasks.Select(entry => entry.Text)));
        return Limit(string.Join("\n", lines), MaxContextChars);
    }

    public string SessionContext() => Context() is { Length: > 0 } context
        ? context : "Recent tasks: none yet.";

    public bool TrySetCustomInstructions(string text, out string diagnostic)
    {
        var clean = CleanCustomInstructions(text);
        if (clean is null && !string.IsNullOrWhiteSpace(text))
        {
            diagnostic = $"Standing preferences must contain up to {MaxCustomInstructionChars} characters and no credential-like text.";
            return false;
        }
        var previous = _contents;
        _contents = _contents with { CustomInstructions = clean };
        if (TrySave(out diagnostic)) return true;
        _contents = previous;
        return false;
    }

    public bool TryClearRemembered(out string diagnostic)
    {
        var previous = _contents;
        _contents = new(1, [], [], _contents.CustomInstructions);
        if (TrySave(out diagnostic)) return true;
        _contents = previous;
        return false;
    }

    private static string? CleanCustomInstructions(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        var clean = text.Trim();
        if (clean.EnumerateRunes().Count() > MaxCustomInstructionChars) return null;
        var lower = clean.ToLowerInvariant();
        if (HasSecretMarker(lower) || clean.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries).Any(LooksSecret)
            || SecretRedactor.RedactTaskPreview(clean).Contains("[redacted]", StringComparison.Ordinal)) return null;
        return clean;
    }

    public bool TryRecord(string task, out bool recorded, out string diagnostic)
    {
        var clean = Clean(task);
        recorded = clean is not null;
        if (clean is null)
        {
            diagnostic = "";
            return true;
        }
        Insert(_contents.Tasks, clean, MaxTasks);
        if (StatedPreference(task) is { } preference && Clean(preference) is { } safePreference)
            Insert(_contents.Preferences, safePreference, MaxPreferences);
        return TrySave(out diagnostic);
    }

    public bool TryClear(out string diagnostic)
    {
        try
        {
            if (File.Exists(_path)) File.Delete(_path);
            _contents = new(1, [], []);
            diagnostic = "";
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            diagnostic = "Local memory could not be deleted.";
            return false;
        }
    }

    private bool TrySave(out string diagnostic)
    {
        var temporary = _path + ".tmp";
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(_path)!);
            File.WriteAllText(temporary, JsonSerializer.Serialize(_contents, _json));
            File.Move(temporary, _path, overwrite: true);
            diagnostic = "";
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            try { if (File.Exists(temporary)) File.Delete(temporary); }
            catch (Exception cleanup) when (cleanup is IOException or UnauthorizedAccessException) { }
            diagnostic = "Local memory could not be saved.";
            return false;
        }
    }

    private static List<Entry> Sanitize(List<Entry>? entries, int limit) =>
        (entries ?? []).Where(entry => entry is not null)
            .Select(entry => (Entry: entry, Text: Clean(entry.Text)))
            .Where(item => item.Text is not null)
            .Select(item => item.Entry with { Text = item.Text! })
            .DistinctBy(entry => entry.Text, StringComparer.OrdinalIgnoreCase)
            .Take(limit).ToList();

    private static void Insert(List<Entry> entries, string text, int limit)
    {
        entries.RemoveAll(entry => entry.Text.Equals(text, StringComparison.OrdinalIgnoreCase));
        entries.Insert(0, new(text, DateTimeOffset.UtcNow));
        if (entries.Count > limit)
            entries.RemoveRange(limit, entries.Count - limit);
    }

    private static string? Clean(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return null;
        var lower = text.ToLowerInvariant();
        if (HasSecretMarker(lower)) return null;
        var words = text.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries)
            .Where(word => !LooksSecret(word));
        if (words.Any(word => SecretRedactor.RedactTaskPreview(word).Contains("[redacted]", StringComparison.Ordinal)))
            return null;
        var value = string.Join(" ", words);
        if (string.IsNullOrWhiteSpace(value)) return null;
        // Reuse the shell's provider-specific credential redaction as a final gate.
        if (SecretRedactor.RedactTaskPreview(value).Contains("[redacted]", StringComparison.Ordinal))
            return null;
        return Limit(value, MaxEntryChars);
    }

    private static bool HasSecretMarker(string lower) =>
        new[] { "password", "passcode", "api key", "api_key", "api-key", "secret", "token", "credential", "[redacted]" }
            .Any(marker => lower.Contains(marker, StringComparison.Ordinal));

    private static bool LooksSecret(string word)
    {
        var core = word.Trim().Trim('.', ',', ';', ':', '!', '?', '"', '\'', '(', ')', '[', ']', '{', '}');
        return core.Length >= 20 && core.Any(char.IsLetter) && core.Any(char.IsDigit)
            && core.All(ch => char.IsLetterOrDigit(ch) || "-_./+=".Contains(ch));
    }

    private static string? StatedPreference(string text)
    {
        var trimmed = text.Trim();
        foreach (var prefix in new[] { "remember that ", "remember: ", "remember " })
            if (trimmed.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                return trimmed[prefix.Length..];
        return new[] { "i prefer ", "i always ", "i never ", "i like ", "i use ", "call me ", "always ", "never ", "my name is " }
            .Any(prefix => trimmed.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) ? trimmed : null;
    }

    private static string Limit(string value, int maxScalars)
    {
        if (value.Length <= maxScalars) return value;
        var builder = new StringBuilder();
        foreach (var rune in value.EnumerateRunes().Take(maxScalars))
            builder.Append(rune);
        return builder.ToString();
    }
}
