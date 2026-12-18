# WinFall Windows shell-to-client API (Phase 0)

Status: Phase 0 contract proposal. This document defines the narrow boundary
between a future Windows desktop shell and the existing Windows/Rust client.
It does not change the v1 brain protocol and does not authorize a second
safety implementation in the shell.

## 1. Boundary and invariants

The intended ownership is:

```text
Windows shell (tray, popup, prompts, companion window)
        |
        |  this document: typed commands and derived events
        v
Windows client facade (owns one core::Client per session)
        |
        |  existing protocol v1 over loopback WebSocket
        v
Python brain at ws://127.0.0.1:8765/v1/session
```

The shell facade is the only component exposed to the shell. The shell must
not construct `computer.commands`, post input, read frames, read UI Automation
trees, or make safety decisions. It asks the facade to do those things; the
facade delegates to `clients/core` and `clients/windows`.

The following existing rules remain authoritative:

- `dry-run` is the default and plans every input line without posting it.
- `guide` never acts, even if the brain sends an input-posting line.
- `background` requires a bound application and must not steal foreground focus.
- `drive` is not offered or sent by the Phase 0 shell. The existing client
  refusal and `safety::check_mode` gate remain in force until explicit
  consent, takeover, elevated-window, and Esc-twice behavior are implemented
  and tested on a real Windows desktop.
- Secure fields and their descendants are never read, listed, captured, or
  drawn over. Private capture is bound to one process identity (pid plus start
  time) and fails closed if that identity changes.
- The existing brain safety gate decides allow/confirm/block. A shell prompt
  can display that decision and collect a user's answer, but cannot authorize a
  command that the gate did not send.
- Stop-now always releases held input, cancels pending work, sends the existing
  escape NACK where a session exists, and prevents new capture or commands.

### 1.1 Shell event envelope

Events emitted by the facade use one local envelope. The exact IPC or in-process
transport is intentionally not fixed in Phase 0.

```json
{
  "type": "task.updated",
  "sequence": 17,
  "brain_id": "local-1",
  "session_id": "s_1",
  "task_id": 3,
  "data": {}
}
```

`sequence` is local and monotonic per facade instance. `brain_id` and
`session_id` may be absent for pre-session brain and application events. The
facade must preserve the brain's `cmd_id`, `confirm_id`, `frame_seq`, and task
id in the corresponding event data.

The event names below are shell API names. Where a name is already a v1 wire
event, the mapping is exact; where it is a shell-derived event, the mapping is
documented and no new wire event is implied.

## 2. Commands from the shell

Commands return an immediate validation result or an operation id. State and
results arrive as events. An operation must be rejected rather than silently
changed when its preconditions are not met.

| Command | Required data | Existing implementation mapping |
| --- | --- | --- |
| `brain.start` | optional `brain_url`; default `ws://127.0.0.1:8765/v1/session` | `clients/windows::brain::ensure`; retain `Ensured` and the owned `StartedBrain` privately. |
| `brain.stop` | optional `reason` | Close owned sessions, release input, then drop the `StartedBrain`. Never kill a brain the shell did not start. |
| `session.create` | `mode`, `capture`, optional `application` | Build `core::ClientConfig`; call `Client::start`, which sends `session.create` and waits for `session.created`. |
| `session.close` | `session_id`, optional `reason` | Stop the session loop, release input, close the transport, and emit `session.closed`. |
| `task.submit_text` | `session_id`, non-empty `text` | `Client::send_text`, which sends `input.text.append`. The shell may attach a local `submission_id` for UI correlation; it is not sent to the brain. |
| `safety.respond` | `session_id`, `confirm_id`, `approved` | Forward the answer through the client to `confirm.reply`; the shell does not execute the command. See §5. |
| `privacy.respond` | `session_id`, `accepted` | Resolve the pre-capture disclosure gate. No frame may be sent before acceptance. See §6. |
| `session.stop_now` | `session_id`, optional `reason` | Invoke the same core kill/stop path as user Esc twice, release input, NACK pending commands with scope `escape`, and end the run. See §7. |
| `applications.enumerate` | optional `query` | Enumerate Windows candidates using the resolver boundary in §8. Results are local-only. |
| `companion.start` | optional window options | Start the shell-owned companion/overlay controller. It never receives permission to post input. |
| `companion.control` | `action` plus action data | Apply `set_state`, `show_safety_target`, `clear`, or `hide`; see §9. |
| `companion.stop` | none | Hide and dispose of the shell-owned companion window. |

