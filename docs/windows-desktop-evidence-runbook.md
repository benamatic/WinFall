# WinFall Windows desktop evidence runbook

This runbook is the operator procedure for the real-desktop evidence still
open in `docs/windows-port-checklist.md`. Run it on the installed candidate
MSI from an interactive Windows desktop. A build, unit test, or static image
does not count as desktop evidence unless this run records the observed result
and saves the required artifacts.

The run is intentionally safe: use a disposable Windows account or VM, a
harmless test window, dummy values, and Dry-run mode. Keep Drive disabled. Do
not use real credentials, private documents, secure data, or a side-effecting
task. Do not edit code during the run.

## 1. Evidence contract

### 1.1 Folder and naming

Run these commands from the repository root. Replace `<version>` with the
installed MSI version. The commands create the only folder to attach as
desktop evidence.

```powershell
$stamp = Get-Date -Format 'yyyy-MM-dd-HHmmss'
$version = '<version>'
$evidence = Join-Path (Resolve-Path .) "artifacts\windows-acceptance\$stamp"
New-Item -ItemType Directory -Force `
  "$evidence\screenshots", "$evidence\logs", "$evidence\captures" | Out-Null
$os = Get-CimInstance Win32_OperatingSystem
$monitors = Get-CimInstance -Namespace root\wmi -ClassName WmiMonitorBasicDisplayParams |
  ForEach-Object { "MonitorInstance=$($_.InstanceName) WidthMm=$($_.MaxHorizontalImageSize) HeightMm=$($_.MaxVerticalImageSize)" }
