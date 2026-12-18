# Windows microphone and local speech implementation

This document records the Windows voice design and its implementation status.
It distinguishes the bounded capture/model pieces that are now implemented
from the shell lifecycle and real-hardware evidence that are still pending.

## Decision

Use Windows Core Audio WASAPI for microphone capture and reuse Freefall's
existing, hash-pinned local speech engine for transcription:

```text
WPF voice opt-in
       |
       v
Rust `audio.rs`
  IMMDeviceEnumerator -> exact endpoint ID -> WASAPI shared capture
       |
       v
bounded PCM16 mono pipeline
  24 kHz for the existing brain protocol
  16 kHz for the local speech model
       |
       +--> local bundled brain -> `freefall.audio.local_speech`
       |       onnx-asr + onnxruntime + numpy, CPU only
       |
       +--> hosted/Live brain path only after the existing disclosure gate
```

The capture side should use the already pinned `windows` crate and its
`Win32_Media_Audio` APIs. The recognition side should reuse the existing
`onnx-asr`, `onnxruntime`, and `numpy` pins and model SHA-256 verification in
`src/freefall/audio/local_speech.py`. This avoids adding a second speech model
runtime to Rust and keeps model download, language selection, model limits, and
local-only behavior in one implementation.

SAPI is not the primary implementation. The current SAPI code is useful as a
capability probe, but a recognizer token count does not prove that the selected
WASAPI endpoint can be bound to the recognizer, that the desired language/model
is installed, or that the result matches Freefall's local model contract. SAPI
may be considered later as an explicitly separate Windows-system-provider
option; it must not be reported as usable local STT merely because the probe
finds a token.

## What is implemented now

The following pieces are implemented and validated; the shell lifecycle still
needs to connect them end to end.

### `clients/windows/src/audio.rs`

- Enumerates active `eCapture` endpoints through `IMMDeviceEnumerator`.
- Reads the endpoint's stable Windows device ID and friendly name.
- Marks the current console capture default.
- Validates an exact ID against a fresh enumeration with
  `select_input_device`.
- Rejects empty, missing, unavailable, and duplicate IDs.
- Revalidates the exact endpoint immediately before opening it.
- Captures shared-mode WASAPI packets with bounded polling, mandatory packet
  release, finite mono PCM16 conversion, cancellation, and hard 30-second/
  sample-count limits.
- Returns `UnsupportedPlatform` outside Windows and never creates an
  unbounded audio queue.

### `clients/windows/src/speech.rs`

- Probes the local SAPI recognizer category on Windows.
- Exposes an explicit `CapabilityProbeOnly` state when a recognizer exists.
- Defines a `LocalTranscriptionProvider` boundary and bounded error types.
- Rejects empty/invalid audio and returns `NotImplemented` for otherwise valid
  audio. It never claims to have transcribed anything.

### `clients/windows/src/live.rs`

- Defines user-visible live phases and bounded reconnect backoff.
- Includes `CaptureDeviceLost` as a reconnect reason.
- Does not open a device, capture samples, perform VAD, call a model, or send
  protocol media.

### Existing brain and protocol capabilities

- The protocol accepts client audio as little-endian PCM16, mono, 24 kHz.
- The existing local speech implementation accepts PCM16 bytes at any valid
  input rate and resamples to 16 kHz before running the selected model.
- Local models are explicitly catalogued and downloaded only after hash
  verification. The Windows Parakeet v3 catalog entry uses the pinned
  CPU-oriented MatMul-only INT8 export at revision
  `9690db3523c5d6eb71395a3dcae192dbb08da1b7`, which was verified against both
  local TTS fixtures on this AVX2/no-VNNI machine.
- The bundled Windows brain includes the hash-locked ONNX Runtime, onnx-asr,
  and NumPy runtime. Model download is a one-time local setup action; after
  verification, transcription runs from the local model directory.
- The brain already has a bounded push-to-talk audio cap and a local fallback
  path. The Windows work must preserve those limits and must not put raw audio
  in diagnostics, history, or logs.

## Capture implementation

### 1. Selection and consent

1. On settings/onboarding open, call `enumerate_input_devices` for display
   only. Listing devices must not request microphone access or open a stream.
