using System.Drawing;
using System.Runtime.Versioning;
using System.Windows;
using Forms = System.Windows.Forms;

namespace WinFall.WindowsShell;

[SupportedOSPlatform("windows")]
public partial class App : System.Windows.Application
{
    private Forms.NotifyIcon? _trayIcon;
    private MainWindow? _mainWindow;
    private Mutex? _instanceMutex;
    private bool _ownsInstanceMutex;
    private bool _exiting;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        _instanceMutex = new Mutex(true, @"Local\WinFall.WindowsShell", out _ownsInstanceMutex);
        if (!_ownsInstanceMutex)
        {
            Shutdown();
            return;
        }

        _mainWindow = new MainWindow(
            new FreefallProcessController(),
            new CliShellCommandProvider());

        _trayIcon = new Forms.NotifyIcon
        {
            Icon = SystemIcons.Application,
            Text = "WinFall",
            Visible = true,
            ContextMenuStrip = CreateTrayMenu()
        };
        _trayIcon.DoubleClick += (_, _) => ShowMainWindow();
        _mainWindow.Show();
    }

    private Forms.ContextMenuStrip CreateTrayMenu()
    {
        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Open WinFall", null, (_, _) => ShowMainWindow());
        var voice = new Forms.ToolStripMenuItem("Listen", null, async (_, _) =>
        {
            if (_mainWindow is not null) await _mainWindow.ToggleMicrophoneAsync();
        });
        var stop = new Forms.ToolStripMenuItem("Stop task", null, async (_, _) =>
        {
            if (_mainWindow is not null) await _mainWindow.StopFromTrayAsync();
        });
        var replies = new Forms.ToolStripMenuItem("Speak replies", null, (_, _) => _mainWindow?.ToggleSpokenReplies());
        var hush = new Forms.ToolStripMenuItem("Stop speaking", null, (_, _) => _mainWindow?.StopSpeaking());
        var clearAnnotations = new Forms.ToolStripMenuItem("Clear annotations", null, (_, _) => _mainWindow?.DismissAnnotations());
        menu.Items.AddRange([voice, stop, replies, hush, clearAnnotations]);
        menu.Opening += (_, _) =>
        {
            voice.Text = _mainWindow?.IsListening == true ? "Mute microphone" : "Listen";
            voice.Enabled = _mainWindow?.CanToggleMicrophone == true;
            stop.Enabled = _mainWindow?.CanStopTask == true;
            replies.Checked = _mainWindow?.SpeakRepliesEnabled == true;
        };
        menu.Items.Add(new Forms.ToolStripSeparator());
        menu.Items.Add("Exit", null, async (_, _) => await ExitAsync());
        return menu;
    }

    private void ShowMainWindow()
    {
        if (_mainWindow is null)
        {
            return;
        }

        if (!_mainWindow.IsVisible)
        {
            _mainWindow.Show();
        }

        if (_mainWindow.WindowState == WindowState.Minimized)
        {
            _mainWindow.WindowState = WindowState.Normal;
        }

        _mainWindow.Activate();
    }

    private async Task ExitAsync()
    {
        if (_exiting)
        {
            return;
        }
        _exiting = true;
        if (_mainWindow is not null)
        {
            await _mainWindow.StopForApplicationExitAsync();
            _mainWindow.AllowApplicationClose();
            _mainWindow.Close();
        }

        if (_trayIcon is not null)
        {
            _trayIcon.Visible = false;
            _trayIcon.Dispose();
            _trayIcon = null;
        }

        Shutdown();
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _trayIcon?.Dispose();
        if (_ownsInstanceMutex)
        {
            _instanceMutex?.ReleaseMutex();
        }
        _instanceMutex?.Dispose();
        base.OnExit(e);
    }
}
