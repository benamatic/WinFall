# WinFall Windows port completion checklist

This is the coordinator ledger for making WinFall fully usable from the Windows sidebar/tray shell. Checked items are completed in this working tree; unchecked items are remaining acceptance work.

## Current status and remaining Mac parity (0.3.12 sprint)

The installed release is **0.3.11** with GPT-5.6 Luna Low, standard usage, and local Parakeet. The original Mac source at `27446d5` remains the reference. Earlier sections below are milestone history and should be read with the current evidence in this section.

- [x] Persistent owner-verified brain session, selected ChatGPT plan and Ollama model discovery, local PCM streaming, generated-speech task activation, spoken replies, memory, bounded reconnect, and spoken Stop/resume.
- [x] Real Windows TTS tests against private native edit/button/calculator-style fixtures with independent state readback. Built-in Notepad initially refused replacement safely when launched without retained GUI-thread focus.
- [x] Initial secure password-field masking before JPEG transmission on a real native fixture and verified target identity for Private/Background modes.
- [ ] **Windows platform owner:** fix no-focus built-in Notepad replacement and verify actual app readback; extend target app switching/open, browser/Electron/Office/Store/console support, secure field and display coverage.
- [ ] **Protocol owner:** complete task-list operations, Guide point/draw/ink/highlight and safety target/confirmation events using original Mac protocol; verify command and event mapping.
- [ ] **Shell owner:** mirror working companion, task tray, guide overlays, confirmation controls, and explicit private Drive consent UI; retain no-focus visual overlays.
- [ ] **Coordinator:** real target-scoped Drive acceptance and integration/release. Private Drive parser and gated owner consent are source-tested; full-screen Drive, system integrity boundary, physical stop/takeover and actual hardware checks remain open.
- [ ] **Shell and protocol owners:** remaining shortcuts, voice-device/language settings, local replay/latency, MCP, and optional hosted Live provider parity. ChatGPT subscription is a planner provider; separately configured realtime models can require service credentials.
- [ ] **Release owner:** build/release integration, production signing and full app matrix, installation/upgrade and compatibility regression evidence.



## Foundation and coordination

- [x] Copy the handoff locally and clone the WinFall repository.
- [x] Separate handoff requirements from coordination instructions.
- [x] Record implementation priorities and one-owner agent scopes.
- [x] Install and verify Rust 1.98.1, Cargo, rustfmt, and clippy.
- [x] Install the .NET 8 SDK for the native Windows shell toolchain.
- [x] Choose WPF as the first native shell technology for this environment.

## Client contract and safety

- [x] Define the shell-to-client lifecycle, command, event, privacy, safety, stop, application, and companion contract.
- [x] Add the OS-neutral shell state/event boundary with dry-run default and Drive disabled.
- [x] Add public shell-boundary integration tests.
- [x] Add `Client::stop_now()` using the existing Esc-twice release/NACK path.
- [x] Add repeat-safe stop/release/NACK tests.
- [x] Add the typed shell request facade and safe CLI invocation-plan validation.

## Windows application identity

- [x] Add structured application identity and deterministic ambiguity rejection.
- [x] Reject unsafe Windows Terminal targeting.
- [x] Preserve Store app identity instead of `ApplicationFrameHost.exe`.
- [x] Add local Windows application enumeration with `TargetBinding`.
- [x] Add resolver and enumeration tests for Win32, Store, ambiguous, dead-process, query, and Terminal cases.
- [x] Add Start Menu, registry, Microsoft Store AppUserModelID, and known-alias discovery sources.
- [x] Add strict private-target process/window revalidation planning through the shell facade.
- [x] Wire every private-app launcher to construct a live binding and call the strict facade plan before capture; focused launch tests pass.

## Native WPF shell

