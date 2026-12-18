namespace WinFall.WindowsShell;

public sealed record ShellInputSnapshot(
    string TaskText,
    ShellMode Mode,
    DateTimeOffset RequestedAt,
    string BrainEndpoint,
    uint Seconds,
    string? PrivateApp,
    bool DisclosureAcknowledged,
    string Provider = "local",
    string Model = "local-default",
    string? MicrophoneDeviceId = null,
    bool DriveConsentAcknowledged = false,
    bool BackgroundScreenConsentAcknowledged = false,
    bool DesktopDriveConsentAcknowledged = false,
    uint ActionRatePerMinute = ShellSettingsDefaults.NormalActionRate);

public sealed record ProcessLaunchRequest(
    IReadOnlyList<string> Arguments,
    string? WorkingDirectory = null,
    PrivateTargetBinding? PrivateTarget = null)
{
    public bool MatchesSession(ProcessLaunchRequest other) =>
        Arguments.SequenceEqual(other.Arguments)
        && PrivateTarget?.ProcessId == other.PrivateTarget?.ProcessId
        && PrivateTarget?.WindowHandle == other.PrivateTarget?.WindowHandle;
}

public interface IShellCommandProvider
{
    bool TryCreateLaunchRequest(
        ShellInputSnapshot input,
        out ProcessLaunchRequest? request,
        out string diagnostic);
}

/// <summary>
/// Serializes the existing freefall-windows CLI contract. The shell owns no
/// target resolution or safety policy; those remain in the Rust facade/client.
/// </summary>
public sealed class CliShellCommandProvider : IShellCommandProvider
{
    public static string? SelectedProviderSpec(string provider, string model) => provider switch
    {
        "ollama" => $"ollama:{model.Trim()}",
        "chatgpt" => $"chatgpt:{(model.Trim().Equals("default", StringComparison.OrdinalIgnoreCase) ? "" : model.Trim())}",
        "local" => Environment.GetEnvironmentVariable("FREEFALL_PROVIDER", EnvironmentVariableTarget.User)
            ?? Environment.GetEnvironmentVariable("FREEFALL_PROVIDER"),
        _ => null
    };

    public bool TryCreateLaunchRequest(
        ShellInputSnapshot input,
        out ProcessLaunchRequest? request,
        out string diagnostic)
    {
        // Private targets are resolved once below so the binding attached to
        // the process request is the same identity the shell validated. The
        // shared boundary still validates every other typed shell field.
        var validation = ShellSafetyBoundary.Validate(input, resolvePrivateTarget: false);
        if (!validation.IsValid)
        {
            request = null;
            diagnostic = validation.Diagnostic;
            return false;
        }

        var privateApp = string.IsNullOrWhiteSpace(input.PrivateApp)
            ? null
            : input.PrivateApp.Trim();

        var args = new List<string>
        {
            "--brain", input.BrainEndpoint,
            "--session",
            "--mode", input.Mode.ToCliValue(),
            "--action-rate-per-minute", input.ActionRatePerMinute.ToString(System.Globalization.CultureInfo.InvariantCulture),
        };

        var expectedProvider = SelectedProviderSpec(input.Provider, input.Model);
        if ((expectedProvider?.StartsWith("ollama:", StringComparison.OrdinalIgnoreCase) == true
            || expectedProvider?.StartsWith("chatgpt:", StringComparison.OrdinalIgnoreCase) == true)
            && ShellSafetyBoundary.IsSafeSettingValue(expectedProvider))
        {
            var endpoint = new Uri(input.BrainEndpoint.Trim(), UriKind.Absolute);
            if (!endpoint.IsLoopback || endpoint.Scheme != "ws")
            {
                request = null;
                diagnostic = "Ollama and ChatGPT plan require a local WinFall brain endpoint (ws:// loopback).";
                return false;
            }
            args.Add("--expected-provider");
            args.Add(expectedProvider);
        }

        if (input.ActionRatePerMinute == ShellSettingsDefaults.FastActionRate && !args.Contains("--expected-provider"))
        {
            request = null;
            diagnostic = "Fast action speed requires an owner-verified local Ollama or ChatGPT plan brain.";
            return false;
        }
        if (input.Mode == ShellMode.Drive && privateApp is null && !args.Contains("--expected-provider"))
        {
            request = null;
            diagnostic = "Desktop Drive requires an owner-verified local Ollama or ChatGPT plan brain.";
            return false;
        }
        if (privateApp is not null)
        {
            args.Add("--private");
            args.Add(privateApp);
        }
        if (input.Mode == ShellMode.Drive)
            args.Add(privateApp is null ? "--desktop-drive-consent" : "--private-drive-consent");
        if (input.Mode == ShellMode.Background && privateApp is null && input.BackgroundScreenConsentAcknowledged)
            args.Add("--background-screen-consent");

        args.Add("--seconds");
        args.Add(input.Seconds.ToString(System.Globalization.CultureInfo.InvariantCulture));
        // The shell presents the disclosure and requires acknowledgement
        // before this adapter is called. --yes is the existing CLI contract.
        args.Add("--yes");

        PrivateTargetBinding? binding = null;
        if (privateApp is not null
            && !PrivateTargetResolver.TryResolve(privateApp, out binding, out diagnostic))
        {
            request = null;
            return false;
        }

        request = new ProcessLaunchRequest(args, PrivateTarget: binding);
        diagnostic = binding is null
            ? "Prepared the existing freefall-windows CLI invocation through the typed shell boundary."
            : "Prepared the existing freefall-windows CLI invocation with one live private target binding.";
        return true;
    }
}
