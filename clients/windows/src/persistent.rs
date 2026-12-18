//! Long-lived Windows shell session. The existing core owns every capture,
//! command, consent and input decision; stdin only submits requests.

use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use freefall_client_core::backend::Backends;
use freefall_client_core::protocol::{BrainEvent, SessionCreated};
use freefall_client_core::runner::{self, Args, RunHooks};
use serde_json::Value;

use crate::events::{ConnectionEvent, ConnectionState, DiagnosticEvent, Event, EventEnvelope, LifecycleEvent, LifecycleState};

#[derive(Debug, PartialEq)]
enum Request {
    Text { text: String, spoken: bool },
    Memory(String),
    Confirm { id: String, approved: bool },
    TaskAction { kind: &'static str, id: i64 },
    AudioStart,
    Audio(Vec<u8>),
    AudioEnd,
    Stop,
    Exit,
    Invalid,
}

const MAX_AUDIO_CHUNK: usize = 24_000;
const MAX_UTTERANCE_BYTES: usize = 24_000 * 2 * 120;
const MAX_INPUT_LINE: usize = 96 * 1024;

fn parse_request(line: &str) -> Request {
    let Ok(value) = serde_json::from_str::<Value>(line) else { return Request::Invalid };
    match value["type"].as_str() {
        Some("text") => match value["text"].as_str().map(str::trim) {
            Some(text) if !text.is_empty() && text.len() <= 64 * 1024 => {
                let spoken = match value.get("spoken") {
                    None => false,
                    Some(value) => match value.as_bool() { Some(spoken) => spoken, None => return Request::Invalid },
                };
                Request::Text { text: text.to_owned(), spoken }
            }
            _ => Request::Invalid,
        },
        Some("stop") => Request::Stop,
        Some("exit") => Request::Exit,
        Some("memory") => match value["text"].as_str() {
            Some(text) if text.chars().count() <= 2000 => Request::Memory(text.to_owned()),
            _ => Request::Invalid,
        },
        Some("confirm") => match (value["confirm_id"].as_str(), value["approved"].as_bool()) {
            (Some(id), Some(approved)) if !id.is_empty() && id.len() <= 256 => Request::Confirm { id: id.to_owned(), approved },
            _ => Request::Invalid,
        },
        Some(kind @ ("task_activate" | "task_dismiss" | "task_finish")) => {
            let id = value["task_id"].as_i64().or_else(|| value["task_id"].as_str()?.parse().ok());
            let kind = match kind { "task_activate" => "task.activate", "task_dismiss" => "task.dismiss", _ => "task.finish" };
            match id { Some(id) if id > 0 => Request::TaskAction { kind, id }, _ => Request::Invalid }
        },
        Some("audio_start") => Request::AudioStart,
        Some("audio_end") => Request::AudioEnd,
        Some("audio") => {
            let Some(encoded) = value["pcm"].as_str() else { return Request::Invalid };
            if encoded.len() > MAX_AUDIO_CHUNK.div_ceil(3) * 4 { return Request::Invalid; }
            match data_encoding::BASE64.decode(encoded.as_bytes()) {
                Ok(pcm) if !pcm.is_empty() && pcm.len() <= MAX_AUDIO_CHUNK && pcm.len() % 2 == 0 => Request::Audio(pcm),
                _ => Request::Invalid,
            }
        }
        _ => Request::Invalid,
    }
}

// A desktop Stop must interrupt native paced typing or capture even while
// the main pump is still handling the preceding command. The actual stop,
// release and server acknowledgment remain on the client thread.
static SHELL_INTERRUPTS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn shell_interrupt_pending() -> bool {
    SHELL_INTERRUPTS.load(Ordering::Acquire) > 0
}

fn complete_shell_interrupt() {
    let _ = SHELL_INTERRUPTS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |pending| pending.checked_sub(1));
}

fn requests() -> Receiver<Request> {
    let (tx, rx) = mpsc::sync_channel(64);
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut line = String::new();
            let Ok(n) = (&mut input).take((MAX_INPUT_LINE + 1) as u64).read_line(&mut line) else { break };
            if n == 0 { break; }
            let request = if n > MAX_INPUT_LINE {
                if !line.ends_with('\n') && input.skip_until(b'\n').is_err() { break; }
                Request::Invalid
            } else {
                parse_request(&line)
            };
            if matches!(request, Request::Stop | Request::Exit) {
                SHELL_INTERRUPTS.fetch_add(1, Ordering::Release);
            }
            if tx.send(request).is_err() { return; }
        }
        // EOF also means the shell has gone away.
        SHELL_INTERRUPTS.fetch_add(1, Ordering::Release);
    });
    rx
}

struct Output<F> {
    seq: u64,
    write: F,
}

fn shell_command_outcome(observed: Option<&Value>) -> &'static str {
    // Only predefined outcome classes reach the shell. Observed plans and
    // element details can contain private text and must never be logged.
    match observed.and_then(|v| v.get("via")).and_then(Value::as_str) {
        Some("dry-run") => "simulation",
        Some("ax-value" | "ax-undo" | "ax-undo-toggle") => "readback",
        Some("ax-select-all") => "selection",
        Some("overlay" | "noop") => "non-input",
        _ => "acknowledgement",
    }
}

