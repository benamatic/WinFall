using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace WinFall.WindowsShell;

public sealed record ChatGPTPlanStatus(string State)
{
    public bool SignedIn => State == "chatgpt";
    public string Description => State switch
    {
        "chatgpt" => "Signed in with ChatGPT. WinFall can use your existing ChatGPT plan.",
        "api-key" => "Codex is signed in with an API key. Sign in with ChatGPT to use your plan.",
        "signed-out" => "Codex is signed out. Sign in using Codex, then check again.",
        "unavailable" => "A trusted Codex CLI installation is unavailable.",
        _ => "ChatGPT sign-in status is unavailable. Check your Codex installation and retry."
    };
}

/// <summary>Queries the bundled provider's trusted Codex status; never reads authentication files.</summary>
public sealed class ChatGPTPlanService
{
    public static ChatGPTPlanStatus ParseStatus(string json)
    {
        try
        {
            if (json.Length > 8192) return new("unknown");
            using var document = JsonDocument.Parse(json);
            var state = document.RootElement.GetProperty("state").GetString();
            return new(state is "chatgpt" or "api-key" or "signed-out" or "unavailable" or "unknown"
                ? state : "unknown");
        }
        catch (Exception ex) when (ex is JsonException or KeyNotFoundException or InvalidOperationException)
        {
            return new("unknown");
        }
    }

    public async Task<ChatGPTPlanStatus> CheckAsync(CancellationToken cancellationToken = default)
    {
        var candidates = new[]
        {
            Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "brain", "python", "python.exe")),
            Path.Combine(AppContext.BaseDirectory, "brain", "python", "python.exe")
        };
        var bundled = candidates.FirstOrDefault(File.Exists);
        if (bundled is null) return new("unavailable");
        using var child = new Process
        {
            StartInfo = new ProcessStartInfo
            {
                FileName = bundled,
                WorkingDirectory = Path.GetDirectoryName(bundled)!,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8,
                StandardErrorEncoding = Encoding.UTF8
            }
        };
        foreach (var argument in new[] { "-I", "-B", "-m", "freefall.cli", "chatgpt-status", "--json" })
            child.StartInfo.ArgumentList.Add(argument);
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        deadline.CancelAfter(TimeSpan.FromSeconds(15));
        try
        {
            if (!child.Start()) return new("unavailable");
            var output = child.StandardOutput.ReadToEndAsync(deadline.Token);
            var errors = child.StandardError.ReadToEndAsync(deadline.Token);
            await child.WaitForExitAsync(deadline.Token);
            await errors;
            var status = await output;
            return child.ExitCode == 0 ? ParseStatus(status) : new("unknown");
        }
        catch (Exception ex) when (ex is OperationCanceledException or IOException
            or InvalidOperationException or System.ComponentModel.Win32Exception)
        {
            try { if (!child.HasExited) child.Kill(entireProcessTree: true); }
            catch (Exception kill) when (kill is InvalidOperationException or System.ComponentModel.Win32Exception) { }
            return new("unknown");
        }
    }
}