- [x] Build the WPF project and add a single-instance tray application scaffold.
- [x] Add popup task entry with Dry-run, Background, and Guide modes; keep Drive disabled.
- [x] Connect shell controls to the typed invocation facade with provider/model/microphone validation.
- [x] Start/connect to the bundled brain and show actionable recovery diagnostics.
- [x] Stream parsed task, command, safety, privacy, lifecycle, and diagnostic events into the popup.
- [x] Replace text parsing with version-1 structured Rust JSON-lines events, retaining a redacted legacy fallback.
- [x] Implement Stop-now convergence at the client/process boundary with the core Esc-twice path; live desktop confirmation remains pending.
- [x] Make shell process Stop convergence repeat-safe and prevent duplicate history during exit races.
- [x] Add initial non-secret settings, bounded history, and diagnostics views.
- [x] Build the WPF shell with zero warnings and zero errors.
- [x] Add single-instance tray process locking and repeat-safe listener shutdown in the 0.3.4 source.
- [x] Show the requested provider/model separately from the actual session provider, decider and STT.
- [x] Map legacy Local/self-hosted default settings to the user's configured Ollama model.
- [x] Build the updated 0.3.4 WPF source with zero warnings and zero errors.
- [ ] Verify the same startup, provider selection and session status in the installed 0.3.4 shell.

## Ollama local planner milestone

- [x] Confirm the user's configured provider is `ollama:gemma4:12b`, with local decider, `parakeet:v3` speech and Ollama cloud disabled.
- [x] Diagnose the stale installed brain process using OpenRouter despite the user's Ollama configuration.
- [x] Complete a real typed `hello` Dry-run in installed WinFall 0.3.2 after manually restarting the stale brain with the Ollama configuration (exit code 0, no hosted services).
- [x] Implement Windows user-environment fallback for brain provider, decider and STT, preserving explicit process/CLI overrides.
- [x] Start the bundled brain with the selected Ollama provider explicitly from the shell.
- [x] Add an expected-provider check before capture and regression-test provider mismatch.
- [x] Add local-only Ollama endpoint enforcement and verify rejection of a remote HTTPS Ollama endpoint.
- [ ] Upgrade to the 0.3.4 package and verify that Start menu startup, bundled brain recovery, actual session provider and typed Dry-run work together.
- [ ] Verify that stale or mismatched brain provider is rejected in the installed shell before capture.
- [ ] Run real spoken tasks over the installed continuous Parakeet listener with Ollama selected.

## Onboarding, privacy, and credentials

- [x] Write the onboarding/privacy UX specification.
- [x] Add a Windows DPAPI protect/unprotect adapter with a non-Windows fail-closed path.
- [x] Implement first-run model/provider setup and validation.
- [x] Explain UI Automation, screen capture, UAC, and microphone access in the shell.
- [x] Require hosted-service disclosure before the first frame/audio.
- [x] Integrate a Windows Credential Manager/DPAPI boundary; secrets remain outside settings, history, and diagnostics.
- [x] Add local-only model/provider and speech capability seams.
- [x] Add the local Parakeet transcription command and verify it against the packaged TTS fixture.

## Companion, overlay, voice, and live features

- [x] Implement DPI-aware transparent click-through companion overlay.
- [x] Implement idle/listening/thinking/working/paused/error/done states.
- [x] Implement safety target previews, highlights, arrows, circles, labels, and clear.
- [x] Exclude the overlay from capture and prevent focus theft.
- [x] Add global shortcut registration and conflict reporting.
- [x] Add Windows microphone selection, bounded WASAPI recording, and the original 0.3.2 WPF Talk control; the packaged default-device bounded capture was verified.
- [x] Add a Windows Core Audio input-device enumeration seam and connect it to the local capture helper.
- [x] Add a continuous local Parakeet listener with energy VAD, transcript delivery via JSONL, and no persisted raw audio.
- [x] Wire the 0.3.4 shell to start the listener automatically, mute/resume it, preserve tray listening and terminate its child process tree on Exit.
- [x] Route voice transcripts to the task box and automatically start an idle run when disclosure is accepted. When a run is already active or disclosure awaits acknowledgement, leave the new transcript for review.
- [x] Fix premature Listening status and recursive Stop cancellation in the 0.3.4 source.
- [ ] Verify a real spoken sentence after leaving the installed 0.3.4 shell in Listening for several minutes.
- [ ] Verify Mute, Listen, tray hide/show, Exit process cleanup, and continuous transcript delivery with disclosure checked and unchecked.
- [x] Add capture-free Live-mode UI and reconnect states; real capture/microphone testing remains pending.
- [ ] Keep Drive disabled until consent, takeover, elevated-window, and Esc-twice tests pass on real hardware.

