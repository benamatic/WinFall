using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace WinFall.WindowsShell;

/// <summary>
/// Owns process lifetime and diagnostic streams only. It deliberately does
/// not inspect, validate, or reinterpret arguments supplied by a facade.
/// </summary>
public sealed class FreefallProcessController : IProcessController
{
    private readonly string _executablePath;
    private readonly object _gate = new();
    private readonly SemaphoreSlim _inputGate = new(1, 1);
    private Process? _process;
    private Task? _stopTask;
    private bool _stopRequested;
    private bool _disposed;
    private long _sessionGeneration;

    public FreefallProcessController(string? executablePath = null)
    {
        _executablePath = executablePath
            ?? Path.Combine(AppContext.BaseDirectory, "freefall-windows.exe");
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

    public event EventHandler<ProcessOutputEventArgs>? OutputReceived;
    public event EventHandler<ProcessExitedEventArgs>? ProcessExited;
    public long SessionGeneration => Interlocked.Read(ref _sessionGeneration);

    public Task StartAsync(
        ProcessLaunchRequest request,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(request);
        cancellationToken.ThrowIfCancellationRequested();

        Process process;
        Process? exitedProcess;
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_process is { HasExited: false })
            {
                throw new InvalidOperationException("The freefall client is already running.");
            }

            exitedProcess = _process;
            _process = null;

            process = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = _executablePath,
                    WorkingDirectory = request.WorkingDirectory ?? AppContext.BaseDirectory,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    RedirectStandardInput = true,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    StandardInputEncoding = new UTF8Encoding(false),
                    StandardOutputEncoding = Encoding.UTF8,
                    StandardErrorEncoding = Encoding.UTF8
                },
                EnableRaisingEvents = true
            };

            foreach (var argument in request.Arguments)
            {
                process.StartInfo.ArgumentList.Add(argument);
            }

            process.OutputDataReceived += OnOutputDataReceived;
            process.ErrorDataReceived += OnErrorDataReceived;
            process.Exited += OnProcessExited;
            Interlocked.Increment(ref _sessionGeneration);
            _process = process;
        }

        if (exitedProcess is not null)
        {
            ReapProcess(exitedProcess);
        }

        try
        {
            if (!process.Start())
            {
                throw new InvalidOperationException("The freefall client could not be started.");
            }

            process.BeginOutputReadLine();
            process.BeginErrorReadLine();
            Emit(ProcessOutputKind.Lifecycle, $"Started {_executablePath}.");
            return Task.CompletedTask;
        }
        catch
        {
            lock (_gate)
            {
                if (ReferenceEquals(_process, process))
                {
                    _process = null;
                }
            }

            process.Dispose();
            throw;
        }
    }

    public Task SendTextAsync(string text, bool spoken, CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "text", text, spoken }, cancellationToken);
    public Task SendAudioStartAsync(CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "audio_start" }, cancellationToken);
    public Task SendAudioChunkAsync(string pcm, CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "audio", pcm }, cancellationToken);
    public Task SendAudioEndAsync(CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "audio_end" }, cancellationToken);
    public Task SendMemoryAsync(string text, CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "memory", text }, cancellationToken);
    public Task SendConfirmationAsync(string id, bool approved, CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "confirm", confirm_id = id, approved }, cancellationToken);
    public Task SendTaskActionAsync(string action, string id, CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = action, task_id = id }, cancellationToken);

    public Task StopNowAsync(CancellationToken cancellationToken = default) =>
        SendCommandAsync(new { type = "stop" }, cancellationToken);

    private async Task SendCommandAsync(object command, CancellationToken cancellationToken)
    {
        Process process;
        lock (_gate)
            process = _process is { HasExited: false } active
                ? active : throw new InvalidOperationException("The client session is unavailable.");

        // Pipe writes and the serial input gate do not use WPF state. Keep
        // queued PCM and Stop writes moving even while the UI is rendering.
        await _inputGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            lock (_gate)
            {
                if (!ReferenceEquals(_process, process) || process.HasExited)
                    throw new InvalidOperationException("The client session changed before the command could be sent.");
            }
            await process.StandardInput.WriteLineAsync(JsonSerializer.Serialize(command).AsMemory(), cancellationToken)
                .ConfigureAwait(false);
            await process.StandardInput.FlushAsync(cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            _inputGate.Release();
        }
    }

    public Task StopAsync(CancellationToken cancellationToken = default)
    {
        Process? process;
        lock (_gate)
        {
            if (_stopTask is not null)
            {
                return _stopTask;
            }

            process = _process;
            if (process is null)
            {
                return Task.CompletedTask;
            }

            _stopTask = StopProcessAsync(process, cancellationToken);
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

    private async Task StopProcessAsync(Process process, CancellationToken cancellationToken)
    {
        lock (_gate)
        {
            if (ReferenceEquals(_process, process))
            {
                _stopRequested = true;
            }
        }

        if (process.HasExited)
        {
            ReapProcess(process);
            return;
        }

        Emit(ProcessOutputKind.Lifecycle, "Stopping freefall client.");
        try
        {
            // Give the client its documented stop signal first. The process
            // tree is still terminated below if the client cannot converge.
            try
            {
                await SendCommandAsync(new { type = "exit" }, cancellationToken);
            }
            catch (IOException)
            {
                // The child may have closed stdin while it was exiting.
            }
            catch (InvalidOperationException)
            {
                // The child may have been reaped between the state check and write.
            }

            using var grace = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            grace.CancelAfter(TimeSpan.FromSeconds(3));
            try
            {
                await process.WaitForExitAsync(grace.Token);
                process.WaitForExit();
                ReapProcess(process);
                return;
            }
            catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
            {
                // The documented stop signal did not converge quickly enough.
            }

            process.Kill(entireProcessTree: true);
        }
        catch (InvalidOperationException)
        {
            // It exited between the check and Kill; the Exited handler reaps it.
        }

        await process.WaitForExitAsync(cancellationToken);
        process.WaitForExit();
        ReapProcess(process);
    }

    public async ValueTask DisposeAsync()
    {
        Process? process;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            process = _process;
        }

        if (process is { HasExited: false })
        {
            await StopAsync();
        }
        else if (process is not null)
        {
            ReapProcess(process);
        }
    }

    private void OnOutputDataReceived(object sender, DataReceivedEventArgs e)
    {
        lock (_gate)
        {
            if (ReferenceEquals(_process, sender) && e.Data is not null)
            {
                Emit(ProcessOutputKind.StandardOutput, e.Data);
            }
        }
    }

    private void OnErrorDataReceived(object sender, DataReceivedEventArgs e)
    {
        lock (_gate)
        {
            if (ReferenceEquals(_process, sender) && e.Data is not null)
            {
                Emit(ProcessOutputKind.StandardError, e.Data);
            }
        }
    }

    private void OnProcessExited(object? sender, EventArgs e)
    {
        if (sender is not Process process)
        {
            return;
        }

        int? exitCode = null;
        try
        {
            exitCode = process.ExitCode;
        }
        catch (InvalidOperationException)
        {
            // The process handle was already closed; retain an unknown code.
        }

        bool stopRequested;
        long generation;
        lock (_gate)
        {
            if (!ReferenceEquals(_process, process)) return;
            stopRequested = _stopRequested;
            generation = SessionGeneration;
        }

        ProcessExited?.Invoke(this, new ProcessExitedEventArgs(exitCode, stopRequested, generation));
    }

    private void ReapProcess(Process process)
    {
        lock (_gate)
        {
            if (ReferenceEquals(_process, process))
            {
                _process = null;
                _stopRequested = false;
            }
        }

        process.OutputDataReceived -= OnOutputDataReceived;
        process.ErrorDataReceived -= OnErrorDataReceived;
        process.Exited -= OnProcessExited;
        process.Dispose();
    }

    private void Emit(ProcessOutputKind kind, string text)
    {
        OutputReceived?.Invoke(this, new ProcessOutputEventArgs(kind, text, SessionGeneration));
    }
}