Phase 0 does not expose `session.mode.set`. The mode is fixed at session
creation so that the core gate and the brain's `session.create.mode` cannot
disagree. Changing mode means closing and recreating the session. Whether a
later client can safely negotiate a mode change is unresolved.

## 3. Brain lifecycle

The shell observes these derived events:

| Event | Data | Meaning |
| --- | --- | --- |
| `brain.state` | `state`: `starting\|ready\|failed\|stopping\|stopped`; `brain_url`; `owned`; optional `message` | Lifecycle of the process/connection managed by the facade. |
| `brain.diagnostic` | `code`, `message`, `recoverable`, optional `details` | Startup notes or failures safe to show in diagnostics. |

`brain.start` is `starting` immediately. `brain::ensure` may use an existing
Freefall brain, start the bundled Python brain, or move to the next free port
when another program owns the requested port. The shell displays the final URL
and whether the brain is `owned`; it never displays or persists the owner
token. If the client has an owner token, the existing owner proof in
`session.create`/`session.created` must be checked before anything is captured
or acted on.

`brain.stop` is ordered after session shutdown. A failed start must include the
existing recovery hint where available (for example, start
`freefall-brain.cmd` or use the Start menu entry); it must not be reduced to a
generic “connection failed”.

Unresolved implementation choice: whether the shell talks to the facade
in-process as a Rust library, through a private local IPC service, or through a
child-process protocol. The lifecycle and ownership semantics above apply to
all three choices.

## 4. Session lifecycle and modes

### 4.1 `session.create` request

```json
{
  "mode": "dry-run",
  "capture": "screen",
  "application": null
}
```

`capture` is `screen` or `app`. For `app`, `application` is the structured
identity returned by `applications.enumerate`; the client converts it into the
existing `CaptureScope::Private { display, binding, name }`. For `screen`, the
existing `CaptureScope::FullScreen` is used.

The facade sets these existing `ClientConfig` values:

| Shell field | Core/protocol field |
| --- | --- |
| `mode` | `ClientConfig.mode` and `session.create.mode` |
| available modes | `session.create.modes`; always includes `dry-run`, plus the selected non-default mode |
| `capture`/`application` | `ClientConfig.scope`, `session.create.target_app`, and the private capture policy |
| Windows client identity | `ClientConfig.client_name`, `session.create.client`, `platform: "windows"` |
| input capability | `session.create.input_backend`; `dry-run` for modes that post nothing |
| bundled-brain ownership | `ClientConfig.owner_token` and the existing nonce/HMAC proof |

The facade emits:

```text
session.state { state: creating | ready | running | stopping | closed | failed }
session.created { session_id, brain, provider?, decider?, stt?, voice_local? }
```

`session.created` is a projection of the existing `session.created` payload.
Provider, decider, and STT values are used to build the privacy disclosure;
they are not credentials.

### 4.2 Exact image references on the client-brain wire

Windows negotiates the optional `frame.reuse` capability in `session.create`.
A brain that supports it acknowledges `frame_reuse: true` in `session.created`.
Without that acknowledgement, Windows continues sending JPEG media (kind 1).

With acknowledgement, every observation still performs native capture, secure
field scanning, owner and scope checks, and fresh mapping and AX processing.
Only an exactly equal approved JPEG with unchanged region and keep geometry
may use kind 4. Its normal 13-byte media header carries the new observation
sequence and timestamp, and its four-byte big-endian payload names the
preceding observation sequence. The usual `media.frame.meta` follows with
new capture time, dimensions and mapping data. The brain does not publish
the reference as a new observation until matching metadata arrives. It also
requires valid, advancing capture and header times and a current predecessor.

A frame hold invalidates references. Recovery sends complete JPEG data and
waits for capture to resume. A rejected wire event causes the client to send
a full JPEG on its next capture. Desktop-wide Drive still requires valid
aggregate-display metadata for every observation, including references. The
wire format is defined in `protocol/freefall-protocol.v1.json`.

### 4.3 Mode contract

