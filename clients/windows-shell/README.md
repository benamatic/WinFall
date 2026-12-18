# WinFall Windows shell

This folder is the native WPF desktop shell for WinFall. WPF was chosen
because it is included in the .NET Windows Desktop runtime, supports a small
tray-first desktop UI without the Windows App SDK, and can be built with the
standalone .NET 8 SDK. The project does not require Visual Studio.

## Scope and boundary

The shell owns the tray icon, popup window, task and mode controls,
status/diagnostic display, and process lifetime. `IShellCommandProvider` is a
typed, fail-closed presentation boundary before the Rust client;
`CliShellCommandProvider` serializes the existing client contract:

```text
freefall-windows --brain URL --text TEXT --mode dry-run|background|guide
                 [--private APP] --seconds N --yes
```

The shell presents the capture/UI Automation/UAC/microphone and hosted-service
disclosures and requires an explicit acknowledgement before passing `--yes`;
Rust remains authoritative for client validation and safety behavior. The
`FreefallProcessController` only launches the bundled `freefall-windows.exe`,
streams stdout/stderr, attempts Esc twice for Stop-now, then waits/reaps it.

Place the bundled client beside the shell executable:

```text
WinFall.WindowsShell.exe
freefall-windows.exe
```

No secrets are stored in this project or its configuration.

The Run status tab includes privacy/disclosure text, recovery diagnostics,
brain recovery controls, live reconnect status, and overlay controls for Idle,
Listening, Thinking, Working, Paused, Error, and Done. The overlay renders
validated highlight/circle/arrow/label previews and can clear them. It is
click-through, non-activating, PerMonitorV2-aware, and excluded from Windows
capture where supported. History is bounded and redacted; settings persist
only a safe endpoint, provider, model, and duration. Private targets and
microphone selection remain session-only.

`ClickThroughOverlayWindow` is a transparent, non-activating, click-through
visual layer. The project opts into PerMonitorV2 DPI awareness through
`ApplicationHighDpiMode` and refreshes its virtual-screen bounds on DPI changes.
The layer never owns input focus or posts input.

## Build

Install the .NET 8 SDK and run from the repository root:

```powershell
dotnet build .\clients\windows-shell\WinFall.WindowsShell.csproj
```

To run the shell on Windows after building:

```powershell
& '.\clients\windows-shell\bin\Debug\net8.0-windows\WinFall.WindowsShell.exe'
```

The project targets `net8.0-windows`, enables `UseWPF` and
`UseWindowsForms` (for `NotifyIcon`), and uses `asInvoker` execution. A
published self-contained build can be added later as a packaging concern; it
is not required for this scaffold. The current build environment may need a
local `APPDATA`/NuGet config override if the user-level NuGet directory is
restricted; no external packages are required.

## Deliberate boundaries

- The optional private-app field is checked against exactly one live visible
  process/window before launch; the Rust client remains the final authority
  and must revalidate the target at capture time.
- The bundled `freefall-windows.exe` is not produced by this .NET project and
  must be supplied by the Windows client build/package.
- Live reconnect is a capture-free brain probe. The client protocol must
  advertise live capability before a real live session is enabled.
- Microphone enumeration is session-only and does not open or record from a
  device; local speech transcription remains a client capability.
- Structured Rust event transport remains a follow-up protocol integration;
  the current line parser is redacted and presentation-safe.