2. Store the selected endpoint ID as non-secret settings data. Do not persist a
   friendly name as the identity; it can change and is not unique.
3. Before a voice session, re-enumerate and call `select_input_device` with the
   saved exact ID. If it is gone, show a recovery message and offer the fresh
   list/default device. Never silently switch to another microphone.
4. Require the user's voice opt-in and the same session privacy/disclosure gate
   used for audio. A Windows microphone permission grant is necessary access,
   not consent to send audio to a hosted provider.
5. If Windows blocks microphone access, surface the native error and link to
   `ms-settings:privacy-microphone`. Do not retry in a tight loop.

### 2. WASAPI worker

Add a dedicated capture worker behind a source-level abstraction. The worker
should own COM and all WASAPI interfaces; the UI and protocol tasks should only
see bounded PCM chunks and non-secret status events.

Recommended Windows sequence:

1. Initialize COM on the worker thread with `COINIT_MULTITHREADED`.
2. Create `MMDeviceEnumerator`, call `GetDevice` with the freshly validated
   endpoint ID, and verify the endpoint is active and capture-capable.
3. Activate `IAudioClient` and call `GetMixFormat`.
4. Initialize shared-mode capture with an event-driven buffer. Use
   `IAudioClient::SetEventHandle`, start the client, and drain
   `IAudioCaptureClient::GetNextPacketSize` / `GetBuffer` until each packet is
   released.
5. Treat `AUDCLNT_BUFFERFLAGS_SILENT` as bounded zero samples. Treat device
   invalidation, service restart, and stopped streams as `CaptureDeviceLost`,
   stop the worker, release all COM objects, and let the coordinator decide
   whether a user-visible reconnect is safe.
6. Never use a loopback endpoint for microphone input. The endpoint data flow
   must be `eCapture` and the selected ID must remain the binding throughout
   the session.

The worker must enforce a bounded channel and a maximum retained utterance.
When the consumer is stopped, the channel is closed, the capture client is
stopped, and all pending packets are released before the worker exits. No
unbounded queue or background capture may survive Stop-now, window close, brain
failure, or device removal.

### 3. Format conversion

WASAPI shared mode reports the device mix format, which may be float or PCM,
mono or multichannel, and commonly 44.1 or 48 kHz. The converter must:

- accept only documented PCM/IEEE-float `WAVEFORMATEX`/
  `WAVEFORMATEXTENSIBLE` layouts;
- convert each packet to finite signed PCM16 with explicit clipping;
- downmix channels deterministically (arithmetic mean with saturation);
- preserve packet order and never reinterpret bytes based on a friendly name;
- resample to 24 kHz mono for the existing protocol/live path and to 16 kHz
  mono for local inference;
- carry fractional resampler state across chunks, so a 30 ms boundary does not
  create clicks or drift; and
- reject malformed sizes, unsupported formats, and odd PCM16 byte counts.

The 24 kHz PCM16 stream is the wire-compatible form already expected by the
brain. The local model's 16 kHz input should be derived from the same bounded
utterance buffer, or the local brain may perform the existing 24-to-16 kHz
conversion. There must be one documented owner of resampling for each path;
double resampling is not acceptable.

## Local transcription integration

The preferred integration is brain-side local inference, because the bundled
brain already owns the model lifecycle:

1. The Windows shell exposes local speech as a separate provider choice and
   shows the selected model's ready/missing/error state.
2. The brain is started with a local STT spec such as `parakeet:v3` only after
   the model is installed and its files have passed the existing SHA-256 checks.
3. Rust sends audio only over the loopback brain connection. The local model
   runs in the bundled Python process with CPU execution and no hosted STT
   request.
4. `session.created` must identify the provider as local (`voice_local: true`)
   before the UI labels the session local. A local planner does not make a
   hosted STT provider local.
5. On `input.audio.end`, the brain transcribes the bounded PCM buffer and the
   existing spoken-text path submits the result. Empty/silence and model
   failures remain explicit outcomes; they must not produce invented text.
6. If the user chooses hosted STT or Live, the existing hosted-service
   disclosure must precede the first audio packet. If that disclosure is
   denied, send no audio and transition to a safe stopped/paused state.