| Mode | Phase 0 UI | Required behavior |
| --- | --- | --- |
| `dry-run` | enabled and selected by default | Plan and report commands with `observed.via: "dry-run"`; never inject input. |
| `background` | enabled only with an application selected | Act only through the bound target. The core must reject no-target, off-target, stale, disabled, or focus-stealing actions. |
| `guide` | enabled | Explain/point/draw only; the client refuses every input-posting line. |
| `drive` | disabled, not selectable, not sent | Show a stable explanation that explicit desktop consent and real-device validation are pending. Existing CLI/client refusal remains a backstop. |

The shell must not infer that `background` is safe for full-screen capture, and
must not turn `guide` or `dry-run` into acting modes based on a brain response.

Windows private Background reports `observed.via: "ax-undo"` for an exact
verified text replacement restoration and `"ax-undo-toggle"` for an exact
verified two-state native auto-checkbox restoration. The latter requires a
live UI Automation identity and native checkbox state before and after each
toggle. The bounded eight-step chain covers consecutive changes to an
identical control. Unsupported or stale undo is refused without posting a
global shortcut, and a successful toggle restoration does not attest that a
text replacement was restored.

For UI Automation element text insertion the client posts one `SetValue`
mutation and requires exact resulting value readback. If the provider still
reports the original value, a bounded read-only settle allows up to seven
reads over a 250 ms retry window (individual UIA calls remain subject to the
provider timeout). The client validates the control runtime identity, target
process, enabled and nonsecure state, and Background foreground throughout.
An unexpected third value, timeout, Stop, or identity change produces a
refusal without repeating the mutation.

## 5. Task, command, and safety events

### 5.1 Task events

The facade forwards `task.updated` with the existing fields:

```json
{
  "task_id": 3,
  "state": "active",
  "title": "show me a dry run",
  "origin": "user"
}
```

`state` is `queued`, `active`, `done`, or `stopped`. `task.submit_text` itself
has no wire task id; the shell keeps its `submission_id` until the brain's
`task.updated` arrives. `computer.label.updated`, `say`, and
`computer.command.results` may be surfaced as `task.label`, `task.reply`, and
`task.command_result` projections, preserving the original payload and
`cmd_id`. A failed command is a diagnostic, not permission to retry blindly.

### 5.2 Safety events

Forward these v1 events without changing their meaning:

- `computer.safety.started`: show the optional `cmd_id`, risk/reason, and
  target preview. A target and `frame_seq` are feedback only; they do not mean
  that input is approved.
- `computer.safety.finished`: show `outcome` (`allow`, `confirm`, or `block`),
  reason, and optional `withdrawn`. A blocked/withdrawn command must never be
  presented as executed.
- `confirm.request`: show `confirm_id`, optional `cmd_id`, `summary`, and
  `countdown_s` as a safety prompt.

The shell responds only with:

```json
{
  "type": "safety.respond",
  "session_id": "s_1",
  "confirm_id": "0004",
  "approved": false
}
```

The client sends the corresponding v1 `confirm.reply`. Missing, expired, or
closed prompts are denied. The default is denial, matching
`ConfirmPolicy::Deny` and the protocol rule that a timeout is a denial.

Important current API gap: `core::Client::handle` currently answers
`confirm.request` from its fixed `ConfirmPolicy` immediately, and the public
`Client` API has no asynchronous `confirm.reply` method. The Phase 0 facade
must either add a narrow callback/command seam to that client or keep all
confirmations denied until such a seam exists. It must not bypass the client by
opening a second WebSocket or by executing the command in the shell. Choosing
the seam is unresolved; the safety ownership is not.

## 6. Privacy and disclosure events

Privacy consent is a separate gate from per-command safety. The first screen
frame must not be captured or sent before the user accepts the recipients.

The facade emits these shell events:

| Event | Data | Source/mapping |
| --- | --- | --- |
| `privacy.consent_required` | `scope`, `what`, `recipients`, `jobs`, `brain_url` | `disclosure::recipients`, `disclosure::brain_recipient`, and `disclosure::line` after `session.created`, before `capture_once`. |
| `privacy.accepted` | `scope`, `recipients` | Successful `consent::Gate::check`; only then may capture begin. |
| `privacy.denied` | `reason` | User denial, timeout, or unavailable UI; no frame is sent. |
| `privacy.capture_blocked` | `code`, `reason` | A failed `privacy::plan_capture`/`FrameGuard` decision or target identity change. |
| `privacy.frames_held` | `reason`, `since` | Projection of the protocol's `client.state.frames_held*` when supported. |

