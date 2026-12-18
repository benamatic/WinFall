namespace WinFall.WindowsShell;

public enum ProcessOutputKind
{
    StandardOutput,
    StandardError,
    Lifecycle
}

public sealed class ProcessOutputEventArgs : EventArgs
{
    public ProcessOutputEventArgs(ProcessOutputKind kind, string text, long sessionGeneration = 0)
    {
        Kind = kind;
        Text = text;
        SessionGeneration = sessionGeneration;
    }

    public ProcessOutputKind Kind { get; }
    public string Text { get; }
    public long SessionGeneration { get; }
}

public sealed class ProcessExitedEventArgs : EventArgs
{
    public ProcessExitedEventArgs(int? exitCode, bool stopRequested = false, long sessionGeneration = 0)
    {
        ExitCode = exitCode;
        StopRequested = stopRequested;
        SessionGeneration = sessionGeneration;
    }

    public int? ExitCode { get; }
    public bool StopRequested { get; }
    public long SessionGeneration { get; }
}

public interface IProcessController : IAsyncDisposable
{
    bool IsRunning { get; }
    long SessionGeneration { get; }

    event EventHandler<ProcessOutputEventArgs>? OutputReceived;
    event EventHandler<ProcessExitedEventArgs>? ProcessExited;

    Task StartAsync(ProcessLaunchRequest request, CancellationToken cancellationToken = default);
    Task SendTextAsync(string text, bool spoken, CancellationToken cancellationToken = default);
    Task SendAudioStartAsync(CancellationToken cancellationToken = default);
    Task SendAudioChunkAsync(string pcm, CancellationToken cancellationToken = default);
    Task SendAudioEndAsync(CancellationToken cancellationToken = default);
    Task SendMemoryAsync(string text, CancellationToken cancellationToken = default);
    Task SendConfirmationAsync(string id, bool approved, CancellationToken cancellationToken = default);
    Task SendTaskActionAsync(string action, string id, CancellationToken cancellationToken = default);
    Task StopAsync(CancellationToken cancellationToken = default);
    Task StopNowAsync(CancellationToken cancellationToken = default);
}
