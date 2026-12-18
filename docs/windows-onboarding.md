# Windows onboarding and privacy UX

Historical specification for the initial WPF onboarding work. For current behavior and the explicit Drive options introduced in 0.3.17, see [the Windows user guide](windows-user-guide.md). This document defines
the first-run and recovery experience; it does not create a second protocol,
safety gate, consent store, or secret manager. The Windows shell presents
decisions made by the existing facade, core, and v1 brain protocol.

## Product invariants

- The first usable session is a text-only `dry-run`, selected by default.
- `drive` is disabled, not sent, and not implied by any other mode. The UI
  explains that desktop consent, takeover/elevated-window behavior, Esc-twice
  handling, and real-device validation are still pending. The client-side
  refusal remains authoritative.
- No screen frame, UI Automation tree, microphone audio, or hosted request is
  sent before the relevant disclosure and consent gate succeeds.
- The brain/core disclosure names recipients using the existing
  `disclosure::recipients`, `disclosure::brain_recipient`, and
  `disclosure::line` logic. The shell does not infer recipients from provider
  settings or duplicate the disclosure decision.
- The core owns command safety (`allow`, `confirm`, `block`), target binding,
  secure-field exclusion, stale-target checks, input release, and stop-now.
  WPF may render a decision and collect an answer, but cannot authorize or
  execute a command itself.
- Secrets are entered into a protected control, passed only to the existing
  provider/configuration mechanism, and never placed in logs, diagnostics,
  URLs, WPF navigation state, crash reports, or this UI specification.
- A hosted-service disclosure is shown before the first frame or audio for a
  session, even if the provider was configured earlier. A local-only model is
  disclosed as local/no hosted recipient, not silently treated as remote.

## State machine

```text
Welcome
  -> Model and provider -> Credential validation -> Windows permissions
  -> Hosted-service disclosure -> Demo dry-run -> Ready

Any step -> Diagnostics -> Recovery -> the failed step or Ready
Ready -> Settings / Diagnostics / New session
Running -> Stop now -> Ready
Any active run -> privacy denial or capture failure -> stopped, no media sent
```

Back navigation never reuses a stale session or consent result after the
capture scope, provider recipients, model, or mode changes. Starting a new
session recreates the session with one fixed mode; Phase 0 has no
`session.mode.set`.

## First-run screens

### 1. Welcome and safety baseline

Purpose: establish the safe default before configuration.

Content:

- Explain that WinFall can observe a selected screen/window and ask the brain
  for plans; it can begin in a mode that never posts input.
- Show `Dry run` as selected and explain â€œplans are reported; clicks, keys,
  and text are not injected.â€
- Show `Guide` as available and explain that it can point/explain but never
  acts.
- Show `Background` as unavailable until an unambiguous application is chosen.
- Show `Drive` disabled with the stable pending-validation explanation.
- Explain Stop now and the physical Esc-twice path, including that held input
  is released by the core.

Required shell behavior: no brain or session is started just by viewing this
screen. The primary action advances to model/provider setup.

Mapped concepts: `ShellMode`, `ClientConfig.mode`, `safety::check_mode`,
`session.stop_now`, `Client::stop_now`, `computer.input.nack`.

### 2. Model and provider setup

Purpose: choose the planner/model and optional decider and speech-to-text
configuration without exposing credentials.

Content:

- Offer the bundled Demo/local model first. Label it as the recommended
  no-key, no-hosted-service path when that is what the configured provider
  actually guarantees.
- Permit provider/model selection through the existing configuration layer.
- Describe planner, safety decider, and speech-to-text separately; do not
  claim that a local planner makes a hosted decider or STT local.
- Microphone use is opt-in and off for the text-only demo.
- Show a non-secret summary of the selected provider roles; do not show API
  keys, owner tokens, authorization headers, or raw credential/config files.

Required shell commands/events: configuration action (implementation-specific
shell command), `brain.start`, `brain.state`, and `brain.diagnostic`. The
facade must be able to report the configured roles that later appear in
`session.created`; it must not invent them in WPF.

Mapped concepts: `brain::ensure`, `brain.start`, `brain.state`,
`brain.diagnostic`, `SessionCreated.provider`, `.decider`, `.stt`, and
`.voice_local`.