`recipients` names the brain/model/safety/STT services using the existing
disclosure logic. The shell must not display API keys, raw provider URLs when
the disclosure helper intentionally reduces them to a recipient name, raw
frames, secure-field values, or another application's name. Local-only model
paths remain eligible for a “no hosted services” disclosure.

The current terminal implementation uses a synchronous `consent::Gate` and
stores accepted recipient sets in its consent file. Whether Phase 0 persists
the same decision through the Windows shell, or keeps the decision in a
platform-neutral consent service, is unresolved. The ordering and “no frame
before yes” rule are fixed.

## 7. Stop-now

`session.stop_now` is a high-priority local command. It must be accepted even
while the task loop is waiting for the brain or a command batch is running.

Required ordering:

1. Mark the session stopped so no new command or capture can start.
2. Cancel the pending queue and release every held key/button through the core
   input backend.
3. Send `computer.input.nack` with `scope: "escape"`, pending `cmd_ids`, and
   the `released` list when the transport is still available.
4. Emit `session.stop_requested`, then `task.updated`/`session.state` as the
   core reports them, and close the session cleanly.
5. If the shell owns the brain and no other shell session is using it, stop the
   brain child.

The physical Esc-twice path must call this same operation. The existing core
`KillSwitch`/`InputArbiter` remains the source of truth: agent-generated input
is ignored, two user Esc presses within the existing one-second window kill
the session, and held input is released. The shell may expose a Stop button,
but it must not implement a competing timer or release algorithm.

Current API gap: `Client::on_user_event` is public, but a direct shell stop
method is not. Adding a small facade method that reaches the existing kill
path is unresolved; synthesizing an independent stop protocol is prohibited.

## 8. Application enumeration

`applications.enumerate` is local and returns candidates, not permission to
launch or target one. A result has this shape:

```json
{
  "display_name": "Notepad",
  "executable": "notepad.exe",
  "process_id": 4242,
  "window_handle": 123456,
  "app_user_model_id": null,
  "launch_command": null,
  "confidence": "exact",
  "target_binding": { "pid": 4242, "start_time": 123456789 }
}
```

`target_binding` is retained by the facade and is converted to the existing
`TargetBinding`; it is not sent to the brain as a secret or as free-form UI
text. `window_handle` and process details are local diagnostics. A future
resolver may add Start Menu, registry, Store AppUserModelID, and known-alias
sources, but every source must normalize to the same identity.

The current Windows code supplies the process/window foundation through
`winlist::RawWindow`, `window_infos`, `owner`, and the `win::find_target`
path. The facade must preserve these rules:

- reject ambiguous matches rather than choosing one;
- never use `ApplicationFrameHost.exe` as the Store app identity;
- never bind Windows Terminal to cover unknown tabs; console targets must be
  resolved to their own window/process when possible;
- include executable, title, and a reason in no-match diagnostics;
- revalidate pid, process start time, and window ownership before every
  sensitive capture, UI Automation read, or input action.

Unresolved implementation choices: whether enumeration and launching belong in
the shell or Rust, how Store app launch commands are resolved, and the exact
confidence vocabulary. The identity and rejection rules are fixed.

## 9. Companion control

The companion is a shell-owned, presentation-only controller. Phase 0 exposes
only these actions:

```text
companion.start
companion.control { action: set_state, state }
companion.control { action: show_safety_target, cmd_id, frame_seq, target }
companion.control { action: clear }
companion.control { action: hide }
companion.stop
```

Allowed states are `idle`, `listening`, `thinking`, `working`, `paused`,
`error`, and `done`. The facade emits `companion.state`,
`companion.target_shown`, `companion.cleared`, `companion.hidden`, or
`companion.error`. The companion never injects input, changes focus, or adds
itself to captured frames. It is click-through when shown and must be
DPI-aware.

`show_safety_target` is fed by `computer.safety.started` and must use the
event's `frame_seq`/display coordinate space. It is withdrawn on the matching
`computer.safety.finished` with `withdrawn: true`.

