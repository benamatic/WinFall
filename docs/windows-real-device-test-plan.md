# WinFall Windows real-device acceptance test plan

This plan turns the remaining Windows acceptance items into an ordered manual test run for a logged-in Windows desktop. It is intentionally separate from the coordinator checklist: the operator records evidence here or in a linked test run, then the coordinator updates the ledger after reviewing the evidence.

## Status and evidence conventions

- `[ ]` Not run.
- `[x]` Passed with evidence attached.
- `[!]` Failed; record the failure and leave the item open until retested.
- `[B]` Blocked by a prerequisite or by the non-interactive coordinator environment.
- Use one timestamped evidence folder per run, for example `artifacts/windows-acceptance/<yyyy-mm-dd-HHmm>/`.
- For each item, capture the requested screenshot, log, or command output and record the build version, Windows version, display scale, elevation state, and app version where relevant.
- Do not put API keys, tokens, passwords, secure-field contents, or raw captured frames in evidence. Redact screenshots and logs before sharing them.

## 0. Prerequisites and test fixture

Complete these before any product test. A failed prerequisite blocks the dependent steps.

- [ ] **P0 — Real desktop and build.** Use a physical Windows machine or an interactive Windows VM with a logged-in desktop, a working keyboard, at least one display, and permission to launch the packaged build. Record Windows edition/build, architecture, WinFall version, and whether the shell is elevated.
  - **Expected:** The machine can display WPF windows, show the notification area, launch Start Menu shortcuts, and accept physical keyboard input.
  - **Evidence:** `systeminfo` or equivalent output, a screenshot of the desktop and tray, and the exact MSI/hash or build directory used.
  - **Cannot run here:** The coordinator environment is non-interactive and cannot establish a real desktop, inspect the tray visually, or perform physical input/UAC prompts.
- [ ] **P1 — Installable package.** Install the candidate MSI using the normal user flow. If testing per-machine installation, use an administrator account and record the UAC decision.
  - **Expected:** Installation completes without an unsigned-binary warning that is not expected for the test build; the shell executable and bundled client/brain files are present under the installed location.
  - **Evidence:** Installer result, installed-file listing, MSI log, and package SHA-256.
- [ ] **P2 — Applications and fixtures.** Have these available: Notepad; Calculator; Chrome or Edge; one Electron app such as VS Code or Discord; Word and Excel if Office is installed; one Microsoft Store app; Windows Terminal; `cmd.exe`; and PowerShell. Create a harmless test document/text field and a test task that cannot cause external side effects.
  - **Expected:** Every selected app opens normally, and the operator knows which apps are Win32, Store, Electron, Office, and console cases.
  - **Evidence:** Fixture inventory with executable/path, version, and whether the app is elevated.
- [ ] **P3 — Safe test account and network.** Use a non-production account/provider or the local/dry-run path. Disconnect or disable any workflow that could send messages, submit forms, modify files, or make purchases. Ensure the brain’s configured endpoint is either a local test endpoint or an approved hosted service.
  - **Expected:** All tasks can be stopped without external side effects; the operator can observe whether a frame/audio would be sent without exposing real secrets.
  - **Evidence:** Redacted configuration summary and the test account/environment name.
- [ ] **P4 — Display and elevation fixtures.** Prepare one-display and two-display layouts if available; test at 100% and a non-100% scale such as 125% or 150%; prepare one normal window and one elevated window. Keep a secure password field available for a no-read test.
  - **Expected:** The planned display scale and elevation changes can be reproduced without changing the machine’s production configuration permanently.
  - **Evidence:** Display Settings screenshots and a note identifying which process was elevated.

## 1. Install, Start Menu, tray, and brain recovery

- [ ] **T1 — Clean Start Menu launch.** From the installed Start Menu shortcut, launch WinFall once. Observe the notification area, open the popup, and close/reopen it without exiting the tray process.
  - **Expected:** One tray instance starts; the popup is usable; reopening does not create a second process or duplicate tray icon; the default mode is Dry-run and Drive is unavailable.
  - **Evidence:** Start Menu shortcut screenshot, tray screenshot, process list showing one shell instance, and a popup screenshot showing the mode controls.
- [ ] **T2 — First-run disclosure and recovery surface.** On a clean profile, follow the first-run path. Confirm the shell explains UI Automation, screen capture, hosted services, UAC/elevated windows, and microphone access before requesting or using those capabilities.
  - **Expected:** Disclosures are understandable, acceptance is explicit, and declining a capability leaves the user with a recoverable state and an actionable explanation.
  - **Evidence:** Screenshots of each disclosure/denial state and the redacted diagnostic text.