## Packaging and release

- [x] Include the WPF shell in the WinFall MSI and Start Menu entry; build produced `WinFall-0.3.2-x64.msi`.
- [x] Build and preflight the 0.3.3 always-on voice candidate; installation and live voice verification remained pending.
- [ ] Build and preflight the 0.3.4 package with Ollama and voice fixes.
- [ ] Complete elevated 0.3.4 upgrade and verify installed version, payload, Start menu entries, brain startup and shell operation.
- [x] Build the x64 MSI with the bundled Rust client, WPF shell, Python brain, locked dependencies, and strict signer-map validation.
- [x] Add explicit MSI Preflight, Install, Upgrade, and Uninstall checks with rollback limitations stated.
- [x] Run elevated clean install, payload/PATH/shortcut/brain-import checks, and uninstall cleanup; the transaction passed on the Windows machine.
- [x] Run an elevated upgrade transaction and deterministic rollback test; 0.2.0 upgraded to 0.3.0, the deliberate missing-transform failure returned MSI 1624, and cleanup left no product residue.
- [x] Add signed-update metadata schema and explicit update/rollback policy; update UI and production signing remain pending.
- [x] Add a deterministic rollback-test mode that requires distinct MSI fixtures and fails closed without them.
- [ ] Produce signed production binaries.
- [x] Update Windows onboarding/user documentation and add the screenshot/evidence checklist.
- [ ] Capture and attach the real Windows screenshots/evidence.

## Acceptance and regression

- [x] Run Windows client tests and E2E fixtures on this real Windows desktop; the guarded fixture suite passed 4/4.
- [ ] Test Notepad, Calculator, Chrome/Edge, Electron, Office, Store apps, consoles, and ambiguous matches.
- [ ] Test multiple monitors, DPI scaling, elevated windows, secure fields, and overlay exclusion.
- [x] Verify the installed 0.3.2 WinFall Start Menu shell shortcut launches a responsive WPF shell, the Talk control is present, the installed default microphone helper captures a bounded WAV, and the bundled brain imports successfully; visual tray/popup evidence remains in the screenshot item.
- [ ] Verify the installed 0.3.4 shell shows Mute/Listen and the expected continuous local voice behavior.
- [x] Verify dry-run sends no input and privacy denial sends no frame/audio with deterministic acceptance tests.
- [x] Verify stop button and physical Esc twice converge and release held input with deterministic acceptance tests.
- [x] Verify API keys never appear in plaintext files or diagnostics with deterministic secret-audit tests.
- [x] Re-run full clients workspace formatting, clippy, and tests; all passed.
- [x] Run read-only MSI preflight on the rebuilt artifact; install/uninstall still requires an elevated interactive Windows runner.
- [x] Confirm macOS and Linux clients remain unaffected by the full workspace test run.

## 0.3.5 Ollama model selection

- [x] Discover installed models from the local Ollama service in the Windows shell.
- [x] Persist the selected model for later runs and start an isolated bundled brain on an available loopback port when another brain is running.
- [x] Build the 0.3.5 MSI; read-only package checks passed.
- [ ] Verify upgraded shell dropdown and selected-model persistence on the Windows desktop.

## Current work — original Mac port

**Base reference:** original checkout commit `27446d5` (Freefall 0.3.0), especially `app/Sources/FreefallApp/AppState.swift` and `app/Sources/FreefallClient/ClientSession.swift`. The shared Python brain and Rust protocol are already present. Installed baseline is WinFall 0.3.7 with `nemotron-3.5-bolt:e4b`.

The original Mac app keeps an owner-verified brain connection open across tasks, streams frames, processes command events as they arrive, and retains task/conversation state. Its standard local speech path is push-to-talk with early transcription, and its separate hosted Live mode is continuous; Windows must adapt the local voice path for continuous listening per the requested interaction. The existing Windows shell starts a new one-task client for each completed utterance. This is the main parity gap.