The protocol schema marks Windows `draw` as TODO and the Windows client does
not advertise the `draw` capability. Therefore Phase 0 companion controls are
shell-local state/preview controls; they must not pretend that `ink.draw` or
`draw.event` is implemented on Windows. Mapping the controller to a real
transparent Win32/WinUI/Tauri overlay, and deciding how future draw lines map
to it, are unresolved. A missing overlay is reported as `companion.error` or
`unsupported`, not silently treated as an acting command.

## 10. Diagnostic events

All user-visible failures use the same derived event:

```json
{
  "type": "diagnostic",
  "severity": "info | warning | error",
  "source": "brain | session | safety | privacy | windows | companion",
  "code": "no_target_app",
  "message": "Background mode needs a selected application.",
  "recoverable": true
}
```

The facade maps, without changing their meaning:

- `brain::ensure`/transport failures and `error` to `brain` diagnostics;
- `computer.command.results` with `ok: false` to `session` diagnostics,
  preserving `cmd_id` and the existing codes such as `stale_target`,
  `no_frame_mapping`, `off_target_window`, `element_disabled`, and
  `background_focus`;
- `computer.input.nack` to an informational stop/takeover diagnostic;
- `Client::log` and Windows refusal hints to `windows` diagnostics;
- consent/guard decisions to `privacy` diagnostics;
- resolver ambiguity/no-match and companion limitations to their respective
  sources.

Diagnostics must be safe to render in a tray popup and safe to log. They must
not contain frame pixels, secure values, API keys, owner tokens, full hosted
request bodies, or names of non-target applications.

## 11. First vertical slice

The first implementation should prove the contract with one user-started,
text-only dry run:

1. Shell issues `brain.start`; it shows `brain.state: starting` and then
   `ready` or a recovery diagnostic.
2. Shell issues `session.create` with `mode: dry-run`, `capture: screen`.
   The facade performs the existing owner proof and emits `session.created`.
3. Facade emits `privacy.consent_required` before its first real frame. The
   shell accepts or denies through `privacy.respond`; denial sends no frame.
4. After acceptance, shell issues `task.submit_text` with non-empty text.
   The facade captures through the existing privacy guard and calls
   `Client::send_text`.
5. Shell renders `task.updated`, safety events, command results, replies, and
   diagnostics. Planned input is visibly marked dry-run and cannot reach the
   Windows input backend.
6. Shell issues `session.stop_now` or the user presses Esc twice. The same
   core stop path releases input, sends the escape NACK, closes the session,
   and stops an owned brain.

No application launch, Live mode, microphone, Drive mode, drawing, or history
storage is part of this slice.

## 12. Acceptance checks

- A clean shell start reaches a ready brain or gives an actionable diagnostic;
  owner tokens are never exposed.
- The default session request is `dry-run`; a full-screen dry run sends no
  input-posting calls.
- Background mode cannot be created without a selected, unambiguous target.
- Guide mode refuses acting commands even if the brain sends them.
- Drive is visibly disabled and is not present in Phase 0 session creation.
- No frame is sent before privacy acceptance; denial closes the run cleanly.
- A `confirm.request` is shown with its countdown, and the default/no-answer
  result is denial through the existing gate.
- Safety previews are feedback only; only core-approved commands execute.
- Stop button and physical Esc twice converge on the same stop/release/NACK
  behavior.
- Secure fields, non-target app identity, credentials, and raw frames never
  enter shell diagnostics.
- Application enumeration rejects ambiguity, Store frame-host identity, and
  unsafe Windows Terminal targeting.
- Companion failure is visible and cannot cause input or capture.
- Existing protocol/core and Windows backend tests remain unchanged and are
  still the validation authority; no protocol schema change is required for
  this documentation-only Phase 0 contract.

## 13. Unresolved decisions register

1. In-process Rust facade vs private local IPC vs child-process control.
2. Asynchronous confirmation and privacy callbacks needed to adapt the current
   synchronous `ConfirmPolicy` and terminal `consent::Gate` APIs.
3. The direct public stop method that reaches the existing `KillSwitch` path.
4. WinUI 3 vs Tauri/other Windows window technology for the shell and
   companion.
5. Windows consent persistence location and format; secrets remain in Windows
   Credential Manager/DPAPI or an equivalent secure store, never plaintext.
6. Full resolver sources and Store launch behavior.
7. The future Windows draw/overlay wire mapping and whether Live mode belongs
   in the first Windows release.