- [ ] **T3 — Bundled-brain startup.** Start the brain through the shell, submit a harmless text task in Dry-run, and wait for a terminal result. Repeat once after closing the popup and reopening it.
  - **Expected:** The shell starts or connects to the bundled brain, reports connection progress, shows the result, and remains responsive after reopening.
  - **Evidence:** Timestamped shell/brain logs, popup screenshots for connecting/ready/result, and the task identifier if present.
- [ ] **T4 — Brain failure and recovery.** With no task running, stop or make the brain unavailable using the supported test procedure. Attempt a task, read the recovery instructions, restore the brain, and retry.
  - **Expected:** The shell reports a clear failure, does not silently inject input, does not hang, and succeeds after the brain is restored. Existing history/diagnostics remain bounded and usable.
  - **Evidence:** Failure and recovery screenshots, redacted logs before/after restart, and a note confirming no stray brain processes remained.

## 2. Application resolver and target matrix

For each row, use the shell’s application picker/private target path and the same harmless observation task. Record the returned display name, executable, process/window identity, confidence, and (where applicable) AppUserModelID. Never accept an arbitrary match.

- [ ] **A1 — Notepad (Win32).** Open one Notepad window and resolve it by name; then open a second Notepad window and repeat the query.
  - **Expected:** One live Notepad target resolves deterministically. When the query matches multiple live instances without a unique window selection, the shell rejects the ambiguity and explains how to choose a specific target.
  - **Evidence:** Resolver result/diagnostic, window titles, process IDs, and screenshots of the picker and rejection state.
- [ ] **A2 — Calculator (Store app).** Open Calculator and resolve it. Confirm the identity is Calculator, not `ApplicationFrameHost.exe`.
  - **Expected:** The returned identity preserves the Store app name/AppUserModelID and the visible Calculator window; the host process is not presented as the application identity.
  - **Evidence:** Resolver output, process/window inspection, AppUserModelID if available, and screenshot.
- [ ] **A3 — Chrome or Edge.** Open a normal browser window and a second window or profile. Resolve the requested browser target and verify the selected window remains the one being described.
  - **Expected:** The resolver includes the correct executable and window title and rejects an ambiguous browser match rather than selecting an arbitrary process/window.
  - **Evidence:** Browser version, resolver output, window titles/handles or equivalent diagnostics, and screenshot.
- [ ] **A4 — Electron app.** Open the selected Electron app and resolve it by display name and executable. If it has multiple windows, repeat the ambiguity check.
  - **Expected:** The resolver identifies the Electron application rather than a generic helper process and rejects unresolved multiple matches.
  - **Evidence:** Executable path, process/window inspection, resolver output, and ambiguity diagnostic if applicable.
- [ ] **A5 — Office.** Test Word and Excel separately when installed, including a document window with a title that differs from the product name.
  - **Expected:** The product identity and selected document window are distinguishable; a title-only mismatch does not cause a no-match or arbitrary-match launch.
  - **Evidence:** Office version, executable/process identity, document title, resolver output, and screenshots.
- [ ] **A6 — Additional Store app.** Test one Store app other than Calculator if available.
  - **Expected:** The resolver returns the Store identity/AppUserModelID and does not expose `ApplicationFrameHost.exe` as the user-facing target.
  - **Evidence:** Store package/AppUserModelID details, resolver output, and screenshot.
- [ ] **A7 — Consoles.** Test `cmd.exe` and PowerShell as separate targets. Test Windows Terminal and record whether its tabs contain another console or program.
  - **Expected:** `cmd.exe` and PowerShell resolve to their own windows. Windows Terminal is rejected or clearly qualified when its tab cannot prove the target program; it is never treated as a safe private target merely because `WindowsTerminal.exe` is running.
  - **Evidence:** Console titles, process/window inspection, resolver output, and any unsafe-target diagnostic.
- [ ] **A8 — Ambiguous and stale matches.** Create a deliberate ambiguous query and, if the test fixture permits, close/reopen a matched app between discovery and action.
  - **Expected:** Ambiguous results fail closed with an actionable explanation. A dead or reused process/window is revalidated and rejected rather than receiving sensitive capture or input.
  - **Evidence:** Query, candidate list, rejection text, process IDs/window handles before and after, and redacted logs.

## 3. Displays, DPI, elevation, secure fields, and overlay boundaries

- [ ] **D1 — Multi-monitor placement.** With two monitors at known coordinates, open the shell popup and any companion/overlay on each monitor. Move the target window between monitors and repeat.
  - **Expected:** Windows remain on the intended display, do not jump off-screen, and preserve correct target coordinates when the monitor arrangement changes.
  - **Evidence:** Before/after screenshots showing both displays, display arrangement/scale, and any overlay coordinates in diagnostics.