Acceptance: Continue is disabled until configuration is syntactically valid.
The Demo path can continue without a credential. Changing provider/model
invalidates prior hosted-service consent and requires a new disclosure.

### 3. Credential validation

Purpose: test the selected provider before onboarding commits to a session.

Content:

- Provide a `Validate` action and show progress, success, or an actionable
  provider error.
- Explain that validation may contact the selected provider and may transmit
  the minimum provider-defined test payload; the UI must state the actual
  behavior of the existing configuration/doctor path.
- Redact all credential material in success, failure, telemetry, and copyable
  diagnostics. Show provider name and safe error code/message only.
- Do not make a successful credential check a privacy consent for future
  frames/audio.

Required shell commands/events: a typed configuration-validation command is
needed; it must return `brain.diagnostic`-compatible safe diagnostics. Do not
reuse `task.submit_text` for validation. `brain.state` reports availability;
`session.created` is not emitted until a session exists.

Mapped concepts: existing provider/brain startup diagnostics, owner-token
privacy, and the separation between provider validation and
`privacy.consent_required`.

Recovery: keep the credential editor available, offer Demo/local mode, and
provide a diagnostics action. Never retry indefinitely or print the secret.

### 4. Windows capability explanations and permissions

Purpose: explain OS capabilities before the shell requests or depends on
them. Each capability has its own status and recovery path.

#### UI Automation

Explain that UI Automation may read control roles, labels, bounds, enabled
state, and permitted values from the selected target to support a private,
target-bound session. Password fields and descendants are excluded; values
are never displayed or sent as secure content. Background mode requires an
unambiguous target and revalidates pid/start time/window ownership.

Request/check the Windows accessibility permission only when the chosen flow
needs it. If unavailable, allow a dry-run screen-only path where supported,
but do not silently downgrade Background or claim that UI Automation is
available.

Needed shell status/event: `windows.capability.uia` (new derived event) with
`available`, `required`, and a safe diagnostic. The command needed is a
capability check/open-settings action, not a safety decision.

Mapped concepts: `applications.enumerate`, `TargetBinding`, `CaptureScope::Private`,
`win::enumerate_applications`, `uia`, `FrameGuard`, and secure-field rules.

#### Screen capture

Explain the difference between full-screen capture and private application
capture. Full-screen dry-run still requires disclosure; private capture is
bound to one process identity and fails closed if the identity changes.

Request/check Windows screen-capture permission as required by the selected
capture backend. No preview frame is shown before the hosted-service
disclosure and `privacy.respond(accepted: true)`.

Needed shell status/event: `windows.capability.capture` (new derived event),
plus `privacy.capture_blocked` for a failed guard or stale target.

Mapped concepts: `CaptureScope::FullScreen`, `CaptureScope::Private`,
`privacy::plan_capture`, `FrameGuard`, `privacy.consent_required`,
`privacy.accepted`, and `privacy.denied`.

#### UAC and elevated windows

Explain that Windows may prevent interaction with an elevated window from a
non-elevated client. The shell must not promise that elevation enables safe
Drive mode. For Background/Guide, report an elevated or inaccessible target
as a recoverable diagnostic and suggest selecting a non-elevated target or
running the approved client configuration according to deployment policy.

Needed shell status/event: `windows.capability.uac` (new derived event) and
safe diagnostic codes such as `elevated_target_unavailable`.

Mapped concepts: target revalidation, `background_focus`, `off_target_window`,
`element_disabled`, and the disabled Drive contract.

#### Microphone

Explain that enabling voice can capture microphone audio and that audio may
be sent to the STT recipient named by `session.created`, unless
`voice_local == Some(true)` and the disclosure says it is local. The demo is
text-only and microphone-off.

Request/check microphone permission only after the user opts into voice.
Needed shell status/event: `windows.capability.microphone` (new derived
event), and a typed `voice.enable`/`voice.disable` command that ultimately
maps to the existing audio input lifecycle. A permission grant is not consent
to send audio to a hosted STT service.

Mapped concepts: `input.audio.*`, `SessionCreated.stt`, `.voice_local`,
`disclosure::recipients`, and the same privacy gate used for audio.

### 5. Hosted-service disclosure before first frame/audio

Purpose: obtain explicit privacy consent at the exact point recipients are
known.

