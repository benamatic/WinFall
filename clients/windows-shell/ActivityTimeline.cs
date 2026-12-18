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
    private bool? _captureAvailable;
    public ReadOnlyObservableCollection<ActivityStep> Steps { get; }

    public ActivityTimeline() => Steps = new(_steps);

    public void Record(FreefallUiEvent processEvent)
    {
        if (processEvent is FreefallUiEvent.ConnectionEstablished)
            _captureAvailable = null;
        if (processEvent is FreefallUiEvent.CaptureState captureState)
        {
            // Periodic heartbeats should not evict action and safety evidence.
            if (_captureAvailable == captureState.Captured) return;
            _captureAvailable = captureState.Captured;
        }
        // Fixed display strings intentionally exclude model replies, transcripts,
        // command IDs, arguments, screenshot pixels and target descriptions.
        var summary = processEvent switch
        {
            FreefallUiEvent.ConnectionEstablished => "Session connected",
            FreefallUiEvent.SessionReady => "Session ready",
            FreefallUiEvent.TaskUpdate { State: "queued" } => "Task queued",
            FreefallUiEvent.TaskUpdate { State: "active" } => "Task active",
            FreefallUiEvent.TaskUpdate { State: "done" } => "Task reported done",
            FreefallUiEvent.TaskUpdate { State: "stopped" } => "Task marked stopped",
            FreefallUiEvent.AudioTaskSubmitted => "Voice task submitted",
            FreefallUiEvent.SteeringSubmitted => "Correction submitted",
            FreefallUiEvent.CompanionLabel { Label: "Speech committed" } => "Speech committed",
            FreefallUiEvent.CompanionLabel { Label: "Early intent" } => "Early intent",
            FreefallUiEvent.CompanionLabel { Label: "Steering" } => "Applying correction",
            FreefallUiEvent.TaskProgress => "Plan reported ready",
            FreefallUiEvent.CommandAcknowledgement acknowledgement => acknowledgement.Summary,
            FreefallUiEvent.PrivacyDisclosure => "Privacy disclosure received",
            FreefallUiEvent.CaptureState capture => $"Capture {(capture.Captured ? "available" : "held")} · {capture.DurationMs} ms",
            FreefallUiEvent.OnsetCapture capture => $"Speech-onset frame {(capture.Captured ? "available" : "held")} · {capture.DurationMs} ms",
            FreefallUiEvent.ConfirmationRequested => "Safety confirmation requested",
            FreefallUiEvent.ConfirmationResolved => "Safety confirmation resolved",
            FreefallUiEvent.SafetyNotice => "Safety event",
            FreefallUiEvent.Diagnostic { Code: "consent" } => "Consent notice received",
            FreefallUiEvent.Diagnostic { Code: "audio_refused" } => "Voice input refused",
            FreefallUiEvent.Diagnostic { Severity: FreefallEventSeverity.Error } => "Client error reported",
            FreefallUiEvent.Reply => "Reply received",
            FreefallUiEvent.TaskLifecycle { State: "finished" } => "Task session finished",
            FreefallUiEvent.TaskLifecycle { State: "stopped" } => "Task stopped",
            FreefallUiEvent.TaskLifecycle { State: "failed" } => "Task failed",
            _ => null
        };

        if (summary is null) return;
        var phase = processEvent switch
        {
            FreefallUiEvent.ConnectionEstablished or FreefallUiEvent.SessionReady => "Session",
            FreefallUiEvent.TaskProgress => "Plan",
            FreefallUiEvent.CommandAcknowledgement { Succeeded: true, Observation: CommandObservation.Simulation } => "Simulation",
            FreefallUiEvent.CommandAcknowledgement { Succeeded: true, Observation: CommandObservation.Readback or CommandObservation.Selection } => "Readback",
            FreefallUiEvent.CommandAcknowledgement => "Acknowledgement",
            FreefallUiEvent.PrivacyDisclosure or FreefallUiEvent.ConfirmationRequested or FreefallUiEvent.ConfirmationResolved or FreefallUiEvent.SafetyNotice => "Safety",
            FreefallUiEvent.CaptureState or FreefallUiEvent.OnsetCapture => "Capture",
            FreefallUiEvent.AudioTaskSubmitted or FreefallUiEvent.SteeringSubmitted or FreefallUiEvent.CompanionLabel => "Voice",
            FreefallUiEvent.Diagnostic => "Notice",
            _ => "Task report"
        };
        if (_steps.Count == Capacity) _steps.RemoveAt(0);
        _steps.Add(new ActivityStep(++_nextStep, DateTimeOffset.Now, _clock.Elapsed, summary, phase));
    }

    public void Clear()
    {
        _steps.Clear();
        _nextStep = 0;
        _captureAvailable = null;
        _clock.Restart();
    }
}

public sealed record ActivityStep(int Number, DateTimeOffset ObservedAt, TimeSpan Elapsed, string Summary, string Phase)
{
    public string Display => $"{Number}  +{Elapsed.TotalSeconds:F3}s  ·  {Phase}  ·  {Summary}";
}
