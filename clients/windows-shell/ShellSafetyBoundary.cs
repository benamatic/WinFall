using System.Globalization;
using System.Net;

namespace WinFall.WindowsShell;

public sealed record ShellValidationResult(bool IsValid, string Diagnostic)
{
    public static ShellValidationResult Success(string diagnostic = "Launch request passed the shell safety boundary.") =>
        new(true, diagnostic);

    public static ShellValidationResult Failure(string diagnostic) => new(false, diagnostic);
}

/// <summary>
/// Presentation-side validation before the request reaches the Rust client.
/// Rust remains authoritative; this boundary prevents malformed or unsafe UI
/// values from becoming a process invocation.
/// </summary>
public static class ShellSafetyBoundary
{
    public static ShellValidationResult Validate(ShellInputSnapshot input, bool resolvePrivateTarget = true)
    {
        if (!input.DisclosureAcknowledged)
        {
            return ShellValidationResult.Failure("Privacy disclosure acknowledgement is required.");
        }

        if (string.IsNullOrWhiteSpace(input.TaskText))
        {
            return ShellValidationResult.Failure("Enter a task before starting the client.");
        }

        if (input.DesktopDriveConsentAcknowledged
            && (input.Mode != ShellMode.Drive || !string.IsNullOrWhiteSpace(input.PrivateApp) || input.DriveConsentAcknowledged))
            return ShellValidationResult.Failure("Desktop Drive consent applies only to an entire-desktop Drive session.");
        if (input.Mode == ShellMode.Drive)
        {
            if (string.IsNullOrWhiteSpace(input.PrivateApp))
            {
                if (!input.DesktopDriveConsentAcknowledged || input.DriveConsentAcknowledged)
                    return ShellValidationResult.Failure("Drive requires a visible private app with separate consent, or explicit entire-desktop Drive consent.");
            }
            else if (!input.DriveConsentAcknowledged)
                return ShellValidationResult.Failure("Private Drive mode requires separate explicit Drive consent.");
        }        if (input.Mode == ShellMode.Background && string.IsNullOrWhiteSpace(input.PrivateApp)
            && !input.BackgroundScreenConsentAcknowledged)
            return ShellValidationResult.Failure("Background requires a private app or explicit screen-wide Background consent.");

        if (!ShellSettingsDefaults.IsSupportedActionRate(input.ActionRatePerMinute))
            return ShellValidationResult.Failure("Choose Normal or Fast action speed.");

        if (input.Seconds is 0 or > 86_400)
        {
            return ShellValidationResult.Failure("Maximum seconds must be between 1 and 86400.");
        }

        if (!TryValidateEndpoint(input.BrainEndpoint, out var endpointDiagnostic))
        {
            return ShellValidationResult.Failure(endpointDiagnostic);
        }

        if (string.IsNullOrWhiteSpace(input.Provider) || string.IsNullOrWhiteSpace(input.Model))
        {
            return ShellValidationResult.Failure("Choose a provider and enter a model before starting the client.");
        }

        if (!IsSafeSettingValue(input.Provider) || !IsSafeSettingValue(input.Model))
        {
            return ShellValidationResult.Failure("Provider and model values contain unsupported control or secret-like text.");
        }

        if (resolvePrivateTarget && !string.IsNullOrWhiteSpace(input.PrivateApp)
            && !PrivateTargetResolver.TryResolve(input.PrivateApp, out _, out var targetDiagnostic))
        {
            return ShellValidationResult.Failure(targetDiagnostic);
        }

        return ShellValidationResult.Success();
    }

    public static bool TryValidateEndpoint(string endpoint, out string diagnostic)
    {
        diagnostic = "";
        if (!Uri.TryCreate(endpoint?.Trim(), UriKind.Absolute, out var uri)
            || uri.Scheme is not ("ws" or "wss")
            || !string.IsNullOrEmpty(uri.UserInfo)
            || !string.IsNullOrEmpty(uri.Query)
            || !string.IsNullOrEmpty(uri.Fragment))
        {
            diagnostic = "Brain endpoint must be an absolute ws:// or wss:// URL without credentials, query strings, or fragments.";
            return false;
        }

        if (IPAddress.TryParse(uri.Host, out _) || Uri.CheckHostName(uri.Host) is UriHostNameType.Dns or UriHostNameType.IPv4 or UriHostNameType.IPv6)
        {
            return true;
        }

        diagnostic = "Brain endpoint host is invalid.";
        return false;
    }

    public static bool IsSafeSettingValue(string? value)
    {
        if (string.IsNullOrWhiteSpace(value) || value.Length > 160 || value.Any(char.IsControl))
        {
            return false;
        }

        var lower = value.ToLowerInvariant();
        return !lower.Contains("api_key")
            && !lower.Contains("api-key")
            && !lower.Contains("token")
            && !lower.Contains("password")
            && !lower.Contains("secret")
            && !lower.Contains("bearer")
            && !lower.Contains("sk-");
    }

    public static string FormatSeconds(uint seconds) => seconds.ToString(CultureInfo.InvariantCulture);
}

public sealed record PrivateTargetBinding(string Query, uint ProcessId, IntPtr WindowHandle, DateTimeOffset ObservedAt);

/// <summary>
/// Resolves the optional private target to one live process/window. The Rust
/// facade still revalidates the target at capture time; this is an early UI
/// guard against stale, ambiguous, or invisible targets.
/// </summary>
public static class PrivateTargetResolver
{
    public static bool TryResolve(string query, out PrivateTargetBinding? binding, out string diagnostic)
    {
        binding = null;
        diagnostic = "";
        var normalized = query.Trim();
        if (normalized.Length is 0 or > 160 || normalized.Any(char.IsControl))
        {
            diagnostic = "Private app target is empty or contains unsupported characters.";
            return false;
        }

        var candidates = System.Diagnostics.Process.GetProcesses()
            .Where(process => Matches(process, normalized))
            .ToList();
        try
        {
            var live = candidates
                .Where(process => !process.HasExited && process.MainWindowHandle != IntPtr.Zero)
                .Select(process => new PrivateTargetBinding(normalized, (uint)process.Id, process.MainWindowHandle, DateTimeOffset.UtcNow))
                .ToList();
            if (live.Count == 0)
            {
                diagnostic = $"Private app target '{SecretRedactor.RedactTaskPreview(normalized)}' has no visible live window.";
                return false;
            }

            if (live.Count > 1)
            {
                diagnostic = "Private app target is ambiguous; close duplicate windows or use a more specific target.";
                return false;
            }

            binding = live[0];
            return true;
        }
        finally
        {
            foreach (var process in candidates)
            {
                process.Dispose();
            }
        }
    }

    private static bool Matches(System.Diagnostics.Process process, string query)
    {
        try
        {
            return process.ProcessName.Contains(query, StringComparison.OrdinalIgnoreCase)
                || process.MainWindowTitle.Contains(query, StringComparison.OrdinalIgnoreCase);
        }
        catch (System.ComponentModel.Win32Exception)
        {
            return false;
        }
        catch (InvalidOperationException)
        {
            return false;
        }
    }
}
