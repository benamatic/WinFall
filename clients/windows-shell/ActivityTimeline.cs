using System.Collections.ObjectModel;
using System.Diagnostics;

namespace WinFall.WindowsShell;

/// <summary>Bounded local replay of observed process events. No command payloads are retained.</summary>
public sealed class ActivityTimeline
{
    public const int Capacity = 256;
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private readonly ObservableCollection<ActivityStep> _steps = [];
    private int _nextStep;
    public ReadOnlyObservableCollection<ActivityStep> Steps { get; }

    public ActivityTimeline() => Steps = new(_steps);

    public void Record(FreefallUiEvent processEvent)
    {
        // Fixed display strings intentionally exclude model replies, transcripts,
        // command IDs, arguments, screenshot pixels and target descriptions.
        var summary = processEvent switch
        {
            FreefallUiEvent.SessionReady => "Session ready",
            FreefallUiEvent.TaskUpdate { State: "queued" } => "Task queued",
            FreefallUiEvent.TaskUpdate { State: "active" } => "Task active",
            FreefallUiEvent.TaskUpdate { State: "done" } => "Task marked done",
            FreefallUiEvent.TaskUpdate { State: "stopped" } => "Task marked stopped",
            FreefallUiEvent.AudioTaskSubmitted => "Voice task submitted",
            FreefallUiEvent.SteeringSubmitted => "Correction submitted",
            FreefallUiEvent.CompanionLabel { Label: "Speech committed" } => "Speech committed",
            FreefallUiEvent.CompanionLabel { Label: "Early intent" } => "Early intent",
            FreefallUiEvent.CompanionLabel { Label: "Steering" } => "Applying correction",
            FreefallUiEvent.TaskProgress => "Plan progress",
            FreefallUiEvent.CommandAcknowledgement { Succeeded: true } => "Native command acknowledged",
            FreefallUiEvent.CommandAcknowledgement { Succeeded: false } => "Native command unsuccessful",
            FreefallUiEvent.OnsetCapture capture => $"Speech-onset frame {(capture.Captured ? "available" : "held")} · {capture.DurationMs} ms",
            FreefallUiEvent.ConfirmationRequested => "Safety confirmation requested",
            FreefallUiEvent.ConfirmationResolved => "Safety confirmation resolved",
            FreefallUiEvent.SafetyNotice => "Safety event",
            FreefallUiEvent.Reply => "Reply received",
            FreefallUiEvent.TaskLifecycle { State: "finished" } => "Task finished",
            FreefallUiEvent.TaskLifecycle { State: "stopped" } => "Task stopped",
            FreefallUiEvent.TaskLifecycle { State: "failed" } => "Task failed",
            _ => null
        };

        if (summary is null) return;
        if (_steps.Count == Capacity) _steps.RemoveAt(0);
        _steps.Add(new ActivityStep(++_nextStep, DateTimeOffset.Now, _clock.Elapsed, summary));
    }

    public void Clear()
    {
        _steps.Clear();
        _nextStep = 0;
        _clock.Restart();
    }
}

public sealed record ActivityStep(int Number, DateTimeOffset ObservedAt, TimeSpan Elapsed, string Summary)
{
    public string Display => $"{Number}  +{Elapsed.TotalSeconds:F3}s   {Summary}";
}
