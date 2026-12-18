using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace WinFall.WindowsShell;

/// <summary>
/// Captures a short microphone sample with the bundled Windows client and
/// transcribes it with the bundled local Parakeet runtime.
///
/// The service intentionally keeps the WAV path session-only. It is created
/// under the user's temporary directory and removed in <see cref="finally"/>
/// after transcription, including failure and cancellation paths.
/// </summary>
public sealed class LocalSpeechService
{
    private const uint MaximumCaptureSeconds = 30;
    private const int MaximumOutputCharacters = 64 * 1024;
    private static readonly TimeSpan TranscriptionTimeout = TimeSpan.FromMinutes(2);

    /// <summary>
    /// Captures from the selected microphone and returns the local transcript.
    /// A null or blank device id lets the Rust helper use the Windows default
    /// input device.
    /// </summary>
    public async Task<string> TranscribeAsync(
        string? microphoneDeviceId,
        uint seconds,
        CancellationToken cancellationToken = default)
    {
        if (seconds == 0 || seconds > MaximumCaptureSeconds)
        {
            throw new ArgumentOutOfRangeException(
                nameof(seconds),
                seconds,
                $"Capture duration must be between 1 and {MaximumCaptureSeconds} seconds.");
        }

        cancellationToken.ThrowIfCancellationRequested();

        var baseDirectory = AppContext.BaseDirectory;
        var captureExecutable = Path.Combine(baseDirectory, "freefall-windows.exe");
        var pythonExecutable = ResolvePythonExecutable(baseDirectory);
        EnsureExecutableExists(captureExecutable, "The bundled Windows audio client was not found.");
        EnsureExecutableExists(pythonExecutable, "The bundled local Python runtime was not found.");

        var wavPath = Path.Combine(
            Path.GetTempPath(),
            $"WinFall-{Guid.NewGuid():N}.wav");

        try
        {
            var captureArguments = new List<string>
            {
                "--capture-wav",
                wavPath,
                "--seconds",
                seconds.ToString(System.Globalization.CultureInfo.InvariantCulture)
            };

            if (!string.IsNullOrWhiteSpace(microphoneDeviceId))
            {
                captureArguments.Add("--device-id");
                captureArguments.Add(microphoneDeviceId.Trim());
            }

            var captureResult = await RunProcessAsync(
                captureExecutable,
                captureArguments,
                Path.GetDirectoryName(captureExecutable)!,
                TimeSpan.FromSeconds(seconds + 10),
                cancellationToken);
            if (captureResult.ExitCode != 0)
            {
                throw new InvalidOperationException(FormatProcessFailure(
                    "Microphone capture failed",
                    captureResult));
            }

            if (!File.Exists(wavPath))
            {
                throw new InvalidOperationException("Microphone capture completed without producing a WAV file.");
            }

            var transcriptionResult = await RunProcessAsync(
                pythonExecutable,
                ["-I", "-B", "-m", "freefall.cli", "transcribe-wav", wavPath, "--stt", "parakeet:v3"],
                Path.GetDirectoryName(pythonExecutable)!,
                TranscriptionTimeout,
                cancellationToken);
            if (transcriptionResult.ExitCode != 0)
            {
                throw new InvalidOperationException(FormatProcessFailure(
                    "Local speech transcription failed",
                    transcriptionResult));
            }

            return ParseTranscript(transcriptionResult.StandardOutput);
        }
        finally
        {
            TryDelete(wavPath);
        }
    }

    private static string ResolvePythonExecutable(string baseDirectory)
    {
        // Installed packages put the shell and Rust helper in bin, with the
        // embedded runtime in the sibling brain directory. The first path is
        // also accepted for development layouts that copy brain under bin.
        var candidates = new[]
        {
            Path.Combine(baseDirectory, "brain", "python", "python.exe"),
            Path.GetFullPath(Path.Combine(baseDirectory, "..", "brain", "python", "python.exe"))
        };

        return candidates.FirstOrDefault(File.Exists) ?? candidates[0];
    }

    private static void EnsureExecutableExists(string path, string message)
    {
        if (!File.Exists(path))
        {
            throw new FileNotFoundException(message, path);
        }
    }