The shell creates the session only with the selected fixed mode/capture. When
`session.created` arrives, it renders a blocking disclosure before capture:

- What will leave the computer: screen frames, selected-window UI metadata,
  user-entered task text, and optionally microphone audio.
- Scope: full screen or the named selected application; for private scope,
  explain process-bound fail-closed behavior.
- Recipients: the exact safe names from the core disclosure helper, including
  planner, safety/decider, and STT roles where applicable.
- Jobs: planning, safety checking, and speech-to-text as applicable.
- Brain endpoint ownership/status using `brain_url` only as safe display data;
  never display owner tokens.
- Stop/privacy controls and the fact that denial sends no frame/audio.

Required events/command: `privacy.consent_required`, then
`privacy.respond { session_id, accepted }`; render `privacy.accepted` or
`privacy.denied`. If a disclosure cannot be built, fail closed with
`privacy.capture_blocked`/`diagnostic`; do not show a generic â€œI agree.â€

Acceptance: instrumented tests prove that no `capture_once`, frame, audio
chunk, or hosted request occurs before acceptance. Changing recipients,
scope, model, or session requires another disclosure. Previously persisted
consent may be reused only by the existing consent service for the exact
recipient set and scope policy; WPF must not implement a parallel file format.

### 6. Demo dry-run

Purpose: prove the whole path without posting input.

Flow:

1. `brain.start`; render `brain.state` and actionable diagnostics.
2. Create `mode: dry-run`, `capture: screen` (or a selected private target),
   then wait for `session.created`.
3. Complete the hosted-service disclosure before the first capture.
4. Submit non-empty text with `task.submit_text`.
5. Render task updates, plan/command results, replies, and diagnostics. Mark
   every planned input as dry-run; the input backend must not receive it.
6. Offer `session.stop_now`; the same path is used by physical Esc twice.

Needed events/commands: `session.create`, `session.state`, `session.created`,
`task.submit_text`, `task.updated`, `task.reply`, `task.command_result`,
`diagnostic`, `session.stop_now`, `session.stop_requested`, and
`session.closed`.

Acceptance: a scripted demo completes with zero input-posting calls; a stop
at any point releases held input, cancels pending work, sends the existing
escape-scoped NACK when transport is available, and prevents new capture.

### 7. Ready, settings, and diagnostics

Ready screen:

- Shows current mode, capture scope, target identity (safe display name only),
  provider recipient summary, microphone state, and a clear Stop now action.
- Starts new sessions instead of mutating mode/capture underneath a live
  session.
- Keeps Drive absent/disabled with its pending-validation explanation.

Settings:

- Model/provider role selection and credential-management entry point (never
  plaintext credential display).
- Default mode remains dry-run; capture scope and optional target selection.
- Voice/microphone opt-in and Windows capability status.
- Consent management through the shared consent service: show recipient sets,
  allow revocation, and explain that revocation takes effect for the next
  capture/session. Do not write a WPF-specific consent store.
- Diagnostics export that excludes secrets, frames, audio, secure values,
  owner tokens, raw hosted request bodies, and non-target application names.

Diagnostics screen:

- Timeline of safe `brain.*`, `windows.*`, `privacy.*`, `session.*`, and
  `diagnostic` events with severity, code, and recovery action.
- Show resolver ambiguity, stale target, denied privacy, unavailable UIA,
  capture permission, provider, and microphone errors distinctly.
- Include the existing recovery hint (for example, how to start the bundled
  brain) when supplied; do not collapse it into â€œconnection failed.â€

## Recovery rules

| Failure | User-visible response | Safe transition |
| --- | --- | --- |
| Brain unavailable/owned by another process | Show `brain.diagnostic`, URL/ownership status, and supplied start/retry hint | Retry `brain.start`, choose Demo/local, or open diagnostics |
| Invalid/missing provider credential | Redacted provider error; no secret echo | Edit credential or switch to Demo/local |
| UIA unavailable | Explain affected flows and permission/settings path | Stay dry-run screen-only if supported; otherwise fix capability |
| Capture permission denied | No preview and no frame sent | Re-open permission settings or cancel session |
| Privacy denied/timeout/UI unavailable | Explicitly state that no media was sent | Return to capture/disclosure or stop |
| Ambiguous/no target | Show safe candidate diagnostics and require a specific selection | Re-run `applications.enumerate`; never choose arbitrarily |
| Stale/elevated/off-target window | Stop capture/action and show the core diagnostic | Re-enumerate/rebind or choose another target |
| Safety block/expired confirmation | Show blocked/denied, never â€œcompletedâ€ | Submit a new task only after the user understands the result |
| Stop now | Show stopping/released state and pending command outcome | End session; return to Ready after `session.closed` |