### Critical path (active agents)

| Priority | Owner | Status | Acceptance item |
| --- | --- | --- | --- |
| P0 | Ollama / protocol agent | In progress | Add opt-in long-lived Windows client session reusing `core/session.rs`, owner handshake, shared brain and existing command execution. Keep one session ID across two consecutive requests. |
| P0 | Ollama / protocol agent | In progress | Use `input.text.append` with `spoken:true` for local speech, as the original Mac on-device fallback does. Preserve stop words, speech attribution and shared task state. |
| P0 | Ollama / protocol agent | In progress | Stream task, label, safety and `say` events while pumping. Per-task completion releases held input without terminating the connection. Stop, EOF and privacy failure release resources. |
| P0 | Shell / voice agent | In progress | WPF owns a persistent client process and forwards typed and spoken requests over JSONL; reuse Mac `AppState.connect/openSession/wire/ask` lifecycle. |
| P0 | Shell / voice agent | In progress | Keep connection readiness separate from task progress. Present model replies immediately, preserve history, and issue later voice requests without process restart. |
| P0 | Shell / voice agent | In progress | Reconnect on model, capture scope, target, mode or consent changes, with no stale task replay or unwanted foreground focus. Keep local listening and Mute/Listen. |
| P0 | Coordinator | Pending integration | Prove two consecutive typed/spoken requests use one real Nemotron session; prove a follow-up retains prior answer/context. Verify local-only disclosure before media. |
| P1 | Windows platform / release agent | In progress | Port Mac Background select-all/replace-selection behavior using verified Windows UIA element identity and readback. Fail on unsupported controls without appending/repeating incorrectly. |
| P1 | Windows platform / release agent | In progress | Audit and implement Windows secure-field image redaction/hold before transmission, based on Mac `Capture.swift` and `SecureFieldMask.swift`. |
| P0 | Windows platform / release agent | Pending source freeze | Build updated Rust/WPF x64 MSI from final source, verify staged hashes and package preflight, preserve prior release. |
| P0 | Coordinator | Pending package | Install candidate and verify persistent session and real Windows app interaction. Do not mark completed until observable evidence exists. |

### Remaining Mac parity backlog (assigned)

| Priority | Owner | Status | Acceptance item |
| --- | --- | --- | --- |
| P0 | Ollama / protocol agent | Pending | Port original `ClientSession.sendAudio/endAudio` and early transcription pipeline to continuous local Windows VAD, using loopback audio only, or equivalent local partials. Verify speech while talking, measured onset-to-transcript and first-action latency. |
| P0 | Ollama / protocol agent | Pending | Port original semantic completion/settled-frame checks. Prevent repeated mutating cycles after an achieved goal; actual terminal Calculator 19 and one-time Notepad append, including model stopping. |
| P1 | Shell / voice agent | Pending | Port spoken `say` replies from Mac `Speech.swift` via Windows local TTS (optional setting), interrupt immediately on new speech or Stop, and avoid listening to synthesized output. |
| P1 | Shell / voice agent | Pending | Port task tray, follow-up conversation context, recovery and reconnect UI from Mac AppState/PopoverView. Keep persistent session active while tray hidden. |
| P1 | Shell / voice agent | Pending | Wire companion/point/draw states, target callouts, guide and confirmation pill to actual streamed events; verify click-through and no focus theft. |
| P1 | Windows platform / release agent | Pending | Verify target-specific click/key/AX operations, actual app opening, and direct command grammar on Windows; preserve foreground focus and reject ambiguous/stale/elevated targets. |
| P1 | Windows platform / release agent | Pending | Run UI Automation/app matrix (Notepad, Calculator, Edge/Chrome, Electron, Office, Store, consoles), multi-monitor/DPI, secure fields, capture exclusion. Record actual task outcomes rather than only input acknowledgements. |
| P1 | Coordinator | Pending | Real Windows safety matrix: first Esc, Esc twice, immediate Stop, takeover, modal approval/denial, repeated stop, device changes and sleep/resume. Drive activation remains gated by evidence. |
| P2 | Shell / voice agent | Pending | Configurable shortcuts, local model/microphone setup, permissions, settings and onboarding parity. |
| P2 | Ollama / protocol agent | Pending | Reuse existing task memory, MCP, local replay/latency and model capability interfaces. Verify local models; hosted Live and other providers are separate optional capabilities. |
| P2 | Windows platform / release agent | Pending | Full shared-client compatibility/regressions, clean/upgrade/uninstall/rollback, code signing and production update manifest. |
| P2 | Coordinator | Pending | Full Mac parity review and live desktop evidence sign-off. |

