using System.Diagnostics;
using System.IO;
using System.Net.Sockets;

namespace WinFall.WindowsShell;

public sealed record BrainProbeResult(bool Reachable, string Summary);

public sealed class BrainRecoveryService
{
    public async Task<BrainProbeResult> ProbeAsync(string endpoint, CancellationToken cancellationToken = default)
    {
        if (!ShellSafetyBoundary.TryValidateEndpoint(endpoint, out var validation))
        {
            return new(false, validation);
        }

        var uri = new Uri(endpoint.Trim(), UriKind.Absolute);
        var port = uri.IsDefaultPort ? (uri.Scheme.Equals("wss", StringComparison.OrdinalIgnoreCase) ? 443 : 80) : uri.Port;
        using var client = new TcpClient();
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeout.CancelAfter(TimeSpan.FromSeconds(3));
        try
        {
            await client.ConnectAsync(uri.Host, port, timeout.Token);
            return new(true, $"Brain endpoint is reachable at {uri.Scheme}://{uri.Host}:{port}.");
        }
        catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
        {
            return new(false, "Brain check timed out; start or restart the bundled brain, then retry.");
        }
        catch (Exception ex) when (ex is SocketException or IOException)
        {
            return new(false, $"Brain is not reachable ({ex.GetType().Name}); start or restart the bundled brain, then retry.");
        }
    }

    public bool TryStartBundledBrain(ShellSettings settings, out string diagnostic)
    {
        var candidates = new[]
        {
            Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "brain", "python", "python.exe")),
            Path.Combine(AppContext.BaseDirectory, "brain", "python", "python.exe")
        };
        var path = candidates.FirstOrDefault(File.Exists) ?? candidates[0];
        if (!File.Exists(path))
        {
            diagnostic = "Bundled brain was not found beside the shell executable.";
            return false;
        }

        var uri = new Uri(settings.BrainEndpoint.Trim(), UriKind.Absolute);
        if (!uri.IsLoopback || uri.Scheme != "ws")
        {
            diagnostic = "The bundled brain can only be started at a local ws:// endpoint.";
            return false;
        }

        var providerSpec = CliShellCommandProvider.SelectedProviderSpec(settings.Provider, settings.Model);
        if (!ShellSafetyBoundary.IsSafeSettingValue(providerSpec))
        {
            diagnostic = "Select Ollama or Use my ChatGPT plan, or configure a provider in FREEFALL_PROVIDER.";
            return false;
        }

        try
        {
            var startInfo = new ProcessStartInfo
            {
                FileName = path,
                UseShellExecute = false,
                CreateNoWindow = true,
                WorkingDirectory = AppContext.BaseDirectory
            };
            foreach (var argument in new[]
            {
                "-I", "-B", "-m", "freefall.cli", "serve",
                "--port", uri.Port.ToString(System.Globalization.CultureInfo.InvariantCulture),
                "--provider", providerSpec!, "--only-named-hosted"
            })
            {
                startInfo.ArgumentList.Add(argument);
            }
            if (providerSpec!.StartsWith("ollama:", StringComparison.OrdinalIgnoreCase)
                || providerSpec.StartsWith("chatgpt:", StringComparison.OrdinalIgnoreCase))
            {
                startInfo.ArgumentList.Add("--decider");
                startInfo.ArgumentList.Add("local");
                startInfo.ArgumentList.Add("--stt");
                startInfo.ArgumentList.Add("parakeet:v3");
                if (providerSpec.StartsWith("ollama:", StringComparison.OrdinalIgnoreCase))
                {
                    startInfo.Environment["OLLAMA_NO_CLOUD"] = "1";
                    startInfo.Environment["FREEFALL_REQUIRE_LOCAL_OLLAMA"] = "1";
                }
            }
            Process.Start(startInfo);
            diagnostic = $"Bundled brain start requested with {providerSpec}; use Check brain to confirm readiness.";
            return true;
        }
        catch (Exception ex) when (ex is InvalidOperationException or System.ComponentModel.Win32Exception)
        {
            diagnostic = $"Bundled brain could not be started ({ex.GetType().Name}); run it from the installed Freefall folder and retry.";
            return false;
        }
    }
}