impl<F: FnMut(String)> Output<F> {
    fn emit(&mut self, event: Event) {
        self.seq += 1;
        (self.write)(EventEnvelope::new(self.seq, event).encode_line());
    }
    fn lifecycle(&mut self, state: LifecycleState, detail: &str) {
        self.emit(Event::Lifecycle(LifecycleEvent { state, detail: Some(detail.to_owned()) }));
    }
    fn diagnostic(&mut self, code: &str, message: &str) {
        self.emit(Event::Diagnostic(DiagnosticEvent { code: code.to_owned(), message: message.to_owned() }));
    }
    fn brain(&mut self, event: &BrainEvent) {
        for envelope in EventEnvelope::from_brain_event(self.seq + 1, event) {
            self.seq = envelope.sequence;
            (self.write)(envelope.encode_line());
        }
    }
    fn companion(&mut self, event: Value) {
        if event["type"] == "companion" {
            self.emit(Event::Companion(event));
        } else if let (Some(id), Some(approved)) = (event["confirm_id"].as_str(), event["approved"].as_bool()) {
            self.emit(Event::Safety(crate::events::SafetyEvent::ConfirmationResolved { confirm_id: id.to_owned(), approved }));
        }
    }
}

struct Task {
    id: Option<Value>,
    start: Instant,
    failure: Option<String>,
    from_audio: bool,
}

struct Recording {
    start: Instant,
    bytes: usize,
}

pub fn run(a: &Args, backends: Backends, hooks: RunHooks) -> Result<(), String> {
    let mut output = Output { seq: 0, write: |line: String| {
        print!("{line}");
        let _ = io::stdout().flush();
    }};
    output.lifecycle(LifecycleState::Starting, "connecting");
    let result = run_loop(a, backends, hooks, requests(), &mut output);
    if let Err(error) = &result {
        output.diagnostic("session", error);
        output.lifecycle(LifecycleState::Failed, "session closed");
    }
    output.emit(Event::Connection(ConnectionEvent { state: ConnectionState::Disconnected, session: None }));
    result
}

fn local_pcm_allowed(a: &Args, created: &SessionCreated, verified: bool) -> bool {
    runner::chatgpt_plan_verified(a, created, verified)
        || (verified
            && a.expected_provider.as_deref().is_some_and(|spec| spec.starts_with("ollama:"))
            && created.provider == a.expected_provider
            && created.provider_local == Some(true)
            && created.decider.as_deref() == Some("local")
            && created.voice_local == Some(true)
            && created.stt.as_deref().is_some_and(|spec| spec.starts_with("parakeet:"))
            && freefall_client_core::disclosure::brain_recipient(&a.brain).is_none())
}

// Capture after the command pump. While listening/acting, use more recent
// context, but leave proportionate time for audio and stop processing when a
// provider or WGC is slow. A privacy hold retries at the ordinary idle rate.
struct CaptureCadence {
    finished: Option<Instant>,
    duration: Duration,
    held: bool,
    last_report: Option<Instant>,
}

impl CaptureCadence {
    fn new() -> Self {
        Self { finished: None, duration: Duration::ZERO, held: false, last_report: None }
    }

    fn delay(&self, now: Instant, active: bool) -> Duration {
        // Target 5 approved captures/second while active, measured from the
        // beginning of one scan to the beginning of the next. A slow scan
        // gets proportional recovery time to keep the input pump responsive.
        let interval = if active && !self.held {
            Duration::from_millis(200).saturating_sub(self.duration)
        } else {
            Duration::from_millis(500)
        };
        let recovery = self.duration.min(Duration::from_secs(1));
        self.finished.map_or(Duration::ZERO, |finished| {
            interval.max(recovery).saturating_sub(now.saturating_duration_since(finished))
        })
    }

    fn due(&self, now: Instant, active: bool) -> bool {
        self.delay(now, active).is_zero()
    }

    fn completed(&mut self, started: Instant, finished: Instant, captured: bool) -> bool {
        let changed = self.held == captured;
        self.finished = Some(finished);
        self.duration = finished.saturating_duration_since(started);
        self.held = !captured;
        if changed || self.last_report.is_none_or(|last| finished.saturating_duration_since(last) >= Duration::from_secs(2)) {
            self.last_report = Some(finished);
            true
        } else { false }
    }
}

// Capture at the accepted speech boundary, ahead of the first PCM chunk.
// A held frame is reported promptly and never replaces it with other scope.
fn capture_audio_onset<T: freefall_client_core::transport::Transport>(
    client: &mut freefall_client_core::Client<T>,
    cadence: &mut CaptureCadence,
    output: &mut Output<impl FnMut(String)>,
) -> Result<bool, String> {
    let started = Instant::now();
    let captured = client.capture_once()?;
    client.publish_held_state(!captured)?;
    let finished = Instant::now();
    cadence.completed(started, finished, captured);
    output.diagnostic("audio_onset_frame", &format!("frame={} duration_ms={}", captured, finished.duration_since(started).as_millis()));
    Ok(captured)
}