The Rust `LocalTranscriptionProvider` remains a useful seam for a later
client-side fallback, but it should not be marked `Available` until a real
adapter exists. If a client-side adapter is required for a future failure
fallback, it should call a narrow local helper/IPC boundary that loads the same
verified model catalog; it must not duplicate model files or silently invoke a
cloud endpoint. The current SAPI probe must continue to report
`CapabilityProbeOnly` until that adapter is genuinely implemented.

The Windows MSI build must make an explicit packaging decision before enabling
the local choice: either include the pinned local-STT runtime in the bundled
brain, or report that local models are unavailable and provide a documented,
offline installation path. The shell must never claim local STT readiness just
because SAPI is installed.

## State, privacy, and failure rules

The coordinator should expose these states separately:

| State | Meaning | Audio allowed? |
| --- | --- | --- |
| `NoSelection` | No exact endpoint selected | No |
| `NeedsPermission` | Windows access has not been granted or was denied | No |
| `Ready` | Fresh endpoint validation and provider/model checks passed | No, until start |
| `Listening` | Capture worker is running | Only through the consented path |
| `Transcribing` | Capture has ended; local model is processing bounded PCM | Local buffer only for local provider |
| `DeviceLost` | WASAPI endpoint disappeared or stream failed | No; reconnect requires revalidation |
| `Stopped` | User stop, privacy denial, timeout, or terminal error | No |

Required invariants:

- Dry-run, Guide, and Drive-disabled modes never start microphone capture.
- Stop-now and physical Esc-twice stop the worker and clear retained audio.
- A change of endpoint, provider, model, or privacy decision starts a new
  session; it does not mutate a live stream in place.
- Audio is retained only for the bounded utterance and is zeroized/dropped on
  completion, denial, cancellation, or error where practical for the chosen
  buffer type.
- Logs and diagnostics contain device name/ID only when needed for recovery;
  they never contain PCM, transcripts from secure fields, credentials, or raw
  hosted request bodies.
- A local model failure is reported as a failure. No fallback may substitute a
  fake transcript or a different provider without an explicit, disclosed
  policy.

## Test and acceptance plan

### Read-only and deterministic tests

- Exact endpoint selection: blank, stale, duplicate, unplugged, and friendly
  name changes.
- Format conversion: 16/24/44.1/48 kHz, PCM16/float32, mono/stereo, silent
  flags, clipping, odd buffers, and packet-boundary continuity.
- Bounded buffering: 120-second maximum, backpressure, cancellation, and no
  worker after Stop-now.
- Privacy: no packet before consent; denied consent produces no audio; local
  provider never calls a network client; diagnostics contain no PCM.
- Local model: missing runtime, missing model, bad hash, empty speech, and a
  real known WAV fixture with an asserted transcript. The fixture test must use
  a real model/runtime or be ignored; it must never use a fake STT result.
- Reconnect: endpoint removal and WASAPI restart produce `DeviceLost`, then a
  fresh enumeration is required before recovery.

### Real Windows acceptance

On a dedicated interactive desktop, record evidence for:

- default and non-default microphones, including a 44.1 kHz device next to a
  48 kHz device;
- Windows microphone privacy denial and recovery through Settings;
- unplug/replug or disable/enable of the selected endpoint;
- local transcription with a verified downloaded model and no network route;
- hosted disclosure ordering, if hosted voice is enabled;
- Stop button and Esc twice while capture is active;
- shell close, brain crash, UAC/elevated-window transition, and sleep/resume;
- no audio in logs, history, MSI diagnostics, or screenshot evidence.

Drive must remain disabled until these audio gates and the independent Drive
real-device gates have passed. A passing deterministic test is supporting
evidence, not a substitute for this interactive run.

## Explicit remaining work

The following remain open in the current tree:

1. A shell-to-capture lifecycle with permission, consent, Stop-now, and device
   loss handling.
2. Wiring captured audio to the local-only brain/STT configuration.
3. A real local transcription implementation behind the Rust provider seam, if
   client-side fallback remains a product requirement.
4. Real microphone acceptance evidence, including privacy denial and device
   loss recovery on this machine.

The deterministic capture/model checks and Windows packaging/runtime readiness
checks are complete. The remaining shell wiring and real-device evidence are
why the Windows microphone/local speech checklist item remains open.

