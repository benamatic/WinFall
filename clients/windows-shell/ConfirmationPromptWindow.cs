using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using Button = System.Windows.Controls.Button;
using Brushes = System.Windows.Media.Brushes;
using Color = System.Windows.Media.Color;

namespace WinFall.WindowsShell;

/// <summary>Capture-excluded confirmation pill. Showing it never activates the foreground.</summary>
public sealed class ConfirmationPromptWindow : Window
{
    private readonly string _id;
    private readonly DateTimeOffset _opened = DateTimeOffset.UtcNow;
    private readonly DateTimeOffset _expires;
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(100) };
    private readonly TextBlock _countdown = new();
    private readonly Button _approve = new() { Content = "Approve", Padding = new Thickness(12, 5, 12, 5) };
    private bool _answered;
    private bool _hardwareDown;

    public ConfirmationPromptWindow(string id, string summary, double seconds)
    {
        _id = id;
        _expires = _opened + TimeSpan.FromSeconds(Math.Clamp(seconds, 0.1, 10));
        WindowStyle = WindowStyle.None;
        ResizeMode = ResizeMode.NoResize;
        ShowInTaskbar = false;
        ShowActivated = false;
        Topmost = true;
        Width = 360;
        SizeToContent = SizeToContent.Height;
        Background = new SolidColorBrush(Color.FromRgb(23, 32, 45));
        Foreground = Brushes.White;
        var area = SystemParameters.WorkArea;
        Left = Math.Max(area.Left, area.Right - Width - 24);
        Top = Math.Max(area.Top, area.Bottom - 220);
        var panel = new StackPanel { Margin = new Thickness(16) };
        panel.Children.Add(new TextBlock { Text = "Waiting for your approval", FontWeight = FontWeights.SemiBold, FontSize = 16 });
        panel.Children.Add(new TextBlock { Text = summary, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 8, 0, 8) });
        panel.Children.Add(_countdown);
        var buttons = new StackPanel { Orientation = System.Windows.Controls.Orientation.Horizontal, Margin = new Thickness(0, 8, 0, 0) };
        var deny = new Button { Content = "Deny", Padding = new Thickness(12, 5, 12, 5), Margin = new Thickness(0, 0, 10, 0) };
        buttons.Children.Add(deny);
        buttons.Children.Add(_approve);
        panel.Children.Add(buttons);
        Content = panel;
        _approve.IsEnabled = false;
        deny.Click += (_, _) => Answer(false);
        _approve.PreviewMouseLeftButtonDown += (_, _) => _hardwareDown = HardwareMouse();
        _approve.PreviewMouseLeftButtonUp += (_, e) =>
        {
            if (_hardwareDown && HardwareMouse() && _approve.IsEnabled
                && DateTimeOffset.UtcNow < _expires)
                Answer(true);
            e.Handled = true;
            _hardwareDown = false;
        };
        _timer.Tick += (_, _) => UpdateCountdown();
        SourceInitialized += (_, _) => InitializeNoActivate();
        Loaded += (_, _) => { UpdateCountdown(); if (!_answered) _timer.Start(); };
        Closing += (_, _) =>
        {
            if (!_answered)
            {
                _answered = true;
                Answered?.Invoke(this, (_id, false));
            }
            _timer.Stop();
        };
    }

    public event EventHandler<(string Id, bool Approved)>? Answered;
    public string ConfirmationId => _id;

    public void Dismiss()
    {
        _answered = true;
        _timer.Stop();
        Close();
    }

    private void Answer(bool approved)
    {
        if (_answered) return;
        _answered = true;
        _timer.Stop();
        Answered?.Invoke(this, (_id, approved));
        Close();
    }

    private void UpdateCountdown()
    {
        var now = DateTimeOffset.UtcNow;
        if (now >= _expires)
        {
            Answer(false);
            return;
        }
        _approve.IsEnabled = now - _opened >= TimeSpan.FromMilliseconds(500);
        _countdown.Text = $"Automatically denied in {Math.Ceiling((_expires - now).TotalSeconds)}s.";
    }

    private void InitializeNoActivate()
    {
        if (PresentationSource.FromVisual(this) is not HwndSource source)
        {
            Dispatcher.BeginInvoke(() => Answer(false));
            return;
        }
        var style = GetWindowLongPtr(source.Handle, -20).ToInt64();
        _ = SetWindowLongPtr(source.Handle, -20, new IntPtr(style | 0x08000000 | 0x80));
        if ((GetWindowLongPtr(source.Handle, -20).ToInt64() & 0x08000000) == 0
            || !SetWindowDisplayAffinity(source.Handle, 0x11))
            Dispatcher.BeginInvoke(() => Answer(false));
    }

    private static bool HardwareMouse() =>
        GetCurrentInputMessageSource(out var source) && source.DeviceType == 2 && source.OriginId == 1;

    [StructLayout(LayoutKind.Sequential)]
    private struct InputMessageSource { public uint DeviceType; public uint OriginId; }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCurrentInputMessageSource(out InputMessageSource source);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")]
    private static extern IntPtr GetWindowLongPtr(IntPtr hwnd, int index);
    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")]
    private static extern IntPtr SetWindowLongPtr(IntPtr hwnd, int index, IntPtr value);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetWindowDisplayAffinity(IntPtr hwnd, uint affinity);
}
