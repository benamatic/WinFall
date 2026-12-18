using System.Text.RegularExpressions;

namespace WinFall.WindowsShell;

public enum FreefallEventSeverity
{
    Info,
    Warning,
    Error
}

public enum CommandObservation
{
    Acknowledgement,
    Simulation,
    Readback,
    Selection,
    NonInput
}

/// <summary>
/// Typed, presentation-safe events derived from the existing freefall-windows
/// line output. These records intentionally contain summaries rather than
/// command arguments, frame data, URLs, owner tokens, or raw request bodies.
/// </summary>
public abstract record FreefallUiEvent
{
    public sealed record ConnectionEstablished(string SessionId, string Brain) : FreefallUiEvent;
    public sealed record BrainVerification(bool Verified) : FreefallUiEvent;
    public sealed record PrivacyDisclosure(string Summary, bool VoiceLocal = false, string? Provider = null, string? Decider = null) : FreefallUiEvent;
    public sealed record ConnectionInfo(string Summary) : FreefallUiEvent;
    public sealed record TaskProgress(string Summary) : FreefallUiEvent;
    public sealed record CommandAcknowledgement(bool Succeeded, CommandObservation Observation = CommandObservation.Acknowledgement) : FreefallUiEvent
    {
        public string Summary => !Succeeded ? "Native command unsuccessful" : Observation switch
        {
            CommandObservation.Simulation => "Dry-run command simulated",
            CommandObservation.Readback => "Native operation readback verified",
            CommandObservation.Selection => "Native selection verified",
            CommandObservation.NonInput => "Non-input command acknowledged",
            _ => "Native command acknowledged"
        };
    }
    public sealed record CaptureState(bool Captured, uint DurationMs) : FreefallUiEvent;
    public sealed record OnsetCapture(bool Captured, uint DurationMs) : FreefallUiEvent;
    public sealed record TaskUpdate(string Id, string State, string Title, string? Origin = null) : FreefallUiEvent;
    public sealed record CompanionLabel(string Label, string? Detail) : FreefallUiEvent;
    public sealed record CompanionDrawing(CompanionMark Mark) : FreefallUiEvent;
    public sealed record ConfirmationRequested(string Id, string Summary, double CountdownSeconds) : FreefallUiEvent;
    public sealed record ConfirmationResolved(string Id) : FreefallUiEvent;
    public sealed record Reply(string Text) : FreefallUiEvent;
    public sealed record SessionReady : FreefallUiEvent;
    public sealed record AudioTaskSubmitted : FreefallUiEvent;
    public sealed record SteeringSubmitted : FreefallUiEvent;
    public sealed record TaskLifecycle(string State) : FreefallUiEvent;
    public sealed record SafetyNotice(string Summary, FreefallEventSeverity Severity) : FreefallUiEvent;
    public sealed record Diagnostic(
        string Summary,
        FreefallEventSeverity Severity,
        string Source,
        string? Code = null) : FreefallUiEvent;
    public sealed record Lifecycle(string Summary) : FreefallUiEvent;
}

public static partial class FreefallOutputParser
{
    [GeneratedRegex(@"^session\s+(?<session>[^\s]+)\s+with\s+(?<brain>.+)$", RegexOptions.IgnoreCase)]
    private static partial Regex SessionLineRegex();

    [GeneratedRegex(@"^(?<id>[^\s]+)\s+ok=(?<ok>true|false)(?:\s+(?<detail>.*))?$", RegexOptions.IgnoreCase)]
    private static partial Regex CommandResultRegex();