fn run_loop(a: &Args, backends: Backends, hooks: RunHooks, requests: Receiver<Request>, output: &mut Output<impl FnMut(String)>) -> Result<(), String> {
    let (mut client, created, mut consent, verified) = runner::open_client(crate::CLIENT_NAME, a, backends, hooks)?;
    if !a.fake && !verified {
        return Err("persistent session requires the brain owned by WinFall".into());
    }
    // The consent gate below precedes every microphone request. Only the
    // owner-proved local brain may receive PCM, including when its planner
    // is ChatGPT (the transcript and approved screen data may leave it).
    let audio_allowed = local_pcm_allowed(a, &created, verified);
    let steering_allowed = runner::chatgpt_plan_verified(a, &created, verified);
    runner::accept_recipients(a, &created, &mut consent, |line| output.diagnostic("consent", &line))?;
    client.enable_companion();
    output.emit(Event::Connection(ConnectionEvent { state: ConnectionState::Connected, session: Some(created.session.clone()) }));
    output.brain(&BrainEvent::SessionCreated(created));
    output.lifecycle(LifecycleState::Running, "ready");

    let mut task: Option<Task> = None;
    let mut stop: Option<(Instant, bool)> = None; // second field: task timed out
    let mut stopped_acknowledged = false;
    let mut terminal: Option<(Instant, LifecycleState, String)> = None;
    let mut cadence = CaptureCadence::new();
    let mut completed_ids: Vec<Value> = Vec::new();
    let mut known_tasks = std::collections::HashMap::<i64, String>::new();
    let mut recording: Option<Recording> = None;
    let mut transcribing: Option<Instant> = None;
    let mut steering = false;
    let mut steering_since = None;
    let mut early_audio_task = false;

    loop {
        client.poll_user()?;
        let request = requests.try_recv();
        if matches!(&request, Ok(Request::Stop | Request::Exit)) {
            complete_shell_interrupt();
        }
        let received = request.is_ok();
        match request {
            Ok(Request::Exit) | Err(TryRecvError::Disconnected) => {
                client.stop_now()?;
                return Ok(());
            }
            Ok(Request::Memory(text)) => client.send_memory(&text)?,
            Ok(Request::Confirm { id, approved }) => {
                if !client.confirm(&id, approved)? { output.diagnostic("confirmation", "confirmation no longer pending"); }
            }
            Ok(Request::TaskAction { kind, id }) if stop.is_none() && terminal.is_none() && recording.is_none() && transcribing.is_none() => {
                let allowed = known_tasks.get(&id).is_some_and(|state| match kind {
                    "task.activate" => matches!(state.as_str(), "queued" | "stopped"),
                    "task.dismiss" | "task.finish" => matches!(state.as_str(), "active" | "queued" | "stopped"),
                    _ => false,
                });
                if !allowed { output.diagnostic("task", "task action unavailable for current state"); continue; }
                if kind == "task.activate" && task.is_none() {
                    client.resume_request()?;
                    stopped_acknowledged = false;
                    let started = Instant::now();
                    let captured = client.capture_once()?;
                    client.publish_held_state(!captured)?;
                    cadence.completed(started, Instant::now(), captured);
                    if !captured { output.diagnostic("task", "target frame unavailable"); continue; }
                    task = Some(Task { id: Some(serde_json::json!(id)), start: Instant::now(), failure: None, from_audio: false });
                    completed_ids.retain(|old| old != &serde_json::json!(id));
                    output.lifecycle(LifecycleState::Running, "task submitted");
                    client.task_action(kind, id)?;
                } else if kind != "task.activate" {
                    client.task_action(kind, id)?;
                } else { output.diagnostic("busy", "finish or stop the active task first"); }
            }
            Ok(Request::TaskAction { .. }) => output.diagnostic("busy", "finish or stop the active operation first"),
            Ok(Request::Stop) if stopped_acknowledged && task.is_none() && recording.is_none()
                && transcribing.is_none() && !steering => output.lifecycle(LifecycleState::Stopped, "task stopped"),
            Ok(Request::Stop) if stop.is_none() => {
                recording = None;
                transcribing = None;
                client.stop_now()?;
                stop = Some((Instant::now(), false));
                output.lifecycle(LifecycleState::Stopping, "stop requested");
            }
            Ok(Request::AudioStart) if !audio_allowed => {
                output.diagnostic("audio_refused", "microphone requires a verified WinFall-owned local brain and local Parakeet speech");
                if task.is_none() { output.lifecycle(LifecycleState::Failed, "audio refused"); }
            }
            Ok(Request::AudioStart) if recording.is_none() && transcribing.is_none() && stop.is_none() && terminal.is_none() => {
                let onset = Instant::now();
                let idle = task.is_none();
                if idle {
                    client.resume_request()?;
                    stopped_acknowledged = false;
                }
                let captured = capture_audio_onset(&mut client, &mut cadence, output)?;
                if client.stopped() { continue; }
                if idle && !captured {
                    output.diagnostic("audio_refused", "target frame unavailable");
                    output.lifecycle(LifecycleState::Failed, "audio refused");
                    continue;
                }
                // A correction to an active task may be needed precisely
                // because its target became unavailable. Keep its PCM live
                // while holding all stale frame/AX context.
                recording = Some(Recording { start: onset, bytes: 0 });
                output.lifecycle(LifecycleState::Running, "audio listening");
            }
            Ok(Request::AudioStart) => output.diagnostic("audio_busy", "another recording or stop is pending"),
            Ok(Request::Audio(pcm)) if recording.is_some() => {
                let utterance = recording.as_mut().unwrap();
                if utterance.bytes + pcm.len() > MAX_UTTERANCE_BYTES {
                    recording = None;
                    client.stop_now()?;
                    stop = Some((Instant::now(), false));
                    output.diagnostic("audio_refused", "recording exceeded the local speech limit");
                    output.lifecycle(LifecycleState::Stopping, "audio limit reached");
                } else {
                    client.send_audio_pcm(&pcm)?;
                    utterance.bytes += pcm.len();
                }
            }
            Ok(Request::Audio(_)) => {}, // stale chunks after stop or refusal are discarded
            Ok(Request::AudioEnd) => {
                if let Some(utterance) = recording.take() {
                    if utterance.bytes == 0 {
                        output.diagnostic("audio_refused", "no microphone samples received");
                        if task.is_none() { output.lifecycle(LifecycleState::Failed, "empty recording"); }
                    } else {
                        client.end_audio()?;
                        transcribing = Some(Instant::now());
                        if task.is_none() && !early_audio_task { task = Some(Task { id: None, start: Instant::now(), failure: None, from_audio: true }); }
                        output.lifecycle(LifecycleState::Running, "audio transcribing");
                    }
                }
            }
            Ok(Request::Text { text, spoken }) if recording.is_none() && transcribing.is_none() && stop.is_none() && terminal.is_none() && !steering && (task.is_none() || spoken || steering_allowed) => {
                if task.is_none() {
                    client.resume_request()?;
                    stopped_acknowledged = false;
                    let started = Instant::now();
                    let captured = client.capture_once()?;
                    client.publish_held_state(!captured)?;
                    cadence.completed(started, Instant::now(), captured);
                    if !captured {
                        output.lifecycle(LifecycleState::Failed, "target frame unavailable");
                        continue;
                    }
                    task = Some(Task { id: None, start: Instant::now(), failure: None, from_audio: false });
                    output.lifecycle(LifecycleState::Running, "task submitted");
                } else if steering_allowed {
                    client.prepare_steering()?;
                    steering = true;
                    steering_since = Some(Instant::now());
                    output.lifecycle(LifecycleState::Running, "steering submitted");
                }
                if spoken { client.send_spoken(&text)?; } else { client.send_text(&text)?; }
            }
            Ok(Request::Text { .. }) => output.diagnostic("busy", "finish or stop the active task first"),
            Ok(Request::Invalid) => output.diagnostic("request", "invalid session request"),
            _ => {}
        }

        client.poll_user()?;
        if client.stopped() && stop.is_none() && !stopped_acknowledged {
            recording = None;
            transcribing = None;
            stop = Some((Instant::now(), false));
            output.lifecycle(LifecycleState::Stopping, "stop requested");
        }

        let active = task.is_some() || recording.is_some() || transcribing.is_some();
        // The websocket wakes immediately on messages. A shorter active
        // timeout also bounds the poll delay for shell PCM or Stop while
        // the brain is silent, without raising the idle or capture cadence.
        let mut pump_timeout = if received || shell_interrupt_pending() {
            Duration::from_millis(1)
        } else if active {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(30)
        };
        if !client.stopped() {
            // Wake in time for the next observation without delaying queued
            // brain commands or the next shell Stop poll.
            pump_timeout = pump_timeout.min(cadence.delay(Instant::now(), active).max(Duration::from_millis(1)));
        }
        if let Some(event) = client.pump(pump_timeout)? {
            if let BrainEvent::TaskUpdated(update) = &event && update.state == "active" {
                // A committed continuation can supersede a completed early
                // scroll without an intervening pause label.
                if early_audio_task && transcribing.is_some() && task.is_none() && !completed_ids.contains(&update.task_id) {
                    terminal = None;
                    early_audio_task = false;
                }
                if task.is_none() && terminal.is_none() && stop.is_none()
                    && !completed_ids.contains(&update.task_id)
                {
                    let from_audio = transcribing.is_some() || (early_audio_task && recording.is_some());
                    if from_audio {
                        task = Some(Task { id: None, start: Instant::now(), failure: None, from_audio: true });
                    } else {
                        // A task can also start through the authenticated local MCP bridge.
                        // Give it the same timeout, input release and terminal lifecycle.
                        task = Some(Task { id: Some(update.task_id.clone()), start: Instant::now(), failure: None, from_audio: false });
                        output.lifecycle(LifecycleState::Running, if steering { "task submitted" } else { "external task started" });
                    }
                    steering = false;
                    steering_since = None;
                }
                if let Some(active) = &mut task
                    && active.id.is_none() && !completed_ids.contains(&update.task_id) && active.from_audio {
                    transcribing = None;
                    active.start = Instant::now();
                    output.lifecycle(LifecycleState::Running, "audio task submitted");
                }
            }
            if let BrainEvent::ConfirmRequest(confirm) = &event {
                if let Some(remaining) = client.confirmation_remaining(&confirm.confirm_id) {
                    let mut confirm = confirm.clone();
                    confirm.countdown_s = remaining;
                    output.brain(&BrainEvent::ConfirmRequest(confirm));
                }
            } else { output.brain(&event); }
            match event {
                BrainEvent::TaskUpdated(update) => {
                    if let Some(id) = update.task_id.as_i64().or_else(|| update.task_id.as_str()?.parse().ok()) {
                        if known_tasks.len() < 4096 || known_tasks.contains_key(&id) {
                            known_tasks.insert(id, update.state.clone());
                        }
                    }
                    if let Some(active) = &mut task {
                        if active.id.is_none() && update.state == "active" && !completed_ids.contains(&update.task_id) {
                            active.id = Some(update.task_id.clone());
                            steering = false;
                            steering_since = None;
                        }
                        if active.id.as_ref() == Some(&update.task_id) && matches!(update.state.as_str(), "done" | "stopped") {
                            let active = task.take().unwrap();
                            completed_ids.push(update.task_id);
                            if completed_ids.len() > 512 { completed_ids.remove(0); }
                            client.release_input();
                            if stop.is_none() && !steering {
                                if let Some(error) = active.failure {
                                    terminal = Some((Instant::now(), LifecycleState::Failed, error));
                                } else if update.state == "done" {
                                    terminal = Some((Instant::now(), LifecycleState::Finished, "task done".into()));
                                } else {
                                    terminal = Some((Instant::now(), LifecycleState::Stopped, "task stopped".into()));
                                }
                            }
                        }
                    }
                }
                BrainEvent::Error(error) => {
                    if steering && task.is_none() {
                        steering = false;
                        steering_since = None;
                        output.lifecycle(LifecycleState::Failed, "correction failed");
                    }
                    if transcribing.is_some() && matches!(error.code.as_str(), "audio" | "audio_empty" | "audio_busy" | "missing_key") {
                        transcribing = None;
                        if early_audio_task {
                            early_audio_task = false;
                            if let Some((_, state, detail)) = terminal.take() { output.lifecycle(state, &detail); }
                        }
                        let busy = error.code == "audio_busy" || task.as_ref().is_some_and(|active| active.id.is_some() || !active.from_audio);
                        output.diagnostic(if busy { "audio_busy" } else { "audio_refused" }, &error.code);
                        if busy {
                            continue;
                        }
                        if task.is_none() {
                            output.lifecycle(LifecycleState::Failed, &error.code);
                        }
                    }
                    if let Some(active) = &mut task {
                        if active.id.is_none() && stop.is_none() {
                            task = None;
                            client.release_input();
                            output.lifecycle(LifecycleState::Failed, &error.code);
                        } else if error.code != "audio" && error.code != "bad_event" {
                            active.failure = Some(error.code);
                        }
                    }
                }
                BrainEvent::Label(label) if label.label == "Steering" => {
                    steering = true;
                    steering_since.get_or_insert_with(Instant::now);
                    terminal = None;
                    early_audio_task = false;
                    output.lifecycle(LifecycleState::Running, "steering submitted");
                }
                BrainEvent::Label(label) if label.label == "Early intent" => {
                    if recording.is_some() { early_audio_task = true; }
                }
                BrainEvent::Label(label) if label.label == "Speech committed" => {
                    transcribing = None;
                    early_audio_task = false;
                    if let Some((_, state, detail)) = terminal.take() { output.lifecycle(state, &detail); }
                }
                BrainEvent::Label(label) if label.label == "Paused" => {
                    steering = false;
                    steering_since = None;
                    early_audio_task = false;
                    recording = None;
                    let speech_stopped = transcribing.take().is_some();
                    if let Some((_, timed_out)) = stop.take() {
                        stopped_acknowledged = true;
                        terminal = None;
                        if let Some(active) = task.take() {
                            if let Some(id) = active.id { completed_ids.push(id); }
                        }
                        client.release_input();
                        output.lifecycle(if timed_out { LifecycleState::Failed } else { LifecycleState::Stopped }, if timed_out { "task timed out" } else { "task stopped" });
                    } else if task.is_some() || terminal.is_some() || speech_stopped {
                        // A spoken Stop is already acknowledged by the brain's
                        // Paused event. A subsequent shell Stop must not wait
                        // for another deduplicated acknowledgement.
                        stopped_acknowledged = true;
                        if let Some(active) = task.take() {
                            if let Some(id) = active.id { completed_ids.push(id); }
                        }
                        terminal = None;
                        client.release_input();
                        output.lifecycle(LifecycleState::Stopped, "task stopped by voice");
                    }
                }
                BrainEvent::Label(label) if label.label == "Listening" => {
                    if !early_audio_task && let Some((_, state, detail)) = terminal.take() {
                        output.lifecycle(state, &detail);
                    }
                }
                _ => {}
            }
        }

        if stop.is_none() && recording.is_none() && transcribing.is_none() && steering_since.is_some_and(|start| start.elapsed() >= Duration::from_secs(10)) {
            steering_since = None;
            steering = false;
            client.stop_now()?;
            stop = Some((Instant::now(), true));
            output.lifecycle(LifecycleState::Stopping, "correction time limit reached");
        }

        if stop.is_none() && recording.as_ref().is_some_and(|utterance| utterance.start.elapsed() >= Duration::from_secs(120)) {
            recording = None;
            client.stop_now()?;
            stop = Some((Instant::now(), false));
            output.lifecycle(LifecycleState::Stopping, "audio limit reached");
        }
        if stop.is_none() && transcribing.is_some_and(|start| start.elapsed() >= Duration::from_secs(70)) {
            transcribing = None;
            client.stop_now()?;
            stop = Some((Instant::now(), true));
            output.lifecycle(LifecycleState::Stopping, "speech transcription timed out");
        }
        if stop.is_none() && transcribing.is_none() && task.as_ref().is_some_and(|task| task.start.elapsed() >= Duration::from_secs(a.seconds)) {
            recording = None;
            client.stop_now()?;
            stop = Some((Instant::now(), true));
            output.lifecycle(LifecycleState::Stopping, "task time limit reached");
        }
        if stop.is_some_and(|(start, _)| start.elapsed() >= Duration::from_secs(10)) {
            return Err("brain did not acknowledge stop; session closed".into());
        }
        if !early_audio_task && terminal.as_ref().is_some_and(|(start, _, _)| start.elapsed() >= Duration::from_secs(10)) {
            return Err("brain did not return to listening; session closed".into());
        }
        // A queued Stop/Exit takes the next shell-processing opportunity;
        // never begin an optional periodic scan ahead of it.
        if !client.stopped() && !shell_interrupt_pending()
            && cadence.due(Instant::now(), task.is_some() || recording.is_some() || transcribing.is_some()) {
            let started = Instant::now();
            let captured = client.capture_once()?;
            client.publish_held_state(!captured)?;
            if cadence.completed(started, Instant::now(), captured) {
                output.diagnostic("capture", &format!("frame={} duration_ms={}", captured, started.elapsed().as_millis()));
            }
        }
        for result in &client.results {
            let outcome = shell_command_outcome(result.observed.as_ref());
            output.diagnostic("command_result", &format!("{} outcome={} ok={}", result.cmd_id, outcome, result.ok));
        }
        for line in client.log.drain(..) { output.diagnostic("client", &line); }
        for event in client.companion_events() { output.companion(event); }
        client.clear_task_diagnostics();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::fakes;
    use std::net::TcpListener;
    use tungstenite::Message;

    #[test]
    fn shell_command_observation_is_allowlisted() {
        for (via, expected) in [
            ("dry-run", "simulation"),
            ("ax-value", "readback"),
            ("ax-undo", "readback"),
            ("ax-undo-toggle", "readback"),
            ("ax-select-all", "selection"),
            ("overlay", "non-input"),
            ("noop", "non-input"),
            ("ax-press", "acknowledgement"),
            ("private field text", "acknowledgement"),
        ] {
            let input = serde_json::json!({"via":via,"planned":["private"],"element":"private"});
            assert_eq!(shell_command_outcome(Some(&input)), expected);
        }
        assert_eq!(shell_command_outcome(None), "acknowledgement");
    }

    #[test]
    fn audio_onset_publishes_fresh_frame_or_hold_and_resets_periodic_cadence() {
        use freefall_client_core::backend::{Capture, Frame};
        use freefall_client_core::privacy::{CapturePlan, WindowInfo};
        use freefall_client_core::protocol::DisplayInfo;
        use freefall_client_core::transport::{Incoming, Transport, mem_pair};
        use freefall_client_core::{Client, ClientConfig};
        use std::cell::Cell;
        use std::rc::Rc;

        struct ScopeFixture { source: Box<dyn Capture>, held: Rc<Cell<bool>> }
        impl Capture for ScopeFixture {
            fn displays(&self) -> Vec<DisplayInfo> { self.source.displays() }
            fn display_bounds(&self, display: u32) -> Option<[f64; 4]> { self.source.display_bounds(display) }
            fn windows(&self) -> Vec<WindowInfo> { self.source.windows() }
            fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
                if self.held.get() { Err("capture: fixture device unavailable".into()) }
                else { self.source.grab(display, plan) }
            }
        }
        let (client_end, mut brain) = mem_pair();
        let (mut backends, handles) = fakes::backends(None);
        let held = Rc::new(Cell::new(false));
        backends.capture = Box::new(ScopeFixture { source: backends.capture, held: held.clone() });
        let mut cfg = ClientConfig::new("fixture");
        cfg.platform = Some("windows".into());
        let mut client = Client::new(cfg, client_end, backends);
        let mut cadence = CaptureCadence::new();
        let mut diagnostics = Vec::new();
        let mut output = Output { seq: 0, write: |line: String| diagnostics.push(line) };
        let next = |brain: &mut _| match Transport::recv(brain, Duration::from_millis(50)).unwrap().unwrap() {
            Incoming::Text(text) => serde_json::from_str::<Value>(&text).unwrap(),
            Incoming::Binary(_) => serde_json::json!({"type":"binary"}),
            Incoming::Closed => panic!("unexpected closed fixture"),
        };
        assert!(capture_audio_onset(&mut client, &mut cadence, &mut output).unwrap());
        assert_eq!(next(&mut brain)["type"], "binary");
        assert_eq!(next(&mut brain)["type"], "media.frame.meta");
        assert_eq!(next(&mut brain)["data"]["frames_held"], Value::Null);
        assert!(!cadence.due(Instant::now(), true));
        held.set(true);
        assert!(!capture_audio_onset(&mut client, &mut cadence, &mut output).unwrap());
        let state = next(&mut brain);
        assert_eq!(state["type"], "client.state");
        assert!(state["data"]["frames_held"].is_string());
        // An active correction can still send local speech even though
        // its capture is held; no other pixels or stale frame are sent.
        client.send_audio_pcm(&[0, 0]).unwrap();
        assert_eq!(next(&mut brain)["type"], "binary");
        assert_eq!(*handles.grabs.borrow(), 1);
        assert_eq!(diagnostics.len(), 2);
        assert!(diagnostics[0].contains("frame=true"));
        assert!(diagnostics[1].contains("frame=false"));
    }

    #[test]
    fn capture_cadence_prioritizes_active_context_without_overrunning_slow_scans() {
        let start = Instant::now();
        let mut cadence = CaptureCadence::new();
        assert!(cadence.due(start, false));
        let finished = start + Duration::from_millis(20);
        assert!(cadence.completed(start, finished, true));
        assert!(!cadence.due(start + Duration::from_millis(199), true));
        assert_eq!(cadence.delay(start + Duration::from_millis(199), true), Duration::from_millis(1));
        assert!(cadence.due(start + Duration::from_millis(200), true));
        assert!(!cadence.due(start + Duration::from_millis(200), false));
        assert!(cadence.due(finished + Duration::from_millis(500), false));
        let slow = finished + Duration::from_millis(900);
        cadence.completed(finished, slow, true);
        assert!(!cadence.due(slow + Duration::from_millis(899), true));
        assert!(cadence.due(slow + Duration::from_millis(900), true));
        assert!(cadence.completed(slow, slow, false));
        assert!(!cadence.due(slow + Duration::from_millis(499), true));
        assert!(cadence.due(slow + Duration::from_millis(500), true));
    }

    #[test]
    fn fast_active_capture_schedules_at_most_300_observations_per_minute() {
        let origin = Instant::now();
        let mut next = origin;
        let mut cadence = CaptureCadence::new();
        let mut captured = 0;
        while next < origin + Duration::from_secs(60) {
            assert!(cadence.due(next, true));
            let finished = next + Duration::from_millis(45);
            cadence.completed(next, finished, true);
            captured += 1;
            next = finished + cadence.delay(finished, true);
        }
        assert_eq!(captured, 300);
        assert_eq!(next, origin + Duration::from_secs(60));
    }

    #[test]
    fn chatgpt_pcm_requires_explicit_hosted_planner_and_proved_local_speech() {
        let a = runner::parse_args(&["--expected-provider".into(), "chatgpt:".into()]).unwrap();
        let mut created: SessionCreated = serde_json::from_value(serde_json::json!({
            "session": "fixture", "brain": "test", "provider": "chatgpt:",
            "provider_local": false, "decider": "local", "stt": "parakeet:v3", "voice_local": true
        })).unwrap();
        assert!(local_pcm_allowed(&a, &created, true));
        assert!(!local_pcm_allowed(&a, &created, false));
        assert_eq!(freefall_client_core::disclosure::recipients(&created, &|_| None), ["OpenAI"]);
        created.stt = Some("openai:whisper".into());
        assert!(!local_pcm_allowed(&a, &created, true));
        created.stt = Some("parakeet:v3".into());
        created.provider_local = Some(true);
        assert!(!local_pcm_allowed(&a, &created, true));
    }

    #[test]
    fn pcm_messages_are_decoded_and_bounded() {
        assert_eq!(parse_request(r#"{"type":"audio_start"}"#), Request::AudioStart);
        assert_eq!(parse_request(r#"{"type":"audio","pcm":"AQACAA=="}"#), Request::Audio(vec![1, 0, 2, 0]));
        assert_eq!(parse_request(r#"{"type":"audio_end"}"#), Request::AudioEnd);
        assert_eq!(parse_request(r#"{"type":"memory","text":""}"#), Request::Memory(String::new()));
        assert_eq!(parse_request(&serde_json::json!({"type":"memory","text":"a".repeat(2001)}).to_string()), Request::Invalid);
        assert_eq!(parse_request(r#"{"type":"audio","pcm":"AQ=="}"#), Request::Invalid);
        assert_eq!(parse_request(r#"{"type":"audio","pcm":"!invalid"}"#), Request::Invalid);
        let oversized = data_encoding::BASE64.encode(&vec![0; MAX_AUDIO_CHUNK + 2]);
        assert_eq!(parse_request(&serde_json::json!({"type":"audio","pcm":oversized}).to_string()), Request::Invalid);
    }

    #[test]
    fn companion_control_requests_require_explicit_values() {
        assert_eq!(parse_request(r#"{"type":"confirm","confirm_id":"c1","approved":true}"#), Request::Confirm { id: "c1".into(), approved: true });
        assert_eq!(parse_request(r#"{"type":"confirm","confirm_id":"c1"}"#), Request::Invalid);
        assert_eq!(parse_request(r#"{"type":"task_activate","task_id":"12"}"#), Request::TaskAction { kind: "task.activate", id: 12 });
        assert_eq!(parse_request(r#"{"type":"task_finish","task_id":0}"#), Request::Invalid);
    }

    #[test]
    fn external_mcp_task_has_a_complete_shell_lifecycle() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let brain = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut ws = tungstenite::accept(socket).unwrap();
            let send = |ws: &mut tungstenite::WebSocket<std::net::TcpStream>, kind: &str, data: Value| {
                ws.send(Message::text(serde_json::json!({"type":kind,"session":"s_mcp","data":data,"ts":0.0}).to_string())).unwrap();
            };
            while let Ok(message) = ws.read() {
                let Message::Text(text) = message else { continue };
                let value: Value = serde_json::from_str(&text).unwrap();
                match value["type"].as_str() {
                    Some("session.create") => send(&mut ws, "session.created", serde_json::json!({"session":"s_mcp","brain":"test"})),
                    Some("memory.set") => {
                        send(&mut ws, "task.updated", serde_json::json!({"task_id":42,"state":"active","title":"MCP task","origin":"model"}));
                        send(&mut ws, "say", serde_json::json!({"text":"MCP ready"}));
                        send(&mut ws, "task.updated", serde_json::json!({"task_id":42,"state":"done","title":"MCP task"}));
                        send(&mut ws, "computer.label.updated", serde_json::json!({"label":"Listening"}));
                    }
                    _ => {}
                }
            }
        });
        let a = runner::parse_args(&["--fake".into(), "--brain".into(), url, "--seconds".into(), "8".into()]).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut external_started = false;
        let mut finished = false;
        let mut output = Output { seq: 0, write: |line: String| {
            if line.contains("\"detail\":\"ready\"") {
                tx.send(Request::Memory("trigger external fixture".into())).unwrap();
            } else if line.contains("\"detail\":\"external task started\"") {
                external_started = true;
            } else if line.contains("\"state\":\"finished\"") {
                finished = true;
                tx.send(Request::Exit).unwrap();
            }
        }};
        run_loop(&a, fakes::backends(None).0, RunHooks::fake(), rx, &mut output).unwrap();
        brain.join().unwrap();
        assert!(external_started && finished);
    }

    #[test]
    fn persistent_text_and_spoken_requests_share_one_session_and_resume_after_stop() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let brain = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut ws = tungstenite::accept(socket).unwrap();
            let mut input = Vec::new();
            let mut memory = Vec::new();
            let mut sessions = 0;
            let send = |ws: &mut tungstenite::WebSocket<std::net::TcpStream>, kind: &str, data: Value| {
                ws.send(Message::text(serde_json::json!({"type":kind,"session":"s_test","data":data,"ts":0.0}).to_string())).unwrap();
            };
            while let Ok(message) = ws.read() {
                if let Message::Binary(frame) = &message {
                    assert_ne!(frame.first().copied(), Some(2), "unverified brain received microphone audio");
                }
                let Message::Text(text) = message else { continue };
                let value: Value = serde_json::from_str(&text).unwrap();
                match value["type"].as_str() {
                    Some("session.create") => {
                        sessions += 1;
                        send(&mut ws, "session.created", serde_json::json!({"session":"s_test","brain":"test","provider":"fake:demo","decider":"local","stt":"off"}));
                    }
                    Some("input.text.append") => {
                        input.push(value["data"].clone());
                        let id = input.len();
                        if value["data"]["text"] == "stop" {
                            send(&mut ws, "computer.label.updated", serde_json::json!({"label":"Paused"}));
                            continue;
                        }
                        send(&mut ws, "task.updated", serde_json::json!({"task_id":id,"state":"active","title":"fixture","origin":"user"}));
                        send(&mut ws, "say", serde_json::json!({"text":"answer"}));
                        send(&mut ws, "task.updated", serde_json::json!({"task_id":id,"state":"done","title":"fixture"}));
                        send(&mut ws, "computer.label.updated", serde_json::json!({"label":"Listening"}));
                    }
                    Some("computer.input.nack") => {
                        // A stopped brain need not emit a second Paused event.
                        if input.len() < 4 {
                            let _ = ws.send(Message::text(serde_json::json!({"type":"computer.label.updated","session":"s_test","data":{"label":"Paused"},"ts":0.0}).to_string()));
                        }
                    }
                    Some("memory.set") => memory.push(value["data"]["text"].clone()),
                    _ => {}
                }
            }
            (sessions, input, memory)
        });
        let a = runner::parse_args(&["--fake".into(), "--brain".into(), url, "--seconds".into(), "8".into()]).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut completed = 0;
        let mut stops = 0;
        let mut output = Output { seq: 0, write: |line: String| {
            if line.contains("\"detail\":\"ready\"") {
                tx.send(Request::Memory("fixture context".into())).unwrap();
                // An unverified fake/hosted-style brain must never receive audio.
                tx.send(Request::AudioStart).unwrap();
                tx.send(Request::Audio(vec![1, 0, 2, 0])).unwrap();
                tx.send(Request::AudioEnd).unwrap();
            } else if line.contains("\"code\":\"audio_refused\"") {
                tx.send(Request::Text { text: "one".into(), spoken: false }).unwrap();
            } else if line.contains("\"state\":\"finished\"") {
                completed += 1;
                match completed {
                    1 => tx.send(Request::Text { text: "two".into(), spoken: true }).unwrap(),
                    2 => tx.send(Request::Stop).unwrap(),
                    3 => tx.send(Request::Text { text: "stop".into(), spoken: true }).unwrap(),
                    4 => tx.send(Request::Exit).unwrap(),
                    _ => unreachable!(),
                }
            } else if line.contains("\"type\":\"lifecycle\"") && line.contains("\"state\":\"stopped\"") {
                stops += 1;
                match stops {
                    1 => {
                        tx.send(Request::Memory(String::new())).unwrap();
                        tx.send(Request::Text { text: "three".into(), spoken: false }).unwrap();
                    }
                    2 => tx.send(Request::Stop).unwrap(),
                    3 => tx.send(Request::Text { text: "after voice stop".into(), spoken: false }).unwrap(),
                    _ => unreachable!(),
                }
            }
        }};
        run_loop(&a, fakes::backends(None).0, RunHooks::fake(), rx, &mut output).unwrap();
        let (sessions, input, memory) = brain.join().unwrap();
        assert_eq!(sessions, 1);
        assert_eq!(input.len(), 5);
        assert_eq!(input[0]["text"], "one");
        assert_eq!(input[1]["text"], "two");
        assert_eq!(input[1]["spoken"], true);
        assert_eq!(input[2]["text"], "three");
        assert_eq!(input[3]["text"], "stop");
        assert_eq!(input[4]["text"], "after voice stop");
        assert_eq!(memory, vec![serde_json::json!("fixture context"), serde_json::json!("")]);
    }
}
