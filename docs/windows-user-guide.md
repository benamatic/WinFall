# WinFall Windows user guide

This guide covers the installed 0.3.17 development release and current source. The shell uses a compact, resizable window and a persistent local client/brain session. Start with Dry-run and a harmless disposable test window.

## Start and configure WinFall

1. Install the Windows x64 MSI. The development installer is unsigned. Accept Windows Installer elevation only for an intended install or remove operation. WinFall itself runs as a normal user.
2. Open WinFall from Start or its tray icon. Use **Task** for requests, **Status** for connection and diagnostics, **Tasks** for task management, **History** for local task history, **Memory** for preferences, and **Settings** for the provider and microphone.
3. In Settings, choose the desired provider and model. The default ChatGPT subscription planner is GPT-6 Luna, using Low reasoning. Keep the default loopback brain endpoint unless you intend to connect to a different trusted brain. Model choice alone does not authorize sharing.
4. For an optional Ollama installation, start the local Ollama service. Choose **Ollama (local)** and select a discovered model from the dropdown. Refresh the model list after adding or removing models. Run a harmless Dry-run and check that the actual provider matches the selection. Model capability and reliability vary.
5. Enter a short harmless task. Review the disclosure and choose **I have read the disclosure and want to start this session**. Select **Run**. Start with Dry-run, then select the appropriate mode and scope for subsequent tasks.

## Modes and scope

| Mode | Use |
| --- | --- |
| Dry-run | Ask or plan with no mouse or keyboard input. |
| Guide | Ask for explanations or visual guidance and annotations. |
| Background | Interact with supported, eligible apps through native control paths. Supply a private app target for one app, or grant the separate screen-wide Background consent. |
| Drive (private app) | Permit pointer and keyboard interaction in one specified private app. Supply the app name and grant the separate private Drive consent. |
| Drive (entire desktop) | Permit global pointer and keyboard interaction across approved monitors in eligible apps. Grant the separate entire-desktop Drive consent. The private app field is hidden for this scope. |

Changing provider, model, mode or capture scope invalidates the relevant session consent. The native client checks target identity, frame currency, security boundaries and input safety. An inaccessible, elevated, stale or ambiguous target can cause an action or capture to be held. Entire desktop Drive is available in 0.3.17 with explicit consent. The recent physical two-monitor test stopped before input when the password scan exceeded its bounds. Full hardware acceptance remains open.

Current source supports exact private Background undo for verified text replacements and standard two-state Win32 auto-checkboxes acted on through accessibility. A request to undo can reverse up to eight consecutive verified changes to the same field or checkbox. Undo rechecks control and app identity and current state before restoring the previous state. An intervening state change, unrelated input, or Stop invalidates the relevant undo history. Checkbox restoration verifies the control state itself; it cannot establish reversal of additional app-specific side effects. Other controls may refuse undo.

## Voice, corrections and stop

WinFall uses the selected Windows microphone and local Parakeet speech recognition. With listening enabled, it can detect utterance onset, capture an approved context frame and display partial speech. An accepted request can start in the persistent session, and ongoing speech or explicit corrections can steer the active task. A bounded pending utterance can wait until the current action settles. Actual first effect and completion latency vary with the task and provider.

- Use **Mute** to stop local listening and **Listen** to enable it. Tray **Exit** closes the shell and listening process. The microphone can remain enabled while the window is hidden.
- Use **Speak replies with Windows system voice** to enable local spoken replies. Speech and microphone processing stay local with the default configuration. The ChatGPT planner receives approved screenshot and text context.
- Choose **Stop** to cancel current work. Repeat Stop if necessary. Drive also supports user input interruption and Esc twice. Physical multi-monitor takeover and Esc acceptance remain to be fully verified. Review terminal status and any capture holds.
- Configure the available global shortcuts in Settings. Current installed shortcuts provide open, microphone toggle and Stop. Current 0.3.18 source adds **Hold to talk** as an optional global shortcut action. Choose a chord, then **Hold to talk**. With listening enabled, hold the chord and release it to submit. Mute cancels listening. The default shortcut remains Open WinFall with always-on listening; hardware hold-to-talk acceptance remains pending.