### Already verified before this sprint

- [x] Windows bundled brain and local Ollama model discovery, selectable model setting, loopback-only provider identity guard.
- [x] 0.3.7 installed, verified local Nemotron vision and private Notepad capture; native-import deadlock corrected.
- [x] Local microphone listener starts, Mute/Listen restarts, real utterance is transcribed and a spoken request automatically completed in the singular-run shell.
- [x] Actual private Background input reached Notepad and Calculator. The exact append succeeded once in a test and Calculator reached correct 19 in a test.
- [ ] Stable end-to-end task completion for arbitrary app actions; repeated text and calculator cycles were observed in other tests.
- [ ] Natural continuous local voice-to-action using a persistent session and timely speech/reply/action events. This is the current primary objective.



## 0.3.9 sprint assignments

- Ollama / protocol: persistent PCM wire events, real local early transcription and automated TTS-to-Nemotron session acceptance.
- Shell / voice: continuous input VAD, microphone PCM integration, spoken replies, local interruption and echo control.
- Coordinator: selected local planner completion verifier, action reliability, final acceptance and installation.
- Windows platform / release: secure field capture masks and holds, private editor fixture, package build and independent preflight.

## December 18, 2026 — Windows 0.3.18 development sprint

The installed 0.3.17 package was verified against its frozen stage, including the native executable, WPF executable and DLL, and 112 Python source files. Its SHA-256 is `C37F7102303D2686AE854ECDA158E6CFA9A03A24B3BE812BB0A7390279C77EC7`. The GPT-6 Luna default was retained. Current source adds locally measured latency improvements and user-controlled action pacing.

| Owner | Acceptance | Status |
| --- | --- | --- |
| Coordinator | Existing 0.3.17 installed identity and package preflights | Verified |
| Platform | Active local screenshot cadence, secure-field redaction, responsiveness | Real nonactivating private fixture verified 50 observations/10 s; median scan improved 60 to 54 ms. Active command/PCM poll reduced from 30 to 10 ms. |
| Platform | Physical entire-desktop Drive across two monitors | Attempted; owner-proved session and disposable target identity verified. Aggregate capture held on password-scan budget before input. Physical keyboard, pointer, takeover and Esc remain open. |
| Protocol | Safe early intent, current frame validation and provisional action journal | Source tested; explicit bounded horizontal Private Background scroll added. Final send revalidates screen context. New real-hosted early action timings remain open. |
| Protocol + platform + shell | Action rate selection and enforcement | Source tested. Normal 60/min default, Fast 120/min only by explicit user choice. Owner-proved session field, admission intervals of 1,000/500 ms; release and stop immediate. Capture rate independent. No new hosted calls/concurrency. |
| Shell + protocol | Hold-to-talk option | Source and hidden IPC tested. Always-on default retained; choose Hold to talk under Settings > Global shortcut. Local microphone/device and physical chord tests remain open. |
| Shell | Local activity timeline and compact review | 256 recent events including native command acknowledgement, capture timings/holds, and safety/task milestones. Review only, no action execution. |
| Platform | Multi-step verified native undo | Real disposable Private Background fixture verified three exact reversals, eight-step cap, external edit refusal and Stop invalidation. Other operation classes remain open. |
| Protocol | Planner startup latency | Prepared provider handoff saves duplicate local discovery. Mock median 0.17 ms prepared versus 200.66 ms with an injected 200 ms discovery delay; no live hosted timing asserted. |
| Shell | Voice/UI transport latency | Congested PCM fixture 24 chunks in 270.3 ms without WPF dispatcher pumping, previously unfinished after 1,076.5 ms. Fallback grace 1,000 to 250 ms, timer measured 247.1 ms. |
| Coordinator | Wider application discovery matrix | Six read-only tests passed; no real browser, Office, Electron, Store or console interaction coverage asserted. |
| Coordinator | Final source regression | 292 Rust tests passed, two manual markers ignored; 285 Python tests passed, 37 platform/optional skips; 203 WPF hidden assertions and clean Release build. |
| Coordinator | Production installer signing, clean/rollback hardware | Signing identity unavailable; isolated clean install/uninstall/rollback and hardware acceptance remain open. |