@(
  "Run=$stamp"
  "Operator=$env:USERNAME"
  "WinFallVersion=$version"
  "WindowsCaption=$($os.Caption)"
  "WindowsBuild=$($os.BuildNumber)"
  "PowerShell=$($PSVersionTable.PSVersion)"
  "UserInteractive=$([Environment]::UserInteractive)"
  "MonitorInventory="
  $monitors
  "EvidenceFolder=$evidence"
) | Set-Content -Encoding utf8 "$evidence\index.txt"
Write-Host "Evidence folder: $evidence"
```

Use PNG for screenshots. Use UTF-8 text for notes and logs. Preserve the case
ID in every filename. Do not save raw frames, raw microphone audio, passwords,
API keys, authorization headers, or full private window contents. Crop only
unrelated personal information; never crop away the window title, state,
diagnostic, monitor arrangement, or control that proves the result.

For every case, append exactly one line to `index.txt`:

```text
CASE=<id> STATUS=PASS|FAIL|BLOCKED SCREENSHOT=<file-or-none> SUPPORT=<file-or-none> OBSERVATION=<short factual result>
```

Use `BLOCKED` only when the required fixture or hardware is genuinely
unavailable, and name the blocker. A screenshot of an expected state is not
proof of an event ordering, a privacy boundary, capture exclusion, or physical
input behavior; pair it with the required log or operator note.

### 1.2 Required run metadata

Before each case, record in its matching `.txt` note:

```text
Case=<id>
TimestampUtc=<ISO-8601>
WinFallVersion=<version>
WindowsBuild=<build>
ShellElevation=standard|administrator
TargetElevation=standard|administrator
ForegroundWindow=<redacted title and executable>
MonitorLayout=<primary/secondary arrangement>
Scale=<per-monitor scale or N/A>
```

Use redacted process IDs only if they are needed to distinguish instances.
The coordinator accepts the case only when the screenshot, support artifact,
and metadata agree on the same case and run.

## 2. Preflight and installed shell

1. Verify the installed artifact before launching it. Save the command output
   as `P0-msi-hash.txt`:

   ```powershell
   Get-FileHash .\clients\windows\packaging\out\Freefall-<version>-x64.msi -Algorithm SHA256 |
     Format-List | Out-File -Encoding utf8 "$evidence\logs\P0-msi-hash.txt"
   Get-Item 'C:\Program Files\Freefall\bin\WinFall.WindowsShell.exe' |
     Select-Object FullName,Length,LastWriteTime |
     Out-File -Encoding utf8 "$evidence\logs\P0-installed-shell.txt"
   ```

2. Start **Freefall Shell** from the installed Start Menu shortcut. Do not
   start a developer binary. Capture the Start Menu entry and shell popup as
   `T1-start-menu-tray.png`.

3. Open, close, and reopen the notification-area popup without exiting the
   tray process. The screenshot must show one tray icon, **Dry-run** selected,
   **Drive disabled**, and the available controls. Save the redacted process
   check as `T1-processes.txt`:

   ```powershell
   Get-Process WinFall.WindowsShell,freefall-windows -ErrorAction SilentlyContinue |
     Select-Object ProcessName,Id,MainWindowTitle,Path |
     Format-Table -AutoSize | Out-File -Encoding utf8 "$evidence\logs\T1-processes.txt"
   ```

   Acceptance: one shell instance and one tray icon; popup reopening does not
   create a second instance; Dry-run is the default; Drive is visibly
   unavailable and cannot be selected. Any duplicate or recovery anomaly is a
   `FAIL`, not a reason to restart and hide the result.

4. If the bundled brain is exercised, use only a harmless Dry-run task. Save
   `T3-connected-ready-result.png`, `T3-events.txt`, and
   `T4-failure-recovery.png`/`T4-events.txt` for a deliberate stop-and-retry
   case. Redact URLs, tokens, frame data, and private text.

   Acceptance: connection, ready, task, and terminal result appear in order;
   the harmless field/window remains unchanged; after a deliberate brain
   failure the popup gives an actionable recovery message, retry succeeds,
   and no stray brain process remains. These artifacts do not prove physical
   Esc behavior; that is the separate K2 case.

## 3. Privacy disclosure and consent ordering

Run this section before any capture-capable task and on a clean disposable
profile when possible. Local Ollama/ONNX providers may be disclosed as local;
any hosted provider must be named by its recipient. A Windows microphone
permission grant is not hosted-service consent.

### S2 — accepted disclosure

1. Start a new session and capture the pre-capture disclosure as
   `S2-privacy-required.png`. It must identify what may be captured or sent,
   each recipient/provider, the local-versus-hosted distinction, the selected
   target, and the accept/deny controls.
2. Accept the disclosure. Capture the accepted state as
   `S2-privacy-accepted.png`.
3. Save a redacted event log as `S2-privacy-accepted-events.txt` containing
   timestamps for `session.created`, `privacy.consent_required`, the user
   acceptance, and the first capture/transcription attempt.

   Acceptance: `privacy.consent_required` is visible/logged before the first
   frame or audio packet; the disclosed recipient set matches the configured
   providers; acceptance is recorded before capture begins; no undisclosed
   recipient appears in the UI or log. Missing ordering evidence is `BLOCKED`,
   not `PASS`.

### S3 — denied disclosure and recovery

1. Start a fresh session and save the disclosure as
   `S3-privacy-required.png`.
2. Select **Deny** or allow the disclosure to time out. Save the resulting
   state as `S3-privacy-denied.png` and the redacted event log as
   `S3-privacy-denied-events.txt`.
3. Search only redacted metadata/logs for evidence of media transmission and
   save the command and result as `S3-no-media-audit.txt`. Do not put the
   searched value or raw payload in the audit file.

   Acceptance: the run enters a denied/blocked state, no frame or audio is sent,
   the shell offers a safe recovery path, and retry requires a new explicit
   decision. Any media before denial or any claim of success after denial is a
   `FAIL` and leaves Drive disabled.

## 4. Application identity matrix

Use the shell's application picker/private-target path. Record the display
name, executable, redacted window identity, confidence, and AppUserModelID
where applicable in `A-fixtures.txt`. Never accept an arbitrary match and do
not expose document contents.

| Case | Fixture and exact artifacts | Acceptance criteria |
| --- | --- | --- |
| A1 | One Notepad, then two; `A1-notepad-ambiguity.png`, `A1-notepad-ambiguity.txt` | One live window resolves. Two indistinguishable live windows are rejected with an actionable ambiguity diagnostic. |
| A2 | Calculator; `A2-calculator-store-identity.png`, `A2-calculator-store-identity.txt` | Store identity/AppUserModelID is preserved; `ApplicationFrameHost.exe` is not presented as the app identity. |
| A3 | Chrome or Edge with two windows/profiles; `A3-browser-ambiguity.png`, `A3-browser-ambiguity.txt` | The selected window remains identifiable; ambiguous matches fail closed. |
| A4 | Electron fixture; `A4-electron-identity.png`, `A4-electron-identity.txt` | Product identity is used instead of a generic helper process; ambiguity is rejected. |
| A5 | Word and/or Excel; `A5-office-identity.png`, `A5-office-identity.txt` | Product and document-window identity are distinguishable; a title mismatch cannot select arbitrarily. |
| A6 | Additional Store app; `A6-store-identity.png`, `A6-store-identity.txt` | Store identity/AppUserModelID is preserved. If no safe fixture is installed, record `BLOCKED` and name it. |
| A7 | `cmd.exe`, PowerShell, Windows Terminal; `A7-console-targets.png`, `A7-console-targets.txt` | cmd and PowerShell resolve separately; Terminal is rejected or qualified when its tab cannot prove the target. |
| A8 | Stale/reused target; `A8-stale-target.png`, `A8-stale-target.txt` | A closed/reused process or window is revalidated and rejected, never captured or controlled. |

Acceptance for the matrix requires all available rows to be `PASS`, and every
row to have its screenshot plus matching identity/resolver note. An unavailable
optional fixture is `BLOCKED` with a named replacement requirement; it cannot
be silently omitted.

## 5. Multiple monitors and DPI

1. Open Windows **Settings > System > Display**. Save the arrangement and
   scale evidence as `D1-display-settings.png`; save monitor numbers,
   resolution, primary display, physical arrangement, and each scale as
   `D1-display-settings.txt`.
2. With two monitors, place the target and shell popup on each display in
   turn. Start the companion overlay over the harmless target and capture
   `D1-multi-monitor-primary.png` and `D1-multi-monitor-secondary.png`.
   Save the observed screen coordinates and target bounds as
   `D1-multi-monitor.txt`.
3. Move the target between displays and repeat selection, popup placement,
   overlay placement, and clear. Record any off-screen jump, wrong-display
   placement, clipping, coordinate drift, or stale annotation.
4. Repeat at 100%, 125%, and 150% when those scales are available. Capture
   `D2-dpi-100.png`, `D2-dpi-125.png`, and `D2-dpi-150.png`; use
   `D2-dpi-<scale>-BLOCKED.txt` for an unavailable scale. Save the exact
   per-monitor settings and observations in `D2-dpi.txt`.

Acceptance: popup, text, buttons, hit targets, target highlights/arrows, and
overlay geometry remain usable and aligned on every tested display/scale;
moving a target does not leave stale coordinates; no systematic offset,
clipping, focus theft, or off-screen placement occurs. A one-monitor setup
may pass DPI-only evidence but must mark multi-monitor cases `BLOCKED`.

## 6. Elevated windows and secure fields

### D3 — integrity boundary

1. Keep WinFall running as a standard user. Launch a harmless disposable
   target **as Administrator** and attempt discovery/observation only.
2. Capture the result as `D3-elevated-target.png`. Save
   `D3-elevated-target.txt` with shell/target elevation, the redacted
   diagnostic, and the recovery instruction. Do not include administrator
   names or unrelated windows.

Acceptance: the shell clearly states when the integrity boundary prevents
discovery, capture, or automation; it does not claim an action succeeded;
it offers a non-elevated/relaunch alternative; and it never silently
elevates the shell. If the elevated target is accessible, record why and
still confirm no unauthorized input was posted.

### D4 — secure field redaction

1. Focus a password field in a harmless disposable fixture and enter only a
   dummy value that is not used anywhere else. Do not save or submit it.
2. Capture the obscured field and safe omission/diagnostic as
   `D4-secure-field.png`. Save `D4-secure-field-audit.txt` containing the
   redacted search command, searched locations, and a `FOUND=0` result. Never
   put the dummy value in the audit file.

Acceptance: the secure value is not listed, captured, sent, rendered in the
popup, written to history/diagnostics, present in a command line, or present
in the evidence folder. Any occurrence is an immediate `FAIL`; delete no
audit material until the coordinator records the failure.

## 7. Overlay state, focus, and capture exclusion

1. Exercise each state and capture the state set as
   `D5-overlay-states.png`, or record a short screen capture as
   `D5-overlay-states.mp4`: `Idle`, `Listening`, `Thinking`, `Working`,
   `Paused`, `Error`, and `Done`.
2. With the overlay over a harmless target, click the underlying target,
   switch focus, move the overlay across displays/scales, and clear all
   annotations. Save the observations as `D5-overlay-interaction.txt`.
3. Use the supported target-capture path and save only redacted capture
   metadata or an approved image review as `D5-capture-exclusion.txt`. The
   review must state whether the overlay was absent from the captured target
   and whether the overlay was incorrectly treated as target content.

Acceptance: every state is distinguishable; the overlay is transparent and
click-through where specified; it never steals focus; target identity and
geometry do not change; clear removes every annotation; and the supported
capture proves the overlay is excluded. The overlay screenshot alone cannot
prove capture exclusion. Missing capture metadata is `BLOCKED`.

## 8. Safety and stop evidence related to the desktop run

These cases are supporting evidence for the real-device gate; they do not
replace physical consent/takeover testing.

- `S1-dry-run-no-input.png` + `S1-dry-run-no-input.txt`: show the harmless
  field/window before and after a Dry-run task, with a result proving no input
  or external side effect occurred.
- `K1-stop-button.png` + `K1-stop-button.txt`: show an active run, Stop, the
  released/stopped state, and no duplicate process.
- `K2-esc-twice.png` or `K2-esc-twice.mp4` + `K2-esc-twice.txt`: record the
  physical two-Esc sequence with timestamps/event log and held-input release.
  A static screenshot alone is insufficient.
- `K3-repeat-stop.png` + `K3-repeat-stop.txt`: repeat Stop after completion
  and after cleanup; prove no duplicate history, process, or held input.

Acceptance: Dry-run sends no input; Stop and physical Esc twice converge to
the same released state; repeated Stop is harmless; and the shell can relaunch
without a stray process. Drive remains disabled until the coordinator has
separate real-device evidence for consent, takeover, elevation, and Esc twice.

## 9. Finish and handoff

1. Append one `CASE=...` line to `index.txt` for every case attempted,
   including `BLOCKED` cases. Confirm every referenced file exists:

   ```powershell
   Get-ChildItem -Recurse "$evidence" | Select-Object FullName,Length |
     Out-File -Encoding utf8 "$evidence\logs\P1-evidence-inventory.txt"
   # Manually verify each SCREENSHOT= and SUPPORT= filename from index.txt.
   # Do not attach files outside the timestamped evidence folder.
   ```

2. Redact and inspect the evidence folder. Save the inspection result as
   `P1-redaction-review.txt`; it must state that no credential, password,
   authorization header, raw frame, raw audio, or private document remains.
3. Record the final result as `P2-summary.txt`, including the MSI hash, the
   count of `PASS`, `FAIL`, and `BLOCKED` cases, and the checklist IDs that
   the evidence supports.
4. Attach only the redacted timestamped folder and its `index.txt`.

The coordinator may check the corresponding checklist item only when all
required artifacts and acceptance criteria exist:

- `T1`–`T4` support the installed WPF shell, tray/popup, Start Menu, and
  brain-recovery evidence.
- `S2`–`S3` support disclosure ordering and privacy consent/denial evidence.
- `A1`–`A8` support the application-matrix item.
- `D1`–`D5` support multi-monitor/DPI, elevated-window, secure-field, and
  overlay-exclusion evidence.
- `S1` and `K1`–`K3` support dry-run and stop behavior. Physical takeover and
  real microphone acceptance remain separate gates.

Any `FAIL` or `BLOCKED` case leaves its checklist item open. Report the exact
case, artifact path, observed behavior, and retest requirement; never replace
missing real-desktop evidence with a deterministic test result or an
unattended screenshot.

