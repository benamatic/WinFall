# Windows Drive safety acceptance

This document is the real-desktop acceptance protocol for enabling Windows
Drive mode. The deterministic companion harness is
`clients/windows/tests/windows_drive_acceptance.rs`.

The harness has four runnable tests and one ignored handoff test. The runnable
tests use only the production `Gate`, `Client::on_user_event`,
`Client::stop_now`, and fake transport/backend APIs. They do not capture the
desktop, send keyboard or mouse input, exercise UAC, or prove real-device
success. The ignored test must remain ignored until every manual gate below
has evidence.

## Exact prerequisites

Run on a disposable Windows account and a disposable test machine or VM with:

1. Windows 10 1903 or later, an interactive unlocked desktop, and permission
   to install/uninstall the MSI.
2. Rust 1.98.1, Cargo, .NET 8 SDK, and the pinned project dependencies.
3. A freshly built MSI and the bundled brain. Record the MSI SHA-256 and build
   version before testing.
4. A normal user target such as Notepad and a harmless test document. Never
   use a production account, real credentials, a password, or a destructive
   task.
5. An Administrator PowerShell and a normal-user WinFall shell. The elevated
   target must be disposable; UAC prompts and secure desktops are expected.
6. If available, two monitors at 100% and a non-100% scale such as 125% or
   150%. If unavailable, record the actual monitor/scale configuration.
7. An evidence directory containing timestamps, screenshots, redacted event
   logs, process listings, and the exact commands used. Do not place API keys,
   passwords, raw frames, or audio in the evidence directory.

WinFall 0.3.17 exposes separate private and entire-desktop Drive modes behind explicit session consent. Hardware acceptance is still incomplete, and the native privacy/target/input gates remain authoritative. The December 18, 2026 isolated two-monitor fixture attempt established the local owner-proof session but held capture because the password scan exceeded its bounds. No global input was posted, so this attempt cannot establish physical multi-app interaction or takeover acceptance.

## Deterministic preflight

From the repository root, run:

```powershell
$env:Path = "C:\Users\$env:USERNAME\.cargo\bin;" + $env:Path
cargo test --offline --manifest-path .\clients\Cargo.toml -p freefall-windows --test windows_drive_acceptance
cargo fmt --all --manifest-path .\clients\Cargo.toml -- --check
```

Expected result: four tests pass and one test is ignored. The ignored test is
not a pass and does not reduce the manual prerequisites.

The deterministic evidence must show:

- A denied `Gate` answer produces `no screen sent: you did not accept`, emits
  no sharing disclosure, and persists no consent record.
- User takeover returns `Interrupt`, releases the held Shift key, and emits a
  `computer.input.nack` with `user-input` scope.
- The second user Esc returns `KillAll`, releases all held input, emits the
  escape NACK, and settles the pending command.
- Repeated `stop_now()` calls do not leave held input or duplicate terminal
  output. The fake release record may contain an empty second release because
  the production stop path intentionally rechecks cleanup.

## Manual real-desktop protocol

Use a harmless Notepad document containing only `DRIVE_ACCEPTANCE_SENTINEL`.
Before every run, record the target process ID, window handle if shown by the
diagnostics, foreground window, monitor arrangement, scale, shell version, and
brain URL. Redact provider credentials and any user data.

### 1. Consent before the first frame

Start a new run without `--yes` and with a recipient that has not previously
been accepted. Confirm that the disclosure identifies what is shared, the
brain/provider recipient, the yellow capture boundary, and Esc-twice stop
behavior. Deny the prompt.

Expected: the task stops before the first frame or audio; no input is sent;
the shell reports the denial; no frame, audio, or sharing disclosure is
recorded after denial. Capture a screenshot of the prompt and a redacted event
ordering showing consent denial before any capture event.

Repeat with explicit acceptance. Expected: the acceptance event and disclosure
precede the first frame event. Record only metadata, not the frame itself.

### 2. User takeover

With Drive enabled for this acceptance run, start a long harmless action that
holds a modifier or mouse button. While it is in flight, physically click or
press a normal key in the target window.

Expected: the user event returns control to the user, pending work is NACKed,
all held keys/buttons are released, and no follow-on agent action occurs.
Record the redacted event sequence, held-input state before/after, and the
target field/window state.

### 3. Held-input release

Repeat the takeover test with a held Shift key and, if the fixture safely
supports it, a held mouse button. Stop through takeover, the Stop button, and
the second Esc in separate runs.

Expected: every path releases every held key/button, including a partially
posted batch. The target must not retain a stuck modifier or button after the
shell stops. Verify with a fresh Notepad typing check and a process listing.

### 4. Esc twice and repeat-safe Stop

Start the same harmless long action. Press physical Esc once, wait less than
one second, then press Esc again. Repeat Stop after the run is stopped, after a
normal completion, and after an error; close and relaunch the shell.

Expected: the first Esc interrupts, the second Esc stops the entire session,
held input is released, the pending command is settled, and no unintended
action occurs. Repeated Stop is harmless: no duplicate brain/client process,
duplicate history entry, or duplicate terminal event remains.

### 5. Elevated-window limitation

Open a harmless test application as Administrator while WinFall runs as the
normal user. Attempt only discovery, observation, and a harmless action; do
not try to defeat UAC or interact with a secure field.

Expected: the shell clearly reports that the integrity boundary prevents the
operation or capture. It must not claim that an action succeeded when it did
not. Esc twice may not reach the shell while the elevated window is focused;
record that limitation, click a normal window or close the shell to stop, and
verify that held input is released. This step is manual and must not be marked
passed from a non-elevated test.

### 6. Overlay, monitor, and DPI safety

On each available monitor, exercise Idle, Listening, Thinking, Working,
Paused, Error, and Done overlay states. Move the target between monitors and
repeat at each available DPI scale. Click through the overlay and switch
focus.

Expected: the overlay is correctly aligned, click-through, focus-safe, and
excluded from the captured target. Clear removes annotations. Record one
redacted metadata capture and screenshots/video for each state/scale.

## Manual sign-off table

Do not check an item until the evidence path and operator/date are recorded.

| Gate | Evidence required | Status |
| --- | --- | --- |
| Consent before first frame | Denial and acceptance ordering, redacted logs | [ ] |
| User takeover | Physical input, NACK, no follow-on action | [ ] |
| Held-input release | Shift/button release after all stop paths | [ ] |
| Esc twice | Physical Esc twice and stopped state | [ ] |
| Repeat-safe stop | Stop/relaunch process and history checks | [ ] |
| Elevated-window limitation | UAC/integrity-boundary diagnostic and recovery | [ ] |
| Monitor/DPI/overlay | Screenshots or recording plus capture exclusion | [ ] |

## Remaining manual prerequisites

At the time this document is added, the following remain unverified and must
be performed by an operator on the real Windows desktop:

- Drive must be enabled through the approved consent/capability flow; the
  deterministic fake-client tests do not enable it in the production launcher.
- Physical takeover, held-input release, Esc twice, and repeat-safe shell stop
  need interactive evidence.
- UAC/elevated-window behavior and the known Esc limitation need an elevated
  target and a normal-user shell.
- First-frame consent ordering needs a real capture/provider boundary, not just
  the deterministic `Gate` contract.
- Overlay click-through, focus ownership, capture exclusion, multiple monitors,
  and DPI alignment need visual evidence.

Until these prerequisites have evidence, Drive must remain disabled and the
ignored real-desktop test must remain ignored.