All recovery retries are explicit, bounded, and routed through the facade.
The shell never retries an action by replaying a command or bypassing a core
gate.

## Required shell contract additions

The existing Phase 0 facade already defines the authoritative commands and
events for brain/session/task/privacy/safety/stop flows. The WPF shell needs
these additional typed, safe capability/configuration surfaces:

- `configuration.validate` and a safe `configuration.state` projection;
- `windows.capability.check` with derived `windows.capability.uia`,
  `.capture`, `.uac`, and `.microphone` events;
- `voice.enable` and `voice.disable`, subject to the same disclosure gate;
- a shared consent-service read/revoke operation, without a WPF-specific
  persistence format;
- diagnostics retrieval/export that applies the existing redaction rules.

These are plumbing requests, not new privacy or safety decisions. The core
and protocol remain the source of truth. In particular, the shell must not
add a Drive-consent flag, decide whether a command is safe, inspect secure
fields, capture before consent, or store plaintext secrets.

## Acceptance criteria

- A clean first run defaults to Demo/local where available, dry-run mode, and
  microphone off; Drive is visibly disabled and cannot be selected or sent.
- Provider/model validation succeeds or fails with actionable, redacted
  diagnostics; no credential appears in UI logs, exports, URLs, or crash data.
- UIA, capture, UAC, and microphone explanations accurately describe each
  capability and do not convert permission into hosted-service consent.
- `session.created` recipient data drives the disclosure; the disclosure is
  blocking and precedes every first frame/audio for that session.
- Denial, timeout, unavailable UI, failed guard, stale binding, or recipient
  change results in no media being sent and a recoverable diagnostic.
- The demo dry-run completes without calls to the Windows input backend.
- Background requires an unambiguous, revalidated target; secure fields and
  descendants never enter frames, UIA tables, logs, or diagnostics.
- Safety prompts render the existing `confirm.request`; no shell prompt can
  turn a core `block` into an action, and no missing answer becomes approval.
- Stop now and physical Esc twice use the same core path, release held input,
  cancel pending work, send the existing escape NACK when possible, and block
  new capture/commands.
- Settings, consent revocation, diagnostics, and recovery never expose
  plaintext secrets, owner tokens, frame pixels, audio, secure values, raw
  hosted request bodies, or unrelated application names.

## Installed WPF shell workflow

The installed Windows experience is a tray-first WPF shell. Launch `Freefall
Shell` from the Start menu, or run `WinFall.WindowsShell.exe` from the
installed `bin` directory. The bundled `freefall-windows.exe` client must be
beside the shell executable. The shell uses `asInvoker`; launching it does not
request elevation or show a UAC prompt.

The current user workflow is:

1. Open the tray popup. `Dry-run` is selected by default. `Guide` and
   `Background` are available; `Drive` is absent/disabled and must remain so
   until its explicit real-device gates pass.
2. Enter the brain endpoint, maximum run duration, optional private-app label,
   and a harmless task. The shell displays a privacy disclosure and requires
   an explicit acknowledgement before it starts the client process.
3. Select `Run`. The shell starts the existing CLI contract, streams
   presentation-safe stdout/stderr summaries, and shows connection, task,
   privacy, safety, diagnostic, and lifecycle status. It never displays
   command arguments, owner tokens, raw URLs, frames, audio, or raw request
   bodies.
4. Select `Stop` to request repeat-safe process cleanup. The shell waits for
   the client to exit, reaps it, releases the run state, and returns to a
   ready state. Starting another run is a new session.
5. Use the overlay controls only for the current presentation scaffold. The
   overlay can show `Idle`, `Listening`, `Thinking`, `Working`, `Paused`,
   `Error`, and `Done`; it is transparent, non-activating, and click-through.
   It is visual-only and is not yet driven by a session event transport or
   included in capture data.

