namespace WinFall.WindowsShell;

// UI-thread only. PCM is retained in memory for at most one utterance, and
// never taken by a different native client session.
internal sealed class PendingVoiceUtterance
{
    // 30 seconds of mono PCM16/24kHz, expressed as base64 plus frame rounding.
    internal const int MaxEncodedChars = 1_920_000;
    private readonly List<string> _chunks = [];
    private long _generation;
    private int _encodedChars;
    private bool _recording;
    private bool _complete;

    public bool HasPending => _recording || _complete;

    public bool TryBegin(long generation)
    {
        if (_recording || _complete) return false;
        _generation = generation;
        _recording = true;
        return true;
    }

    public bool Append(string pcm)
    {
        if (!_recording || pcm.Length > MaxEncodedChars - _encodedChars)
        {
            Clear();
            return false;
        }
        _chunks.Add(pcm);
        _encodedChars += pcm.Length;
        return true;
    }

    public void Complete()
    {
        if (!_recording) return;
        _recording = false;
        _complete = _chunks.Count != 0;
        if (!_complete) Clear();
    }

    public string[]? Take(long generation)
    {
        if (!_complete) return null;
        if (generation != _generation)
        {
            Clear();
            return null;
        }
        var result = _chunks.ToArray();
        Clear();
        return result;
    }

    public void CancelRecording()
    {
        if (_recording) Clear();
    }

    public void Clear()
    {
        _chunks.Clear();
        _encodedChars = 0;
        _recording = false;
        _complete = false;
    }
}