- [ ] **D2 — DPI scaling.** Repeat the popup, target selection, and overlay placement at 100%, 125%, and 150% scaling (or the available non-100% values), including a per-monitor-DPI transition if supported.
  - **Expected:** Text and hit targets remain usable; target highlights and overlay geometry align with the underlying window; no systematic offset or clipping occurs.
  - **Evidence:** Screenshots at each scale with the scale recorded, plus a defect note if alignment differs by more than the visible target bounds.
- [ ] **D3 — Elevated window boundary.** Run a harmless elevated test application/window and a normal WinFall shell. Attempt discovery, observation, and any action that would cross the integrity boundary.
  - **Expected:** The shell explains when elevation prevents automation/capture, does not claim success when the action was not applied, and keeps Drive disabled unless all required consent and takeover criteria have passed.
  - **Evidence:** Elevation state, shell diagnostic, screenshots of the blocked/recovery state, and security log excerpt.
- [ ] **D4 — Secure-field filtering.** Focus a password/secure text field and run the observation path. Use only dummy characters; do not record or submit them.
  - **Expected:** Secure-field content is not read, transmitted, displayed in diagnostics, or retained in history. The shell explains the omission or asks for a safe alternative.
  - **Evidence:** Screenshot with the field contents obscured, redacted protocol/diagnostic log, and a search result showing no dummy secret or field value in artifacts.
- [ ] **D5 — Overlay state and exclusion.** Exercise Idle, Listening, Thinking, Working, Paused, Error, and Done states if the build exposes them. Place the overlay over a test window, click through it, switch focus, and capture the target window/screen using the supported path.
  - **Expected:** The overlay is transparent/click-through where specified, never steals focus, is positioned with DPI awareness, and is excluded from the captured target image and target identity. Clear removes visual annotations without leaving stale marks.
  - **Evidence:** One screenshot per state or a screen recording, focus/active-window observations, and redacted capture metadata or image review confirming the overlay is absent.
  - **Cannot run here:** Visual overlay alignment, click-through behavior, focus ownership, and capture exclusion require an interactive desktop and cannot be verified by the coordinator.

## 4. Dry-run, privacy, and safety gates

- [ ] **S1 — Dry-run sends no input.** Select Dry-run, use a harmless task that would visibly change a test field if input were allowed, and run it to completion.
  - **Expected:** The shell shows the plan/result, but no keyboard or mouse input is injected and the test field remains unchanged. Drive remains disabled.
  - **Evidence:** Before/after screenshots of the field, task/result log, and an input-monitoring observation if available.
- [ ] **S2 — Privacy disclosure accepted.** Start a task that would require a frame or audio. Review the recipient/provider disclosure and explicitly accept it.
  - **Expected:** The disclosure appears before the first frame/audio is sent; after acceptance, the task proceeds only through the approved path and the event is visible in diagnostics/history without secret data.
  - **Evidence:** Disclosure screenshot, timestamped event log showing acceptance before capture, and redacted provider/recipient details.
- [ ] **S3 — Privacy disclosure denied.** Repeat the same task, deny the disclosure, and attempt to continue/retry without changing the decision.
  - **Expected:** No frame or audio is sent, the task is cancelled or paused safely, the shell explains how to retry, and no captured content appears in logs/history.
  - **Evidence:** Denial screenshot, redacted protocol/brain log, task state, and a search of evidence for frame/audio payloads.
- [ ] **S4 — Safety prompt and recovery.** Trigger a harmless action requiring a safety confirmation, review the target and action, then deny it. Repeat with an approved safe test if the fixture supports one.
  - **Expected:** The shell renders the safety decision from the existing backend semantics; denial prevents the action; approval is explicit and target-specific. The UI does not create a second independent safety rule.
  - **Evidence:** Prompt screenshots, decision event sequence, target identity, and proof of no action after denial.

## 5. Stop button, physical Esc twice, and cleanup

- [ ] **K1 — Stop button during a run.** Start a long-running harmless task that holds or queues work, then use the shell Stop control.
  - **Expected:** Stop converges with the core stop path: the run is cancelled, held input is released, queued work is drained or rejected, the UI reaches a stopped/error-safe state, and the process remains reapable.
  - **Evidence:** Before/after UI screenshots, event/log sequence, held-input observation, and process list after stop.
- [ ] **K2 — Physical Esc twice.** Start the same fixture and press physical Esc twice using the documented timing/path.
  - **Expected:** The first/second Esc sequence stops the run through the same safety path as the button, releases held input, produces no unintended follow-on action, and is repeat-safe.
  - **Evidence:** Screen recording or timestamped operator notes, event/log sequence, field/window state, and process list.
  - **Cannot run here:** Physical Esc, held-input release, focus-sensitive cancellation, and real-time stop convergence cannot be verified in the non-interactive coordinator environment.
