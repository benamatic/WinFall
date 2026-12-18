using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace WinFall.WindowsShell;

public sealed record MicrophoneDevice(string Id, string Name);

/// <summary>Discovers the same PortAudio endpoints used by the local listener.</summary>
public static class MicrophoneDeviceService
{
    public static bool IsValidId(string? id) =>
        id == "default" || (id is { Length: > 3 and <= 2048 }
            && id.StartsWith("pa:", StringComparison.Ordinal)
            && id[3..].All(ch => char.IsAsciiLetterOrDigit(ch) || ch is '-' or '_'));

    public static IReadOnlyList<MicrophoneDevice> ParseCatalog(string json)
    {
        try
        {
            using var document = JsonDocument.Parse(json);
            var result = new List<MicrophoneDevice>();
            foreach (var item in document.RootElement.EnumerateArray())
            {
                var id = item.GetProperty("id").GetString();
                var name = item.GetProperty("name").GetString();
                if (IsValidId(id) && !string.IsNullOrWhiteSpace(name) && name.Length <= 400
                    && !name.Any(char.IsControl) && !result.Any(existing => existing.Id == id))
                    result.Add(new(id!, name));
            }
            if (!result.Any(item => item.Id == "default"))
                result.Insert(0, new("default", "System default"));
            return result;
        }
        catch (Exception ex) when (ex is JsonException or InvalidOperationException or KeyNotFoundException)
        {
            return [new("default", "System default")];
        }
    }

    public static async Task<IReadOnlyList<MicrophoneDevice>> EnumerateAsync(CancellationToken cancellationToken = default)
    {
        var candidates = new[]
        {
            Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "brain", "python", "python.exe")),
            Path.Combine(AppContext.BaseDirectory, "brain", "python", "python.exe")
        };
        var python = candidates.FirstOrDefault(File.Exists);
        if (python is null) return [new("default", "System default")];
        using var process = new Process
        {
            StartInfo = new ProcessStartInfo
            {
                FileName = python,
                WorkingDirectory = Path.GetDirectoryName(python)!,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8,
                StandardErrorEncoding = Encoding.UTF8
            }
        };
        foreach (var argument in new[] { "-I", "-B", "-m", "freefall.cli", "voice-devices", "--json" })
            process.StartInfo.ArgumentList.Add(argument);
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        deadline.CancelAfter(TimeSpan.FromSeconds(8));
        try
        {
            if (!process.Start()) return [new("default", "System default")];
            var output = process.StandardOutput.ReadToEndAsync(deadline.Token);
            var errors = process.StandardError.ReadToEndAsync(deadline.Token);
            await process.WaitForExitAsync(deadline.Token);
            await errors;
            return process.ExitCode == 0 ? ParseCatalog(await output) : [new("default", "System default")];
        }
        catch (Exception ex) when (ex is OperationCanceledException or IOException
            or InvalidOperationException or System.ComponentModel.Win32Exception)
        {
            try { if (!process.HasExited) process.Kill(entireProcessTree: true); }
            catch (Exception kill) when (kill is InvalidOperationException or System.ComponentModel.Win32Exception) { }
            return [new("default", "System default")];
        }
    }
}
