using System.Net.Http;
using System.Text.Json;

namespace WinFall.WindowsShell;

public static class OllamaModelCatalog
{
    private static readonly HttpClient Client = new(new HttpClientHandler
    {
        UseProxy = false,
        AllowAutoRedirect = false
    }) { Timeout = TimeSpan.FromSeconds(5) };

    public static async Task<string[]> ListAsync()
    {
        var configured = Environment.GetEnvironmentVariable("FREEFALL_OLLAMA_BASE_URL")
            ?? Environment.GetEnvironmentVariable("FREEFALL_OLLAMA_BASE_URL", EnvironmentVariableTarget.User)
            ?? "http://127.0.0.1:11434/v1";
        if (!Uri.TryCreate(configured, UriKind.Absolute, out var baseUri)
            || !baseUri.IsLoopback || baseUri.Scheme is not ("http" or "https")
            || !string.IsNullOrEmpty(baseUri.UserInfo) || !string.IsNullOrEmpty(baseUri.Query)
            || !string.IsNullOrEmpty(baseUri.Fragment))
        {
            throw new InvalidOperationException("Ollama model discovery requires a local HTTP endpoint.");
        }

        var endpoint = new UriBuilder(baseUri) { Path = "/api/tags" }.Uri;
        using var response = await Client.GetAsync(endpoint);
        response.EnsureSuccessStatusCode();
        using var document = JsonDocument.Parse(await response.Content.ReadAsStreamAsync());
        if (!document.RootElement.TryGetProperty("models", out var models) || models.ValueKind != JsonValueKind.Array)
        {
            throw new JsonException("Ollama did not return a model list.");
        }

        return models.EnumerateArray()
            .Where(model => model.ValueKind == JsonValueKind.Object)
            .Select(model => model.TryGetProperty("name", out var name) && name.ValueKind == JsonValueKind.String
                ? name.GetString() : null)
            .Where(name => ShellSafetyBoundary.IsSafeSettingValue(name))
            .Select(name => name!)
            .Distinct(StringComparer.Ordinal)
            .OrderBy(name => name, StringComparer.OrdinalIgnoreCase)
            .ToArray();
    }
}