## Action speed

In current 0.3.18 source, **Settings > Action speed** defaults to **Normal (up to 60/min)**. Choose **Fast (up to 120/min)** only when you explicitly want the increase. The selection is saved independently of the provider and model and takes effect after a new session disclosure and reconnect. These limits describe pacing for native actions. Task completion may be slower because the provider, capture and target app all contribute to latency. Stop and safety release remain immediate. Local screenshot observations do not represent model requests or native actions.
## Review and memory

**History > Review recorded activity** displays up to 256 recent events in observed order, with relative timing and phase labels for plans, acknowledgements, simulated dry-run commands, native operation readback, capture, voice, safety and task reports. Native readback verifies the operation at the time of the acknowledgement. Task completion reports and generic acknowledgements do not independently verify the current app state. Capture hold and recovery transitions are visible in Status and in the timeline, with repeated identical capture heartbeats excluded from the timeline. **Clear recorded activity** removes the session review. The existing redacted task history remains available separately. Activity review uses fixed summaries and retains no command arguments or raw screenshots.

Use **Memory** to enable or disable remembered recent tasks and standing preferences. Enter up to 600 characters of standing preferences and select **Save standing preferences**. Use **Clear remembered tasks** or **Clear all memory** when appropriate. Keep credentials out of tasks, preferences, history and settings fields.

## Troubleshooting

- If a session cannot connect, check the configured brain and the actual provider. Restart through the supported shell controls when the selected provider differs from the running brain.
- If a private target is missing or ambiguous, specify one eligible app and retry. If the app is elevated, stale or inaccessible, use an eligible normal-user target.
- If capture is held, wait for the status to recover or review the scope and stop. Secure/password fields and inaccessible regions are protected. A hold can result from a password scan that cannot finish safely in time.
- If voice input stops, check the selected microphone, local listening status and Windows microphone access. Mute and Listen can restart the listener. Missing selected devices should be reported instead of silently substituting another device.
- If task progress stalls, use Stop, check Status and start a new request in a harmless test target. The current provider can take several seconds to reply, especially on complex tasks.

## Acceptance evidence

Keep hardware and application acceptance separate from source tests. The checklist below remains an operator test inventory. Use only synthetic content and redacted evidence.
## Real-device screenshot checklist

Create one timestamped evidence folder, for example
`artifacts/windows-acceptance/<yyyy-mm-dd-HHmm>/screenshots/`. Use PNG files,
include the case ID in each filename, and record Windows build, WinFall
version, display scale, monitor layout, elevation state, and timestamp in a
separate index. Crop only to remove unrelated personal information; do not
crop away the state, title, or diagnostic that proves the result.

The following cases are still real-device evidence items. Check a box only
after the screenshot and the corresponding log or observation are saved.

- [ ] **T1-start-menu-tray.png** - Start the current WinFall Start menu shortcut;
  show the shell popup, one tray icon, Dry-run selected and both explicit Drive options present.
  Pair with a process listing showing one shell instance.
- [ ] **V1-continuous-voice.png** - Verify local Listening status remains
  stable for several minutes, speak a real sentence, and verify the transcript
  reaches the task box. Repeat with disclosure checked and unchecked. Verify
  Mute/Listen, hiding to the tray, and Exit cleanup.
- [ ] **T0-ollama-provider.png** - Verify the requested model and the actual
  Session provider match, complete a harmless typed Dry-run, then repeat with
  the stale brain recovery path and verify provider mismatch prevents capture.
- [ ] **T2-disclosure.png** and **T2-denial-recovery.png** - Show the
  capability/hosted-service disclosure before a capture-capable task, then
  show the denied/recoverable state. Pair with a redacted diagnostic proving
  no media was sent.