Physical global capture remains fail-closed. A private fixture benchmark is not a global desktop action acceptance or evidence of 300 native actions/min. Named ChatGPT subscription planner receives selected image/text context and still uses the standard Low effort route, with no additional hosted worker fan-out. Local model and separate realtime transport experiments remain deferred.
- Packaged WinFall 0.3.18 x64, 54,644,894 bytes, SHA-256 `C429B8B29D951E15DD90B6063096E4F5A7E30A2034679CA51F26F8A8E559E1CC`. Both independent MSI preflight checks passed. All 115 frozen Python source files matched and 4,613 dependency/runtime hashes were unchanged. The previous installed version remains 0.3.17.
- Exact package-stage native private fixture with local scripted brain: three actual wheel callbacks in each rate mode, foreground unchanged. Normal gaps 1,001.4 and 1,018.5 ms. Explicit Fast gaps 510.3 and 510.9 ms. No model service called. An earlier secondary-monitor fixture attempt held because no target window intersected the selected display; no input was posted on that attempt.

## December 18, 2026 — current README P0/P1 roadmap sprint

The preceding milestones document historical acceptance at earlier builds. This checklist tracks the current roadmap in README.md from the 54a34ed baseline, with the prior 0.3.18 release evidence retained. A development-source pass and a manual hardware pass require separate evidence.

### P0

- [x] Negotiated changed-image-only delivery with fresh sequence, timestamp, geometry, and metadata; older peers continue to receive full JPEG. Independent native private fixture demonstrated unchanged-image reference, changed JPEG following an independently read edit, and reference recovery with the foreground unchanged. Focused frame/hold/consent/protocol/settle tests passed 73/73.
- [x] Conservative local Windows completion, intent, risk, and stale-plan decisions with scoped operation-time native evidence and fresh capture. Independent 457-test decision, effects, MCP, voice, frame and stale/repeat regression passed. Unknown current-state or generic semantic evidence remains unverified; non-Windows compatibility preserved.
- [ ] Reliable physical desktop-wide Drive and secure-scan performance. Secure scanning source optimized without reducing existing coverage or bounds; actual private password redaction verified. Two-monitor physical takeover, Esc, and desktop-wide acceptance deferred by the user for a separately arranged run.
- [x] Local voice-to-first-action latency and reliable completion software. Independent generated PCM and scripted planner integration admitted a safe command at 983.26 ms after first voiced PCM, before audio-end; simulated acknowledgement at 995.86 ms. Independent voice regression passed 84/84. Actual hardware and hosted latency remain separate.

### P1

- [ ] Real app compatibility. Two actual disposable app routing/readback scenarios passed on a separate unselected desktop and standard private UIA Insert independently passed native readback; Chrome's isolated local-page edit failed exact value verification and foreground preservation was not established. A bounded read-only verification improvement after a single SetValue passed deterministic and native Win32 tests; Chrome requires isolated retest. Browser/Electron tests stopped; Office unavailable in current inventory; Store and console acceptance remain open.
- [x] Wider reversible undo for a standard native private two-state checkbox, with exact identity and independent state readback. Eight-step bound, external change refusal, unrelated action invalidation, Stop, and unchanged foreground independently verified. This proves checkbox control-state restoration.
- [x] Richer companion, safety acknowledgement and activity review. Independent WPF Release build clean and combined hidden harness 223/223; distinct plan, generic acknowledgement, verified native readback, simulation, task report and hold/recovery. No visible window activation in hidden harness.
- [ ] Physical hold-to-talk, microphone device transitions, and acoustic echo reliability. Software and generated-speech test work continues; physical tests deferred by the user.

