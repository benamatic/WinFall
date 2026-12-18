<h1 align="center">WinFall</h1>

<p align="center"><strong>Voice-controlled desktop automation for Windows.</strong></p>

<p align="center">
  <img alt="Windows x64" src="https://img.shields.io/badge/Windows-x64-0078D4?logo=windows&logoColor=white">
  <img alt="Development release 0.3.18" src="https://img.shields.io/badge/development-0.3.18-blue">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-green"></a>
</p>

<p align="center">
  <a href="#install">Install</a> · <a href="#how-it-works">How it works</a> · <a href="#features">Features</a> · <a href="#current-workflows">Workflows</a> · <a href="#performance-and-verification">Performance</a> · <a href="#roadmap">Roadmap</a>
</p>

WinFall is an MIT-licensed Windows desktop assistant that understands spoken and typed requests, observes an approved screen or application, and plans and executes scoped actions. Its native WPF companion uses a Rust Windows capture and input client and a shared Python planning brain derived from [Freefall](https://github.com/walidboulanouar/freefall).

WinFall is being developed with a focus on responsive voice interaction, safe background operation, explicit user control and measurable latency. The current development candidate is **0.3.18**. It is suitable for testing against disposable applications. Windows-wide Drive and several hardware and application compatibility cases still require real-device acceptance.

<p align="center">
  <img src="assets/winfall-compact-drive-preview.png" alt="WinFall compact companion preview showing entire-desktop Drive and its separate consent checkbox" width="344">
  <br><sub>Actual 0.3.17 compact-layout preview on Windows.</sub>
</p>

## Install

### Windows development installer

The Windows x64 release manifest declares a minimum Windows build of 17763. Real-device testing targets Windows 10 version 1903 or later and Windows 11. The current shell uses the .NET 8 Windows Desktop Runtime. Hardware and application compatibility are still being validated.

- **[0.3.18 development draft](https://github.com/benamatic/WinFall/releases/tag/untagged-11d2b6a6f45a50e8cf7c)** — installer and SHA-256 checksum, available to authorized repository maintainers.
- **[Releases](https://github.com/benamatic/WinFall/releases)** — Windows release assets when published.
- **[Windows user guide](docs/windows-user-guide.md)** — setup, modes, consent, voice, and troubleshooting.

The development MSI is unsigned. The package includes the native client, WPF shell, bundled Python brain and local speech runtime. The installer requires administrator approval for installation; WinFall runs as a normal user.

### First run

1. Open **WinFall** from the Windows Start menu.
2. In **Settings**, select the planner provider, model and microphone. For ChatGPT, check the signed-in Codex CLI; for Ollama, start the local server and refresh installed models.
3. In **Task**, select **Dry-run**, optionally specify a harmless private app target, and enter a request such as `Describe the selected window.`
4. Review and accept the session disclosure. Select **Run**.
5. When you are comfortable with the result, choose Guide, Background or the appropriate Drive mode and grant the required scope-specific consent.

Use **Mute** to disable listening and **Stop** to cancel current work. The tray icon provides access to the companion and an Exit action.

## How it works

WinFall maintains a persistent session between its Windows client and local brain. The planner receives current approved image/text context. Every accepted command flows through the safety and action-pacing checks before the native executor can act. Acknowledgements and fresh observations inform subsequent decisions.

```mermaid
flowchart LR
    S[Windows screen or approved app] --> C[Native capture<br/>privacy checks, downscale, timestamp]
    C --> P[Persistent local brain<br/>bounded frame context]
    M[Microphone or typed request] --> V[Local speech recognition<br/>partial and final text]
    V --> P
    P --> D[Local decisions<br/>intent, risk, stale-context checks]
    P --> L[Selected planner<br/>ordered command lines]
    D --> G[Safety gate<br/>rules, confirmation, scope]
    L --> G
    G --> A[Action pacing<br/>Normal or Fast]
    A --> E[Native Windows executor<br/>UI Automation, mouse, keyboard]
    E --> S
    E --> F[Native acknowledgements<br/>action journal and activity review]
    F --> P
    U[User<br/>Stop, correction, takeover] -.-> G
    U -.-> E
```

The current capture path sends timestamped, downscaled snapshots to the local brain. The ChatGPT plan integration submits selected current screenshots and text through a restricted command tool. Commands are dispatched individually after a complete tool submission. Unchanged-image-only frame delivery and finer-grained planner streaming are development goals.

## Features

| Feature | Current status |
| --- | --- |
| Native Windows companion | Resizable WPF window, tray integration, persistent session, task controls, status, settings and history. |
| Continuous voice | On-device Parakeet recognition, speech-onset screen capture, partial transcripts and optional local spoken replies. |
| Optional hold-to-talk | Configurable global shortcut action, press/release/cancel handling. Hardware and acoustic acceptance is still open. |
| Corrections while running | Accepted spoken or typed corrections can cancel an older action generation and steer the current session. |
| Early actions | Bounded model-generated private Background scroll and private Guide marks during stable speech clauses. Broader early-effect coverage is in development. |
| Native execution | Target-specific Windows UI Automation and native mouse/keyboard operations, subject to mode and safety rules. |
| Multiple operating modes | Dry-run, Guide, private/screen-wide Background, Private Drive and explicitly consented entire-desktop Drive. |
| Action speed | Normal defaults to up to 60 native action admissions per minute. Fast allows up to 120 with explicit selection and a new consented session. |
| Text undo | Verified multi-step private native text replacement undo, bounded to eight steps, with independent-edit rejection and Stop invalidation. |
| Activity review | Up to 256 recent session events, action acknowledgement, capture timing/holds, task and safety events. |
| Context and memory | Optional standing preferences and recent task memory, with controls to clear remembered data. |
| Model choice | ChatGPT subscription planner via the signed-in Codex CLI; local Ollama model discovery and compatible provider configuration. |
| MCP bridge | Bundled local bridge for trusted clients using the same brain and safety gates. Synthetic task lifecycle and observation have been tested. |

### Operating modes

| Mode | Scope and behavior |
| --- | --- |
| **Dry-run** | Plans and reports actions without posting input. |
| **Guide** | Provides explanation or visual guidance and annotations. |
| **Background** | Acts through supported native paths, with a selected private app or separate screen-wide consent. |
| **Drive (private app)** | Allows pointer and keyboard interaction in a specified private app after explicit consent. |
| **Drive (entire desktop)** | Allows global pointer and keyboard interaction in eligible apps across the approved desktop, with separate consent. Full physical acceptance is pending. |

## Current workflows

### 1. Typed or spoken task

```text
Choose provider and model -> Choose mode and scope -> Review disclosure
                         -> Type or speak a task -> Current screen context + planning
                         -> Safety check -> Action admission -> Native action
                         -> Acknowledgement and fresh context -> Result or next step
```

For example, select a disposable Notepad window in private Background mode and request an edit to synthetic text. For a non-interactive walkthrough, use Guide or Dry-run.

### 2. Voice interaction and correction

With listening enabled, speech onset triggers a fresh approved capture. Local speech recognition emits partial transcripts and the final utterance. Stable, eligible requests can begin limited early planning, and another utterance or an explicit correction can supersede pending work. The client rejects stale action context and continues with the current task generation.

To use hold-to-talk, choose **Settings > Global shortcut**, select a chord and **Hold to talk**. Hold the chord while speaking and release it to submit. The default remains always-on listening. Physical microphone, echo and shortcut acceptance is still in progress.

### 3. Review and control

- Use **Task** for the current request, **Tasks** for task management, and **Status** for active connection and diagnostics.
- Open **History > Review recorded activity** to inspect recent command acknowledgements, capture timings, task transitions and safety events. This is session-local review and has no controls for re-executing input.
- In **Settings > Action speed**, start with **Normal (up to 60/min)**. Choose **Fast (up to 120/min)** explicitly when additional execution speed is desired. The rate takes effect after a new session disclosure and reconnect.
- Use **Stop** to cancel work and release held input. Drive also implements interruption by user input and Esc twice. The physical cross-monitor takeover and Esc path still needs full acceptance testing.

### 4. Fresh observation and recovery

After each approved capture and native acknowledgement, the persistent brain receives fresh context to decide the next step. Window identity, frame mapping and security boundaries are checked again before input. A missing or ambiguous target, stale context or unresolved privacy scan can hold capture or refuse an action. Recheck the current scope or stop when a hold persists.

## Models and local speech

| Provider choice | Configuration and status |
| --- | --- |
| **Use my ChatGPT plan** | A supported, signed-in Codex CLI is required. The current configured planner default is GPT-6 Luna with Low reasoning. The CLI runs with a restricted command tool, and access depends on the user's account and installed CLI. |
| **Ollama (local)** | WinFall discovers installed models from the local Ollama service. Choose a model and validate the session. Model-specific performance and visual planning quality vary. |
| **Other hosted provider** | The shared brain includes other provider adapters and the Windows shell exposes provider configuration. Windows-specific end-to-end validation varies by adapter. |

Local speech recognition uses Parakeet. Windows system voice can speak replies locally when enabled. With the current default ChatGPT integration, speech becomes text on the device before the planner receives approved context. Native continuous hosted audio/video transport is not part of this planner integration. Additional fast semantic decision models and optional realtime providers remain separate work.

## Performance and verification

The 0.3.18 development candidate has the following measured results. These measurements used local disposable Windows fixtures or deterministic mocks, so model service latency and real application performance can vary.

| Metric | Verified result |
| --- | --- |
| Local private capture | 50 approved frames in 10 seconds; median capture and metadata/AX scan improved from 60 ms to 54 ms. |
| Active input/Stop polling | Interval reduced from 30 ms to 10 ms. |
| Normal action rate | 1,001.4 and 1,018.5 ms between actual private fixture wheel callbacks. |
| Fast action rate | 510.3 and 510.9 ms between actual private fixture wheel callbacks. |
| WPF voice transport | 24 PCM-sized messages delivered in 270.3 ms without pumping the UI dispatcher. The old path was unfinished after 1,076.5 ms with the dispatcher blocked. |
| Local transcript fallback | Grace reduced from 1,000 ms to 250 ms. |
| Planner preparation | Reused a warmed provider to avoid redundant local CLI discovery. In a mock with an injected 200 ms discovery delay, request-to-reply median was 0.17 ms prepared versus 200.66 ms fresh. |

The screenshot measurement is local observation throughput. A screenshot does not represent a hosted model request or a native action. Normal and Fast are action-rate limits rather than guarantees of achieved throughput.

**0.3.18 regression evidence:** 292 Rust tests passed, 285 Python tests passed, and 203 hidden WPF assertions passed. Two Rust manual-hardware tests and 37 Python platform/optional tests were skipped or ignored. The WPF Release build completed with no warnings or errors. Both independent MSI preflight checks passed; the 115 packaged Python source files and 4,613 dependency/runtime files were verified against the frozen build.

**0.3.19 development candidate:** Independent source and package validation recorded 324 Rust harness-reported passes (three explicitly ignored manual markers), four opt-in actual private native fixture passes, and 223 hidden WPF assertions. The final affected voice regression passed 235 tests with 12 documented skips. The broader upstream Python collection before the final intent correction had 4,967 passes, 117 skips, and 62 failures: 59 reproduced on the 0.3.18-source baseline, and three passed isolated retests on both source versions. The unsigned MSI passed two read-only preflights. Physical Drive, wider app compatibility and microphone/acoustic acceptance remain open.

**Subsequent local source remediation:** the complete Python suite passed with 5,038 passes, 117 existing skips, and zero failures in 10 minutes 44 seconds using the pinned Python 3.13 environment. The suite includes the original adversarial regex timing guard and all five installer shell cases. The 0.3.20 unsigned development MSI includes those fixes and the custom skydiving robot installer artwork. Independent read-only preflight, 4,746 staged file hashes, 115 byte-identical Python source files, 4,613 unchanged dependency/runtime hashes, and the exact embedded installer bitmap all passed verification. The prior 0.3.19 MSI remains preserved.

See the [Windows port checklist](docs/windows-port-checklist.md) and [real-device acceptance plan](docs/windows-real-device-test-plan.md) for detailed results and remaining acceptance cases.

## Use it from other agents (MCP)

The bundled `winfall-mcp.cmd` launcher runs the shared Freefall MCP bridge against the local brain. The bridge exposes observation, task lifecycle, command handling and decision tools subject to the brain's scope and safety controls. Local synthetic observation and task lifecycle have been verified. Wider MCP workflows and hosted-provider combinations remain in development.

For the available options, open a PowerShell in the installation's `bin` directory and run:

```powershell
.\winfall-mcp.cmd --help
```

See the [Windows shell API](docs/windows-shell-api.md) for the client and event contract. MCP clients with access to the brain can receive approved context; grant access only to trusted local clients.

## Command grammar

The shared planner uses ordered command lines. The native Windows executor validates scope, identity and safety before acting.

| Example | Meaning |
| --- | --- |
| `click 272 85` | Click a point in the approved screenshot. |
| `type "hello"` | Type text in an eligible target. |
| `press return` | Send a key press, subject to risk rules. |
| `scroll 180 80 0 120` | Scroll at a screenshot coordinate. |
| `drag 100 100 200 200` | Drag between validated points in an eligible target. |
| `press #2` | Invoke a currently resolved accessible element by number. |
| `say "Done"` | Provide a reply. |
| `done "Task completed"` | Report task completion. |

Coordinates are relative to the approved screenshot. A mode may prohibit a command, the native Windows client may refuse an unsupported or stale target, and risky actions may require explicit confirmation. Application launching is currently limited to verified eligible app paths.

## What leaves your computer

| Information | Current default behavior |
| --- | --- |
| Microphone audio | Local capture and transcription by Parakeet. |
| Screen images and accessibility context | Approved scope is captured and protected by native privacy checks. Selected image/text context is supplied to the configured planner when needed. |
| Hosted planner context | The accepted request, bounded screenshots and relevant context may be sent to the selected provider. The ChatGPT route uses the signed-in Codex CLI. |
| Memory | Optional standing preferences and remembered recent tasks may be included when Memory is enabled. |
| Activity review | Local, bounded event summaries and relative timing. Raw screenshots and action arguments are excluded from the review. |

Private app scope limits capture to the target's windows. The screen-wide modes require separate consent. Secure/password fields are excluded or cause capture to be held when the scan cannot be completed safely. Review the provider and capability disclosure before starting. Local Ollama is available when a supported on-device model is desired.

## Safety and limitations

WinFall has several layers of control:

- **Explicit scopes.** Background and Drive have separate permissions for screen-wide operation. Private Drive and entire-desktop Drive require their own consent.
- **Safety decisions.** The brain applies command rules, risk classification and confirmation for eligible high-risk actions. The Windows executor also enforces its native mode and target checks.
- **User input takes precedence.** Stop cancels pending work and releases held input. Drive hooks support physical user input interruption and Esc twice, with hardware acceptance still in progress.
- **Current context and undo.** Stale context and changed target identities are refused. Verified native private text edits support a limited exact undo chain.
- **Security boundaries.** Elevated, inaccessible, stale and ambiguous targets may be refused. Secure-field scanning can hold capture.

**Known limitations:** Full physical Desktop Drive across two monitors has not passed acceptance. In the latest isolated test, the secure-field scan exceeded its bounds and capture was held before global input. Real browser, Office, Electron, Store apps and console coverage remains incomplete. Physical microphone/echo/device switching, broad mixed-DPI transitions, production signing and clean install/uninstall/rollback testing remain to be completed.

Report potential security issues privately to the repository maintainers. See the inherited [shared-code security guidance](SECURITY.md) and the [Windows Drive acceptance notes](docs/windows-drive-acceptance.md) for platform-specific context.

## Build from source

The source checkout has three primary components:

| Directory | Component |
| --- | --- |
| `clients/windows-shell/` | WPF Windows companion and local voice/controller integration. |
| `clients/windows/`, `clients/core/`, `clients/protocol/` | Native Rust client, capture, input, safety, session and wire protocol. |
| `src/freefall/` | Shared Python brain, speech, planner, decisions, safety and MCP. |

Prerequisites for the Windows build include the .NET 8 SDK, the repository's pinned Rust toolchain, and Python 3.13 for the MSI build. From the repository root:

```powershell
dotnet build clients/windows-shell/WinFall.WindowsShell.csproj -c Release
cargo test --locked --manifest-path clients/Cargo.toml -p freefall-client-core -p freefall-protocol -p freefall-windows --lib
$python = py -3.13 -c "import sys; print(sys.executable)"
.\clients\windows\packaging\build-msi.ps1 -HostPython $python -Version 0.3.18
```

The MSI is generated under `clients/windows/packaging/out/`. To preflight the package without installing it:

```powershell
.\clients\windows\packaging\check-msi.ps1 -Msi .\clients\windows\packaging\out\WinFall-0.3.18-x64.msi -Action Preflight
```

The Windows development MSI version is independent of the shared upstream Freefall source version. See the [Windows shell README](clients/windows-shell/README.md), [Windows port checklist](docs/windows-port-checklist.md) and [Desktop Drive acceptance](docs/windows-drive-acceptance.md) for development context and fixture testing.

## FAQ

**Do I need an API key?** An authorized ChatGPT plan using the supported, signed-in Codex CLI or a compatible local Ollama setup can use the corresponding planner route without a separate model API key. Other hosted providers may require their own credentials.

**Does WinFall move my mouse?** Drive modes explicitly permit pointer and keyboard interaction. Private Background is intended for supported native actions while keeping the pointer under the user's control. Dry-run and Guide post no acting input.

**Can I interrupt it while it works?** Use Stop or a correction. Drive includes user input and double-Esc interruption paths. Physical hardware acceptance is still pending.

**Why might WinFall stop or hold an action?** The safety gate, capture privacy check, expired frame, ambiguous app, changed target, unsupported control or Windows integrity boundary can refuse or hold work. Review Status and the activity timeline.

**Does the configured speed increase model usage?** The Normal and Fast settings govern native action admission. The current default planner route uses the existing subscription integration and no additional hosted worker fan-out. Local screen observations and native actions are measured separately.

## Roadmap

| Priority | Work underway or planned |
| --- | --- |
| P0 | Physical desktop-wide Drive remains open. Secure-field scan optimization passed private native redaction; isolated multi-monitor takeover and Esc acceptance are pending. |
| P0 | Changed-image-only delivery completed in development source. Negotiated reuse retains fresh timestamps, sequence and metadata, and passed independent native change/recovery tests. |
| P0 | More informative local Windows decisions implemented. Exact native operation-time readback and stale-plan checks passed independent regression; generic or current-state completion remains unverified without evidence. |
| P0 | Local voice latency and reliability improvements independently verified using generated speech and a scripted planner (983 ms to command admission); physical and hosted timing remain unmeasured. |
| P1 | Real app compatibility remains open. Disposable two-app routing and native text insertion passed; browser readback requires isolated retest, Office unavailable, and Electron/Store/console matrix pending. |
| P1 | Wider private native checkbox undo independently verified. Richer companion and activity review independently verified with 223 hidden assertions. |
| P1 | Physical hold-to-talk, microphone device transitions and acoustic echo reliability remain open; bounded stream and interruption/hold controls implemented and source-tested. |
| P2 | Signed production installer, secure updates and disposable clean-install/rollback acceptance. |

Additional realtime integrations and separate model experiments will be evaluated as optional capabilities. The default action-rate policy and user consent boundaries remain part of the design.

## Contributing

Changes should include clear reproduction steps, focused source tests and disposable-fixture evidence for native action changes. Real-device acceptance should distinguish successful app readback from command admission or acknowledgement. Preserve the safety, privacy and owner-proof boundaries, and use explicit consent for any opted-in physical tests.

- [Shared project contribution guidelines](CONTRIBUTING.md)
- [Windows development and acceptance checklist](docs/windows-port-checklist.md)
- [Windows real-device test plan](docs/windows-real-device-test-plan.md)
- [Desktop Drive acceptance](docs/windows-drive-acceptance.md)

## License and attribution

WinFall is derived from [Freefall](https://github.com/walidboulanouar/freefall), by the Freefall contributors. The upstream project is preserved in the repository history, with its copyright and MIT license. WinFall's Windows-specific companion, native integration and acceptance work build on that shared foundation.

[MIT License](LICENSE).
