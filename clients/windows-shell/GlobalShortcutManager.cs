using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Threading;
using Forms = System.Windows.Forms;

namespace WinFall.WindowsShell;

[SupportedOSPlatform("windows")]
public sealed class GlobalShortcutManager : IDisposable
{
    private const int WmHotKey = 0x0312;
    private const uint ModControl = 0x0002;
    private const uint ModAlt = 0x0001;
    private const uint ModShift = 0x0004;
    private const uint ModNoRepeat = 0x4000;
    private const int ShortcutId = 0x5746;
    public const string DefaultShortcut = "Ctrl+Alt+Space";
    public const string DisabledShortcut = "Disabled";
    public const string OpenAction = "Open WinFall";
    public const string VoiceAction = "Toggle microphone";
    public const string StopAction = "Stop task";
    public const string HoldAction = "Hold to talk";

    public static IReadOnlyList<string> Shortcuts { get; } =
        [DefaultShortcut, "Ctrl+Shift+Space", "Alt+Shift+Space", "Ctrl+Alt+F8", DisabledShortcut];
    public static IReadOnlyList<string> Actions { get; } = [OpenAction, VoiceAction, StopAction, HoldAction];
    public static string NormalizeShortcut(string? shortcut) =>
        shortcut is not null && Shortcuts.Contains(shortcut) ? shortcut : DefaultShortcut;
    public static string NormalizeAction(string? action) =>
        action is not null && Actions.Contains(action) ? action : OpenAction;

    private HwndSource? _source;
    private bool _registered;
    private bool _holdMode;
    private bool _holding;
    private readonly DispatcherTimer _releasePoll = new(DispatcherPriority.Input)
    {
        Interval = TimeSpan.FromMilliseconds(30)
    };

    public GlobalShortcutManager()
    {
        _releasePoll.Tick += (_, _) =>
        {
            if (_holding && !IsChordDown(Shortcut, KeyDown))
            {
                CancelHold();
                HoldReleased?.Invoke(this, EventArgs.Empty);
            }
        };
    }

    public bool IsHolding => _holding;
    public bool IsRegistered => _registered;
    public string Shortcut { get; private set; } = DefaultShortcut;

    public event EventHandler? Activated;
    public event EventHandler? HoldReleased;
    public event EventHandler? Registered;
    public event Action<object?, string>? RegistrationFailed;

    public void Attach(System.Windows.Window window)
    {
        window.SourceInitialized += (_, _) =>
        {
            _source = (HwndSource)PresentationSource.FromVisual(window)!;
            _source.AddHook(WndProc);
            Configure(Shortcut);
        };
    }

    public bool Configure(string? shortcut)
    {
        var choice = NormalizeShortcut(shortcut);
        if (_source is null)
        {
            Shortcut = choice;
            return true;
        }
        if (choice == Shortcut && _registered)
            return true;

        CancelHold();
        var previous = Shortcut;
        var wasRegistered = _registered;
        if (_registered) UnregisterHotKey(_source.Handle, ShortcutId);
        _registered = false;
        if (choice == DisabledShortcut || TryRegister(choice))
        {
            Shortcut = choice;
            _registered = choice != DisabledShortcut;
            Registered?.Invoke(this, EventArgs.Empty);
            return true;
        }

        // A conflicting new chord must not silently remove an existing one.
        if (wasRegistered) _registered = TryRegister(previous);
        RegistrationFailed?.Invoke(this, choice + " is already registered by another application or policy."
            + (_registered ? " The previous shortcut remains active." : ""));
        return false;
    }

    public void SetHoldMode(bool enabled)
    {
        if (_holdMode == enabled) return;
        CancelHold();
        _holdMode = enabled;
    }

    public void CancelHold()
    {
        _holding = false;
        _releasePoll.Stop();
    }

    private static (uint Modifiers, Forms.Keys Key) GetChord(string shortcut) =>
        shortcut switch
        {
            "Ctrl+Shift+Space" => (ModControl | ModShift, Forms.Keys.Space),
            "Alt+Shift+Space" => (ModAlt | ModShift, Forms.Keys.Space),
            "Ctrl+Alt+F8" => (ModControl | ModAlt, Forms.Keys.F8),
            _ => (ModControl | ModAlt, Forms.Keys.Space)
        };

    private bool TryRegister(string shortcut)
    {
        var (modifiers, key) = GetChord(shortcut);
        return _source is not null && RegisterHotKey(_source.Handle, ShortcutId, modifiers | ModNoRepeat, (uint)key);
    }

    internal static bool IsChordDown(string shortcut, Func<int, bool> keyDown)
    {
        if (shortcut == DisabledShortcut) return false;
        var (modifiers, key) = GetChord(shortcut);
        return keyDown((int)key)
            && ((modifiers & ModControl) == 0 || keyDown((int)Forms.Keys.ControlKey))
            && ((modifiers & ModAlt) == 0 || keyDown((int)Forms.Keys.Menu))
            && ((modifiers & ModShift) == 0 || keyDown((int)Forms.Keys.ShiftKey));
    }

    public void Dispose()
    {
        CancelHold();
        if (_registered && _source is not null)
        {
            UnregisterHotKey(_source.Handle, ShortcutId);
            _registered = false;
        }

        if (_source is not null)
        {
            _source.RemoveHook(WndProc);
            _source = null;
        }
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WmHotKey && wParam.ToInt32() == ShortcutId && _registered)
        {
            handled = true;
            if (_holdMode)
            {
                if (_holding || !IsChordDown(Shortcut, KeyDown)) return IntPtr.Zero;
                _holding = true;
                _releasePoll.Start();
            }
            Activated?.Invoke(this, EventArgs.Empty);
        }

        return IntPtr.Zero;
    }

    private static bool KeyDown(int virtualKey) => (GetAsyncKeyState(virtualKey) & 0x8000) != 0;

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int virtualKey);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterHotKey(IntPtr hWnd, int id, uint fsModifiers, uint vk);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterHotKey(IntPtr hWnd, int id);
}