    public static FreefallUiEvent Parse(ProcessOutputKind kind, string text)
    {
        var line = text.Trim();
        if (line.Length == 0)
        {
            return new FreefallUiEvent.Diagnostic("Client emitted an empty diagnostic line.", FreefallEventSeverity.Info, "session");
        }

        if (kind == ProcessOutputKind.Lifecycle)
        {
            return new FreefallUiEvent.Lifecycle(SafeSummary(line));
        }

        var session = SessionLineRegex().Match(line);
        if (session.Success)
        {
            return new FreefallUiEvent.ConnectionEstablished(
                SafeToken(session.Groups["session"].Value),
                SafeBrainLabel(session.Groups["brain"].Value));
        }

        if (line.StartsWith("brain verified:", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.BrainVerification(true);
        }

        if (line.StartsWith("brain not verified:", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.BrainVerification(false);
        }

        if (line.StartsWith("Freefall is sharing ", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.PrivacyDisclosure(
                "Privacy disclosure received: the client identified the capture scope and brain recipient before capture.");
        }

        if (line.StartsWith("connected, no screen sent", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.ConnectionInfo("Connected; no screen was sent (connection check only).");
        }

        if (line.StartsWith("first capture sent no frame", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.SafetyNotice(
                "The first capture produced no frame; the client did not have usable visual input.",
                FreefallEventSeverity.Warning);
        }

        if (line.StartsWith("stopped:", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.SafetyNotice("The client reported a user stop.", FreefallEventSeverity.Info);
        }

        if (line.StartsWith("released:", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.SafetyNotice("Held input was released by the client.", FreefallEventSeverity.Info);
        }

        var result = CommandResultRegex().Match(line);
        if (result.Success)
        {
            var ok = result.Groups["ok"].Value.Equals("true", StringComparison.OrdinalIgnoreCase);
            return new FreefallUiEvent.CommandAcknowledgement(ok);
        }

        if (line.StartsWith("say:", StringComparison.OrdinalIgnoreCase))
        {
            return new FreefallUiEvent.Reply(line[4..].Trim());
        }

        var withoutPrefix = line;
        var source = kind == ProcessOutputKind.StandardError ? "brain" : "session";
        if (line.StartsWith("error:", StringComparison.OrdinalIgnoreCase))
        {
            withoutPrefix = line[6..].Trim();
            return new FreefallUiEvent.Diagnostic(
                SafeSummary(withoutPrefix),
                FreefallEventSeverity.Error,
                source,
                ExtractCode(withoutPrefix));
        }

        if (line.StartsWith("capture:", StringComparison.OrdinalIgnoreCase))
        {
            withoutPrefix = line[8..].Trim();
            return new FreefallUiEvent.Diagnostic(
                $"Capture: {SafeSummary(withoutPrefix)}",
                FreefallEventSeverity.Warning,
                "privacy",
                ExtractCode(withoutPrefix));
        }

        if (line.StartsWith("log:", StringComparison.OrdinalIgnoreCase))
        {
            withoutPrefix = line[4..].Trim();
            var severity = LooksLikeError(withoutPrefix)
                ? FreefallEventSeverity.Warning
                : FreefallEventSeverity.Info;
            return new FreefallUiEvent.Diagnostic(
                $"Client log: {SafeSummary(withoutPrefix)}",
                severity,
                "session",
                ExtractCode(withoutPrefix));
        }

        return new FreefallUiEvent.Diagnostic(
            SafeSummary(line),
            kind == ProcessOutputKind.StandardError ? FreefallEventSeverity.Warning : FreefallEventSeverity.Info,
            source);
    }

    public static string DisplayText(ProcessOutputKind kind, string original, FreefallUiEvent parsed)
    {
        var prefix = kind switch
        {
            ProcessOutputKind.StandardError => "[stderr] ",
            ProcessOutputKind.Lifecycle => "[shell] ",
            _ => "[stdout] "
        };
        return prefix + (parsed switch
        {
            FreefallUiEvent.ConnectionEstablished e => $"Connected: session {e.SessionId} ({e.Brain}).",
            FreefallUiEvent.BrainVerification e => e.Verified
                ? "Brain verified for this launch."
                : "Brain was not verified as owned by this launch.",
            FreefallUiEvent.PrivacyDisclosure e => e.Summary,
            FreefallUiEvent.ConnectionInfo e => e.Summary,
            FreefallUiEvent.TaskProgress e => e.Summary,
            FreefallUiEvent.CommandAcknowledgement e => e.Summary + ".",
            FreefallUiEvent.CaptureState e => $"Capture {(e.Captured ? "available" : "held")} ({e.DurationMs} ms).",
            FreefallUiEvent.OnsetCapture e => $"Speech-onset frame {(e.Captured ? "available" : "held")} ({e.DurationMs} ms).",
            FreefallUiEvent.TaskUpdate e => $"Task {e.State}: {SafeSummary(e.Title)}",
            FreefallUiEvent.CompanionLabel e => "Companion: " + SafeSummary(e.Label),
            FreefallUiEvent.CompanionDrawing e => "Companion mark: " + e.Mark.Kind,
            FreefallUiEvent.ConfirmationRequested => "Safety confirmation requested.",
            FreefallUiEvent.ConfirmationResolved => "Safety confirmation resolved.",
            FreefallUiEvent.Reply => "Reply received.",
            FreefallUiEvent.SessionReady => "Session ready.",
            FreefallUiEvent.AudioTaskSubmitted => "Local speech task submitted.",
            FreefallUiEvent.SteeringSubmitted => "Steering request submitted.",
            FreefallUiEvent.TaskLifecycle e => "Task " + e.State,
            FreefallUiEvent.SafetyNotice e => e.Summary,
            FreefallUiEvent.Diagnostic e => FormatDiagnostic(e),
            FreefallUiEvent.Lifecycle e => e.Summary,
            _ => SafeSummary(original)
        });
    }

    private static string FormatDiagnostic(FreefallUiEvent.Diagnostic diagnostic)
    {
        var code = string.IsNullOrWhiteSpace(diagnostic.Code) ? string.Empty : $" [{diagnostic.Code}]";
        return $"{diagnostic.Source}{code}: {diagnostic.Summary}";
    }

    private static string SafeSummary(string value)
    {
        var redacted = SecretRedactor.RedactTaskPreview(value.Trim());
        return redacted.Length <= 240 ? redacted : redacted[..240] + "…";
    }

    private static string SafeToken(string value)
    {
        var token = value.Trim();
        return token.Length <= 80 ? token : token[..80] + "…";
    }

    private static string SafeBrainLabel(string value)
    {
        if (Uri.TryCreate(value.Trim(), UriKind.Absolute, out var uri))
        {
            return $"{uri.Scheme}://{uri.Host}";
        }

        return SafeSummary(value);
    }

    private static string? ExtractCode(string value)
    {
        var code = value.Split(new[] { ':', ' ', '\t', '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries).FirstOrDefault();
        return code is not null && code.Length <= 64 && code.All(c => char.IsLetterOrDigit(c) || c is '_' or '-')
            ? code
            : null;
    }

    private static bool LooksLikeError(string value) =>
        value.Contains("error", StringComparison.OrdinalIgnoreCase)
        || value.Contains("refus", StringComparison.OrdinalIgnoreCase)
        || value.Contains("fail", StringComparison.OrdinalIgnoreCase)
        || value.Contains("no frame", StringComparison.OrdinalIgnoreCase);
}
