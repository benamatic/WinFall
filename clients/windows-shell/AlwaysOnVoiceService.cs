using System;
using System.IO;
using System.Linq;
using System.Diagnostics;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

namespace WinFall.WindowsShell;

public sealed record VoicePartialEvent(string Text, string Stable);

/// <summary>
/// Owns the always-on, local microphone listener for the WPF shell.
///
/// The listener is deliberately a child of the bundled Python runtime. It
/// receives no output path and has no network connection: audio is captured
/// in <c>voice-listen</c>. It transcribes locally or emits PCM frames only
/// when the shell has enabled the verified local session. If the bundled runtime is
/// absent, this service refuses to start rather than falling back to a system
/// Python or a network speech provider.
/// </summary>
public sealed class AlwaysOnVoiceService : IAsyncDisposable
{
    private const int MaximumEventLineCharacters = 128 * 1024;

    private readonly string _pythonExecutable;
    private readonly object _gate = new();
    private readonly SemaphoreSlim _inputGate = new(1, 1);
    private Process? _process;
    private CancellationTokenSource? _lifetimeCancellation;
    private Task? _monitorTask;
    private Task? _stopTask;
    private bool _stopRequested;
    private bool _disposed;

    /// <summary>
    /// Creates a listener using the Python runtime bundled with the installed
    /// shell. The optional path exists for isolated tests and must still point
    /// to a caller-supplied bundled runtime; no PATH lookup is performed.
    /// </summary>
    public AlwaysOnVoiceService(string? pythonExecutable = null)
    {
        _pythonExecutable = pythonExecutable ?? ResolveBundledPythonExecutable();
    }

    public bool IsRunning
    {
        get
        {
            lock (_gate)
            {
                return _process is { HasExited: false };
            }
        }
    }

    /// <summary>Raised when local speech produces a non-empty transcript.</summary>
    public event EventHandler<string>? TranscriptReceived;
    public event EventHandler<VoicePartialEvent>? PartialReceived;
    public event EventHandler? AudioStarted;
    public event EventHandler<string>? AudioChunkReceived;
    public event EventHandler? AudioEnded;

    /// <summary>Raised for listener lifecycle and informational events.</summary>
    public event EventHandler<string>? StatusChanged;

    /// <summary>Raised for listener or child-process errors.</summary>
    public event EventHandler<string>? ErrorReceived;

    /// <summary>
    /// Starts one persistent local listener. No WAV or other audio file is
    /// created by this service.
    /// </summary>
    public Task StartAsync(CancellationToken cancellationToken = default) =>
        StartAsync("default", false, cancellationToken);

    public Task StartAsync(string microphoneDeviceId, CancellationToken cancellationToken = default) =>
        StartAsync(microphoneDeviceId, false, cancellationToken);

    public Task StartAsync(string microphoneDeviceId, bool holdToTalk, CancellationToken cancellationToken = default)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (!MicrophoneDeviceService.IsValidId(microphoneDeviceId))
            throw new ArgumentException("The microphone selection is invalid.", nameof(microphoneDeviceId));

