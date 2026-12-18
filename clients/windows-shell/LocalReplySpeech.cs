using System.Runtime.InteropServices;
using System.Windows.Threading;

namespace WinFall.WindowsShell;

/// <summary>Optional Windows SAPI speech. Uses the installed system voice.</summary>
public sealed class LocalReplySpeech : IDisposable
{
    private readonly DispatcherTimer _poll = new() { Interval = TimeSpan.FromMilliseconds(100) };
    private object? _voice;
    public bool IsSpeaking { get; private set; }
    public event EventHandler? Completed;

    public LocalReplySpeech() => _poll.Tick += (_, _) =>
    {
        try
        {
            if (((dynamic)_voice!).WaitUntilDone(0))
                Finish();
        }
        catch (COMException)
        {
            Finish();
        }
    };

    public void Speak(string text)
    {
        if (string.IsNullOrWhiteSpace(text)) return;
        Stop();
        _voice ??= Activator.CreateInstance(Type.GetTypeFromProgID("SAPI.SpVoice")
            ?? throw new InvalidOperationException("Windows system speech is unavailable."));
        if (_voice is null) throw new InvalidOperationException("Windows system speech is unavailable.");
        // Asynchronous speech, replace earlier queued speech, interpret text literally.
        ((dynamic)_voice).Speak(text, 1 | 2 | 16);
        IsSpeaking = true;
        _poll.Start();
    }

    public void Stop()
    {
        if (!IsSpeaking) return;
        try
        {
            ((dynamic)_voice!).Speak("", 1 | 2 | 16);
        }
        catch (COMException)
        {
        }
        finally
        {
            Finish();
        }
    }

    private void Finish()
    {
        _poll.Stop();
        IsSpeaking = false;
        Completed?.Invoke(this, EventArgs.Empty);
    }

    public void Dispose()
    {
        Stop();
        if (_voice is not null)
            Marshal.FinalReleaseComObject(_voice);
        _voice = null;
    }
}