    private static async Task<ProcessResult> RunProcessAsync(
        string executable,
        IEnumerable<string> arguments,
        string workingDirectory,
        TimeSpan timeout,
        CancellationToken cancellationToken)
    {
        using var process = new Process
        {
            StartInfo = new ProcessStartInfo
            {
                FileName = executable,
                WorkingDirectory = workingDirectory,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true
            }
        };

        foreach (var argument in arguments)
        {
            process.StartInfo.ArgumentList.Add(argument);
        }

        if (!process.Start())
        {
            throw new InvalidOperationException($"Could not start {Path.GetFileName(executable)}.");
        }

        // Read both streams at once so a verbose child cannot block on a full
        // stderr pipe while the caller waits for stdout (or vice versa).
        var standardOutputTask = ReadOutputAsync(process.StandardOutput);
        var standardErrorTask = ReadOutputAsync(process.StandardError);
        using var timeoutSource = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeoutSource.CancelAfter(timeout);

        try
        {
            await process.WaitForExitAsync(timeoutSource.Token);
        }
        catch
        {
            TryKill(process);
            await WaitForExitAfterKillAsync(process);
            await Task.WhenAll(standardOutputTask, standardErrorTask);
            throw;
        }

        var output = await standardOutputTask;
        var error = await standardErrorTask;
        return new ProcessResult(process.ExitCode, output, error);
    }

    private static async Task<string> ReadOutputAsync(StreamReader reader)
    {
        var output = new StringBuilder();
        while (await reader.ReadLineAsync() is { } line)
        {
            if (output.Length < MaximumOutputCharacters)
            {
                var remaining = MaximumOutputCharacters - output.Length;
                if (output.Length > 0)
                {
                    output.AppendLine();
                    remaining--;
                }

                if (remaining > 0)
                {
                    output.Append(line.AsSpan(0, Math.Min(line.Length, remaining)));
                }
            }
        }

        return output.ToString();
    }

    private static async Task WaitForExitAfterKillAsync(Process process)
    {
        try
        {
            await process.WaitForExitAsync();
        }
        catch (InvalidOperationException)
        {
            // The process may have exited between the timeout and Kill call.
        }
    }

    private static void TryKill(Process process)
    {
        try
        {
            if (!process.HasExited)
            {
                process.Kill(entireProcessTree: true);
            }
        }
        catch (InvalidOperationException)
        {
            // The process exited while cancellation was being handled.
        }
    }

    private static string ParseTranscript(string standardOutput)
    {
        if (string.IsNullOrWhiteSpace(standardOutput))
        {
            throw new InvalidOperationException("The local speech process returned no transcript.");
        }

        try
        {
            using var document = JsonDocument.Parse(standardOutput);
            var root = document.RootElement;
            if (root.ValueKind == JsonValueKind.String)
            {
                return RequireTranscript(root.GetString());
            }

            if (root.ValueKind != JsonValueKind.Object)
            {
                throw new InvalidOperationException("The local speech process returned an invalid transcript JSON value.");
            }

            if (root.TryGetProperty("error", out var error) &&
                (error.ValueKind == JsonValueKind.True ||
                 (error.ValueKind == JsonValueKind.String && !string.IsNullOrWhiteSpace(error.GetString()))))
            {
                throw new InvalidOperationException("The local speech process returned an error.");
            }

            foreach (var propertyName in new[] { "text", "transcript" })
            {
                if (root.TryGetProperty(propertyName, out var transcript) &&
                    transcript.ValueKind == JsonValueKind.String)
                {
                    return RequireTranscript(transcript.GetString());
                }
            }

            throw new InvalidOperationException("The local speech process returned JSON without a transcript.");
        }
        catch (JsonException ex)
        {
            throw new InvalidOperationException("The local speech process returned invalid JSON.", ex);
        }
    }

    private static string RequireTranscript(string? transcript)
    {
        var value = transcript?.Trim();
        if (string.IsNullOrWhiteSpace(value))
        {
            throw new InvalidOperationException("The local speech process returned a blank transcript.");
        }

        return value;
    }

    private static string FormatProcessFailure(string operation, ProcessResult result)
    {
        var detail = string.IsNullOrWhiteSpace(result.StandardError)
            ? result.StandardOutput.Trim()
            : result.StandardError.Trim();
        return string.IsNullOrWhiteSpace(detail)
            ? $"{operation} (exit code {result.ExitCode})."
            : $"{operation} (exit code {result.ExitCode}): {detail}";
    }

    private static void TryDelete(string path)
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
            // Cleanup is best effort; do not replace the useful capture or
            // transcription exception with a temporary-file cleanup error.
        }
        catch (UnauthorizedAccessException)
        {
            // See the IOException case above.
        }
    }

    private sealed record ProcessResult(int ExitCode, string StandardOutput, string StandardError);
}