- [ ] **T3-connected-ready-result.png** - Show connection, a harmless
  Dry-run task, and the terminal result. Pair with timestamped shell/brain
  logs and a note that the field/window did not change.
- [ ] **T4-brain-failure-recovery.png** - Show the actionable brain failure
  diagnostic and the successful retry after restoring the brain. Pair with a
  process listing showing no stray brain process.
- [ ] **A1-notepad-ambiguity.png** - Show one Notepad resolution, then the
  explicit ambiguity rejection with two live Notepad windows. Include window
  titles and redacted pid/identity evidence.
- [ ] **A2-calculator-store-identity.png** - Show Calculator resolved by its
  Store identity/AppUserModelID, not `ApplicationFrameHost.exe`.
- [ ] **A3-browser-ambiguity.png** - Show Chrome or Edge with two windows or
  profiles and the selected-window identity; pair with ambiguity handling.
- [ ] **A4-electron-identity.png**, **A5-office-identity.png**, and
  **A6-store-identity.png** - Show the Electron, Office, and additional Store
  app identities with their selected window; do not expose document contents.
- [ ] **A7-console-targets.png** - Show separate `cmd.exe`, PowerShell, and
  Windows Terminal results, including a qualification or rejection when a
  Terminal tab cannot prove the target program.
- [ ] **A8-stale-target.png** - Show the candidate before closing/reopening
  it, then the stale/reused identity rejection. Pair with the revalidation
  diagnostic.
- [ ] **D1-multi-monitor.png** - Show the shell/overlay on the intended
  display with the Display Settings arrangement visible in a second evidence
  image. Repeat after moving the target window.
- [ ] **D2-dpi-100.png**, **D2-dpi-125.png**, **D2-dpi-150.png** - Show the
  popup, target geometry, and overlay at each available scale; record any
  per-monitor transition and confirm no clipping or systematic offset.
- [ ] **D3-elevated-target.png** - Show the elevated target diagnostic from a
  normal shell and the recoverable alternative-target instruction. Do not
  include administrator names or unrelated windows.
- [ ] **D4-secure-field.png** - Show a dummy password field with its contents
  obscured and the shell's safe omission/diagnostic. Pair with a redacted
  artifact search proving the dummy value is absent.
- [ ] **D5-overlay-states.png** - Capture the overlay state set or a short
  screen recording covering all seven states, click-through/focus behavior,
  and capture exclusion. Pair with capture metadata or a redacted image
  review; the overlay screenshot alone is insufficient.
- [ ] **S1-dry-run-no-input.png** - Show the unchanged harmless test field
  before/after a Dry-run task and the task result. Pair with input-monitoring
  evidence when available.
- [ ] **S2-privacy-accepted.png** and **S3-privacy-denied.png** - Show the
  recipient disclosure and the accepted/denied states separately. Pair with
  timestamps proving acceptance precedes capture and denial sends no media.
- [ ] **S4-safety-denied.png** - Show a safety confirmation and denial with
  no resulting action. Do not include the real target's sensitive contents.
- [ ] **K1-stop-button.png**, **K2-esc-twice.png**, and **K3-repeat-stop.png**
  - Show the run before Stop, the stopped/released state, and repeat-safe
  cleanup. For Esc, use a screen recording or timestamped notes plus event
  logs; a static screenshot cannot prove physical input convergence.
- [ ] **Q1-credential-redaction.png** and **Q2-secret-audit.png** - Show only
  the redacted provider setup and audit result. Never include the credential,
  its full fingerprint, or a command line containing it.

## Evidence handoff

For every checked screenshot, save the matching redacted log or operator note
with the same case ID. Record failures as failures, not as screenshots of an
expected state. The acceptance plan remains the source of truth for test
execution; this guide supplies the operator-facing capture instructions.