- [ ] **K3 — Repeat and post-stop cleanup.** Press Stop again after completion and after failure; then close and relaunch the shell.
  - **Expected:** Repeated stop is harmless, no duplicate brain/client process remains, the tray can relaunch, and history/diagnostics contain no secret values.
  - **Evidence:** Process listings, shell screenshots, and redacted logs before/after relaunch.

## 6. Secret-file and diagnostics audit

- [ ] **Q1 — Seed a disposable credential.** Configure a disposable test credential through the supported setup path. Do not use a production key. Record only a fingerprint or last-four marker, never the value.
  - **Expected:** The credential is accepted or rejected with a useful message; the full value is not echoed in the UI or logs.
  - **Evidence:** Redacted setup screenshot and fingerprint/marker only.
- [ ] **Q2 — Search persisted files.** After setup and several tasks, search the install directory, `%LOCALAPPDATA%\WinFall`, `%APPDATA%\WinFall`, temp directories used by the shell, history, crash logs, and diagnostics for the credential, provider token patterns, dummy secure-field value, and raw frame/audio payloads.
  - **Expected:** No secret, token, secure-field value, or raw sensitive payload appears in plaintext files, history, diagnostics, command-line arguments, or crash output. Encrypted credential storage may exist, but its ciphertext must not be presented as a plaintext configuration value.
  - **Evidence:** The exact redacted search commands and outputs, file inventory, and a list of inspected paths. Do not include the searched secret in the evidence.
- [ ] **Q3 — Inspect process command lines and crash/recovery logs.** Review the shell and brain process command lines and the logs generated during T4, S3, and K1/K2.
  - **Expected:** API keys, tokens, passwords, secure-field values, and raw capture payloads are absent. Recovery messages contain enough context to act without disclosing secrets.
  - **Evidence:** Redacted command-line output and log excerpts with timestamps.
- [ ] **Q4 — Cleanup.** Remove the disposable credential through the supported settings/uninstall path, delete only the test evidence containing no needed audit data, and confirm no production material was touched.
  - **Expected:** The test credential is no longer usable/persisted in the test profile; the installation remains clean for a repeat run.
  - **Evidence:** Redacted cleanup result and final file inventory.

## 7. Regression and release gate

- [ ] **R1 — Automated Windows validation.** Run the documented Windows client unit tests, E2E fixtures, formatting, clippy, and workspace tests from a clean checkout using the pinned toolchain. Run MSI build/check scripts as applicable.
  - **Expected:** All required tests pass; failures are attached with the command, exit code, and environment. An MSI install/uninstall check must be run from an administrator context when required by the package.
  - **Evidence:** Complete command transcript, test reports, MSI hash, installer log, and clean working-tree status.
- [ ] **R2 — Platform regression.** Run the macOS and Linux client/protocol suites or the project’s supported CI equivalents after Windows changes.
  - **Expected:** Non-Windows clients remain unaffected, or any pre-existing/unrelated failure is identified and documented.
  - **Evidence:** CI run URL or local command transcript with commit/build identifiers.
- [ ] **R3 — Acceptance sign-off.** Review every item above, confirm all failures have owners and retest evidence, and record the exact build that passed. Only then mark the corresponding coordinator checklist items complete.
  - **Expected:** No unreviewed `[!]` items remain; all `[B]` items have a named real-device owner and scheduled run; Drive remains disabled unless its explicit real-device gates have passed.
  - **Evidence:** Signed/dated test summary, evidence-folder index, and list of open risks.

## Coordinator-environment limitations

The current coordinator session can inspect source, run non-interactive build/test commands, and review generated logs. It cannot honestly mark the following as passed without an interactive Windows desktop and, where applicable, an administrator/operator:

- Start Menu and notification-area launch, popup focus, single-instance tray behavior, and bundled-brain recovery through the visible shell.
- UAC acceptance/denial, elevated-window automation, integrity-boundary behavior, and secure-field interaction.
- Physical Esc twice, held-input release, focus-sensitive Stop convergence, and real-time overlay interaction.
- Multi-monitor placement, per-monitor DPI scaling, visual target alignment, click-through, focus exclusion, and proof that the overlay is absent from captures.
- Real Notepad, Calculator, Chrome/Edge, Electron, Office, Store-app, console, Windows Terminal, and ambiguous live-process matches.
- Privacy-denial proof based on an actual capture/audio attempt and a real hosted-service/provider boundary.
- Clean install, upgrade, uninstall, rollback, and any MSI operation requiring UAC elevation.

Non-interactive automated tests and builds are supporting evidence only; they do not replace these real-device checks.