The shell persists only non-secret settings and bounded history under the
per-user WinFall application-data location. Persisted settings are the brain
endpoint, duration, and other safe shell preferences. History contains a
timestamp, mode, redacted task preview, and outcome. The shell does not save
credentials, API keys, owner tokens, raw task text, command-line arguments,
private target data, frames, audio, or consent decisions. A settings/history
read or write failure is recoverable: the shell reports the diagnostic and
continues with safe defaults where possible.

The current WPF disclosure acknowledgement gates launching the bundled client;
the Rust facade/core remains authoritative for target binding, capture guards,
recipient disclosure, hosted-service consent, command safety, and stop-now.
The full event-transport integration for capability checks, first-frame/audio
consent, and physical-input convergence is still a real-device/integration
item. Documentation must describe these as separate gates rather than imply
that checking the WPF box authorizes capture or input.

## Capability and disclosure language for users

Use these explanations verbatim or preserve their meaning in equivalent UI:

- **UI Automation:** "WinFall may read permitted control roles, labels,
  bounds, enabled state, and values from the selected target. Password fields
  and descendants are excluded. If Windows blocks UI Automation, Background
  and target-bound flows may be unavailable; Dry-run remains the safe fallback
  where supported."
- **Screen capture:** "A screen or selected application image may leave this
  computer only after the session names the capture scope and recipients and
  you accept the disclosure. A stale, changed, or inaccessible target stops
  capture rather than switching to another window."
- **UAC/elevated windows:** "A normal WinFall shell may be unable to inspect
  or control an elevated window. WinFall reports that condition and asks you
  to choose an accessible target. Elevating the shell does not by itself make
  Drive safe or available."
- **Microphone:** "Voice input is off for the text-only demo. If enabled,
  microphone audio may be sent to the named speech-to-text recipient unless
  the session explicitly reports a local speech provider. A Windows microphone
  permission grant is not consent to send audio to a hosted service."
- **Hosted service:** "Before the first frame or audio for a session, WinFall
  names what may leave this computer, the capture scope, the planner/decider/
  speech recipients, and the purpose. Declining means no frame or audio is
  sent. A provider or model change requires a new disclosure."

## Credential and privacy rules

Credentials are entered through the supported provider/configuration path. The
WPF shell never renders, logs, persists, exports, or places credentials in a
URL, command line, navigation state, crash report, history entry, or
diagnostic. The Windows client exposes a current-user DPAPI adapter for
protected credential material, but this adapter is not permission to store
plaintext secrets in shell settings. The installed shell currently refuses to
persist credential-like values and does not implement a second credential
store.

Provider validation must be described as a possible network operation and as
distinct from capture consent. A successful validation does not authorize a
future frame, UI Automation tree, task payload, or microphone stream. The
disclosure must use the recipient data supplied by the session/core; the WPF
shell must not infer that a local planner makes a hosted decider or hosted STT
local.

## Recovery and Stop/Esc twice

Every visible failure must include a safe next action: restore or retry the
brain, correct a provider setting, reselect an unambiguous target, reopen a
Windows capability permission, decline/cancel the session, or use `Stop`.
Recovery is explicit and bounded. The shell never retries by replaying a task,
chooses an arbitrary process, bypasses a safety decision, or starts capture
after a denied disclosure.

The WPF `Stop` button and the client's physical `Esc`-twice path are safety
controls, not ordinary cancellation. Both must converge on the core stop path:
cancel pending work, drain or reject queued input, release held input, prevent
new capture/commands, and report the existing escape-scoped NACK when transport
is available. Repeating Stop or Esc after the run is stopped must be harmless.
The current WPF shell visibly implements repeat-safe process Stop and cleanup;
physical Esc, held-input release, and focus-sensitive convergence require the
interactive acceptance run described below.

## Screenshot evidence for remaining real-device cases

Screenshots are evidence, not a substitute for event logs or a redacted
protocol audit. Capture only test data. Never include API keys, tokens,
passwords, secure-field contents, raw frames/audio, unrelated application
names, or personal notifications. Record Windows build, WinFall version,
display scale, monitor arrangement, elevation state, and timestamp with each
case. The user guide contains the operator checklist and expected evidence
for each remaining case.