Development candidate 0.3.19 was built and independently preflighted from frozen local source commit 2e02b69a294e47719685244be0b71d764c28c19a39cc4fe98ad519cde3b26716. The final affected voice suite passed 235 with 12 platform/documentation skips; final independent Rust broad regression recorded 324 harness-reported passes and three manual ignores, plus four actual opt-in native private fixture passes. All 4,746 staged hashes were independently verified, including 115 byte-identical packaged source files and 4,613 unchanged dependency/runtime files. The MSI is 54,648,990 bytes, SHA-256 C1F0DC42627C60E89EA5B5CEC3D7677F8045ECF543CDFC7D18D5430BD5292C5F. No installation or production signing was performed.

Full upstream Python collection (before the final narrow intent fix): 4,967 passed, 117 skipped, 62 failed. Of 62 failures, 59 independently reproduced on the immutable 54a34ed baseline; two provider-configuration tests passed isolated on both baseline and final source, and an unchanged gate timing test passed isolated on both builds. The full collection is not green. Final changed intent/voice cases were independently rerun in a fresh process after the correction. No new persistent product regression was identified.

### Follow-up: full Python regression green

- [x] Corrected the full suite's configuration isolation, platform-specific test contracts, actual opt-in memory-log privacy check, Guide sink fixture initialization, Quartz parity host and Windows runtime prompt expectations, and CLI transcription cancellation.
- [x] Unified Windows dependency lock and pip report validation with the shared checker, including the already-locked local-stt/voice dependency pins. Preserved signer, runtime import, staging and installer checks.
- [x] Ran every collected Python test using a clean pinned Python 3.13 environment and Git for Windows sh for local installer-script fixtures. Independent result: 5,038 passed, 117 existing skips, zero failures in 644.51 seconds. The original adversarial regex timing guard passed without alteration.
- [x] Verified original test coverage retained, with one additional registry fallback case and the Start Menu staging test expanded to cover the native client, WPF shell and cmd launchers.

This is a later local source validation. The previously built 0.3.19 MSI remains preserved and has not been rebuilt from these changes. Physical device/app acceptance remains open. No source was pushed or release published.

### WinFall 0.3.20 development installer

- [x] Build from frozen local source de83b375353b6f2fae34bddf6c4f1482e06001b57c528928379ab931aaae38b0, including the full Python suite remediation and user-selected cyberpunk robot installer artwork.
- [x] Verify 4,746 staged file hashes, 115 exact packaged Python sources and 4,613 unchanged dependency/runtime hashes; shared Windows lock and report checks each passed 48 exact pins. Independent focused 94/94 regression and new installer bitmap test passed; all 56 coordinator packaging tests passed.
- [x] Verify custom 493×312 RGB WiX welcome/exit dialog bitmap by read-only extraction, byte-identical to source SHA-256 5CAE5EA6AEB2DF5281C100EF1F4CABAFE647D29EA75E17192ED15CB968B9F6CE. White text area and standard banner preserved.
- [x] Release and independent QA MSI Preflight passed (version, package identity, upgrade rows, required payload, PATH and Start menu). WinFall 0.3.20 x64 unsigned development MSI is 55,042,206 bytes, SHA-256 FF538C16160CE9648103EDF9A9AA437AEB11439CC0DC0B8D8ED7D0CDA2DADAE8.

Prior 0.3.19 and 0.3.18 artifacts remain preserved. No install, signing, GitHub upload or push was performed. Physical Drive, broad real-app and physical microphone acceptance remain open.

### 0.3.20 installation attempt

- [x] Verified existing installed 0.3.19 registry record and all 4,746 prior package-stage hashes, no extras. Captured existing settings hash before upgrade.
- [ ] Upgrade installed 0.3.20. The authorized Windows MSI invocation requested administrator elevation; Windows canceled the UAC operation before starting the installer. No install transaction/log was created. Independent QA confirmed 0.3.19 payload and settings remained byte-for-byte unchanged.
- [ ] Independent installed 0.3.20 smoke test awaits successful authorized upgrade. Development package verification remains passed; physical hardware and broader app acceptance remain open.