        Process process;
        CancellationTokenSource lifetimeCancellation;
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_process is { HasExited: false })
            {
                throw new InvalidOperationException("The always-on voice listener is already running.");
            }

            // Fail closed: this is the only executable this service will run.
            if (!File.Exists(_pythonExecutable))
            {
                var exception = new FileNotFoundException(
                    "The bundled Python runtime was not found; always-on voice listening was not started.",
                    _pythonExecutable);
                RaiseError(exception);
                throw exception;
            }

            process = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = _pythonExecutable,
                    WorkingDirectory = Path.GetDirectoryName(_pythonExecutable) ?? AppContext.BaseDirectory,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    // voice-listen treats stdin EOF as an explicit shutdown
                    // signal. Keep this pipe open for the lifetime of the
                    // shell; StopAsync terminates the child process tree.
                    RedirectStandardInput = true,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true
                },
                EnableRaisingEvents = true
            };

            foreach (var argument in new[]
            {
                "-I", "-B", "-m", "freefall.cli", "voice-listen", "--stt", "parakeet:v3",
                "--stream-pcm", "--microphone-device", microphoneDeviceId
            })
            {
                process.StartInfo.ArgumentList.Add(argument);
            }

            if (holdToTalk)
                process.StartInfo.ArgumentList.Add("--hold-to-talk");

            lifetimeCancellation = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            _process = process;
            _lifetimeCancellation = lifetimeCancellation;
            _stopRequested = false;
        }

        try
        {
            StatusChanged?.Invoke(this, "Starting");
            if (!process.Start())
            {
                throw new InvalidOperationException("The bundled Python voice listener could not be started.");
            }

            var standardOutputTask = ReadStandardOutputAsync(process, lifetimeCancellation.Token);
            var standardErrorTask = DrainStandardErrorAsync(process, lifetimeCancellation.Token);
            _monitorTask = MonitorProcessAsync(
                process,
                standardOutputTask,
                standardErrorTask,
                lifetimeCancellation);

            lifetimeCancellation.Token.Register(() =>
            {
                lock (_gate)
                {
                    if (ReferenceEquals(_process, process) && !_stopRequested)
                    {
                        _ = StopAsync();
                    }
                }
            });
            return Task.CompletedTask;
        }
        catch
        {
            TryKill(process);
            process.Dispose();
            lifetimeCancellation.Dispose();
            lock (_gate)
            {
                if (ReferenceEquals(_process, process))
                {
                    _process = null;
                    _lifetimeCancellation = null;
                }
            }

            throw;
        }
    }

    public Task SetStreamingAsync(bool enabled) => SendControlAsync(new { type = "stream", enabled });

    public Task SetHoldingAsync(bool pressed, bool cancel = false) =>
        SendControlAsync(new { type = "hold", pressed, cancel });

    private async Task SendControlAsync(object command)
    {
        Process? process;
        lock (_gate)
            process = _process is { HasExited: false } ? _process : null;
        if (process is null) return;

        await _inputGate.WaitAsync().ConfigureAwait(false);
        try
        {
            lock (_gate)
                if (!ReferenceEquals(_process, process) || process.HasExited) return;
            await process.StandardInput.WriteLineAsync(JsonSerializer.Serialize(command)).ConfigureAwait(false);
            await process.StandardInput.FlushAsync().ConfigureAwait(false);
        }
        finally
        {
            _inputGate.Release();
        }
    }

    /// <summary>
    /// Stops the listener and terminates its complete child process tree.
    /// Cancellation is observed before stopping, while cleanup itself is
    /// allowed to converge so a Python descendant cannot remain recording.
    /// </summary>
    public Task StopAsync(CancellationToken cancellationToken = default)
    {
        lock (_gate)
        {
            if (_stopTask is not null)
            {
                return _stopTask;
            }

            if (_process is null)
            {
                return Task.CompletedTask;
            }

            _stopRequested = true;
            _stopTask = StopProcessAsync(_process, cancellationToken);
            var stopTask = _stopTask;
            _ = stopTask.ContinueWith(
                _ =>
                {
                    lock (_gate)
                    {
                        if (ReferenceEquals(_stopTask, stopTask))
                        {
                            _stopTask = null;
                        }
                    }
                },
                CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously,
                TaskScheduler.Default);
            return stopTask;
        }
    }

    public async ValueTask DisposeAsync()
    {
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
        }

        await StopAsync().ConfigureAwait(false);
    }

    private async Task StopProcessAsync(Process process, CancellationToken cancellationToken)
    {
        StatusChanged?.Invoke(this, "Stopping");

        CancellationTokenSource? lifetimeCancellation;
        Task? monitorTask;
        lock (_gate)
        {
            lifetimeCancellation = _lifetimeCancellation;
            monitorTask = _monitorTask;
        }

        lifetimeCancellation?.Cancel();
        TryKill(process);

        // The monitor drains both redirected streams before reaping the
        // process. Do not return until the entire process tree is gone.
        if (monitorTask is not null)
        {
            await monitorTask.ConfigureAwait(false);
        }
        else
        {
            try
            {
                await process.WaitForExitAsync().ConfigureAwait(false);
            }
            catch (InvalidOperationException)
            {
                // The process exited between the state check and cleanup.
            }

            ReapProcess(process);
        }
    }

    private async Task MonitorProcessAsync(
        Process process,
        Task standardOutputTask,
        Task standardErrorTask,
        CancellationTokenSource lifetimeCancellation)
    {
        try
        {
            await process.WaitForExitAsync().ConfigureAwait(false);
            await Task.WhenAll(standardOutputTask, standardErrorTask).ConfigureAwait(false);

            bool stopRequested;
            lock (_gate)
            {
                stopRequested = _stopRequested;
            }

            if (stopRequested)
            {
                StatusChanged?.Invoke(this, "Stopped");
            }
            else
            {
                var exitCode = TryGetExitCode(process);
                var exception = new InvalidOperationException(
                    $"The always-on voice listener exited unexpectedly (code {exitCode?.ToString() ?? "unknown"}).");
                RaiseError(exception);
            }
        }
        catch (Exception exception) when (exception is not OperationCanceledException)
        {
            RaiseError(exception);
        }
        finally
        {
            ReapProcess(process);
            lifetimeCancellation.Dispose();
        }
    }

    private async Task ReadStandardOutputAsync(Process process, CancellationToken cancellationToken)
    {
        try
        {
            while (await process.StandardOutput.ReadLineAsync(cancellationToken).ConfigureAwait(false) is { } line)
            {
                if (line.Length > MaximumEventLineCharacters)
                {
                    RaiseError(new InvalidOperationException("The voice listener returned an oversized JSON event."));
                    continue;
                }

                HandleJsonLine(line);
            }
        }
        catch (OperationCanceledException)
        {
            // StopAsync is terminating the child and its redirected streams.
        }
        catch (ObjectDisposedException)
        {
            // The process was reaped while its pipe was closing.
        }
        catch (IOException)
        {
            // The process tree was terminated while the pipe was closing.
        }
    }

    private async Task DrainStandardErrorAsync(Process process, CancellationToken cancellationToken)
    {
        try
        {
            while (await process.StandardError.ReadLineAsync(cancellationToken).ConfigureAwait(false) is { } line)
            {
                if (!string.IsNullOrWhiteSpace(line))
                {
                    RaiseError(new InvalidOperationException(line.Trim()));
                }
            }
        }
        catch (OperationCanceledException)
        {
            // StopAsync is terminating the child and its redirected streams.
        }
        catch (ObjectDisposedException)
        {
            // The process was reaped while its pipe was closing.
        }
        catch (IOException)
        {
            // The process tree was terminated while the pipe was closing.
        }
    }

    private void HandleJsonLine(string line)
    {
        if (string.IsNullOrWhiteSpace(line))
        {
            return;
        }

        try
        {
            using var document = JsonDocument.Parse(line);
            var root = document.RootElement;
            if (root.ValueKind != JsonValueKind.Object ||
                !root.TryGetProperty("event", out var eventProperty) ||
                eventProperty.ValueKind != JsonValueKind.String)
            {
                RaiseError(new InvalidOperationException("The voice listener returned JSON without an event type."));
                return;
            }

            var eventName = eventProperty.GetString()?.Trim().ToLowerInvariant();
            var value = ReadString(root, "text")
                ?? ReadString(root, "message")
                ?? ReadString(root, "error")
                ?? ReadString(root, "status")
                ?? ReadString(root, "state");

            if (eventName == "transcript")
            {
                if (!string.IsNullOrWhiteSpace(value))
                {
                    TranscriptReceived?.Invoke(this, value.Trim());
                }

                return;
            }
            if (eventName == "partial")
            {
                var text = ReadString(root, "text");
                if (!string.IsNullOrWhiteSpace(text))
                    PartialReceived?.Invoke(this, new(text, ReadString(root, "stable") ?? ""));
                return;
            }
            if (eventName == "audio-start")
            {
                AudioStarted?.Invoke(this, EventArgs.Empty);
                return;
            }
            if (eventName == "audio-chunk")
            {
                var pcm = ReadString(root, "pcm");
                if (!string.IsNullOrEmpty(pcm) && pcm.Length <= 32_000)
                    AudioChunkReceived?.Invoke(this, pcm);
                return;
            }
            if (eventName == "audio-end")
            {
                AudioEnded?.Invoke(this, EventArgs.Empty);
                return;
            }

            if (eventName is "error" or "failed" or "failure")
            {
                RaiseError(new InvalidOperationException(value ?? "The voice listener reported an error."));
                return;
            }

            StatusChanged?.Invoke(this, FormatStatus(eventName, value));
        }
        catch (JsonException exception)
        {
            RaiseError(new InvalidOperationException("The voice listener returned invalid JSON.", exception));
        }
    }

    private static string? ReadString(JsonElement root, string propertyName) =>
        root.TryGetProperty(propertyName, out var property) && property.ValueKind == JsonValueKind.String
            ? property.GetString()
            : null;

    private static string FormatStatus(string? eventName, string? value) => eventName switch
    {
        "starting" or "started" => "Starting",
        "listening" => "Listening",
        "hold-ready" => "Hold ready",
        "ready" => "Starting",
        "stopping" => "Stopping",
        "stopped" => "Stopped",
        _ => string.IsNullOrWhiteSpace(value) ? eventName ?? "Listening" : value.Trim()
    };

    private void ReapProcess(Process process)
    {
        lock (_gate)
        {
            if (ReferenceEquals(_process, process))
            {
                _process = null;
                _lifetimeCancellation = null;
                _monitorTask = null;
                _stopRequested = false;
            }
        }

        process.Dispose();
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
            // The process exited between the check and Kill.
        }
    }

    private static int? TryGetExitCode(Process process)
    {
        try
        {
            return process.ExitCode;
        }
        catch (InvalidOperationException)
        {
            return null;
        }
    }

    private static string ResolveBundledPythonExecutable()
    {
        var candidates = new[]
        {
            Path.Combine(AppContext.BaseDirectory, "brain", "python", "python.exe"),
            Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "brain", "python", "python.exe"))
        };

        // Return the installed-layout path even when it is absent so StartAsync
        // can fail closed with a useful, deterministic FileNotFoundException.
        return candidates.FirstOrDefault(File.Exists) ?? candidates[0];
    }

    private void RaiseError(Exception exception) => ErrorReceived?.Invoke(this, exception.Message);
}
