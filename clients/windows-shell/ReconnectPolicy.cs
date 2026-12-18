namespace WinFall.WindowsShell;

/// <summary>The desktop companion's bounded reconnect schedule.</summary>
public static class ReconnectPolicy
{
    private static readonly double[] Delays = [0.5, 1, 2, 4, 8];
    public static int Tries => Delays.Length;
    public static TimeSpan? DelayBefore(int attempt) =>
        attempt >= 1 && attempt <= Delays.Length
            ? TimeSpan.FromSeconds(Delays[attempt - 1]) : null;
}
