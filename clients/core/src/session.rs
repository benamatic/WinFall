//! One client session with the brain: send frames and element tables, run the
//! brain's commands through the mode gate, answer confirmations and queries.
//!
//! Defaults are the safe ones: dry-run mode (plan, post nothing), full-screen
//! capture unless the user picks Private mode, confirmations denied by a
//! client without UI, Esc twice stops everything.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::backend::{AxAction, Backends, BackgroundText};
use crate::lines::{self, Line};
use crate::media::{self, MediaKind};
use crate::owner;
use crate::plan::{self, Mapping};
use crate::privacy::{self, CaptureScope, FrameGuard, TargetBinding};
use crate::protocol::*;
use crate::safety::{self, ConfirmPolicy, Decision, InputArbiter, UserEvent};
use crate::transport::{Incoming, Transport};

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// `client` in session.create, e.g. "freefall-windows/0.2".
    pub client_name: String,
    pub mode: Mode,
    pub scope: CaptureScope,
    pub drive_consent: bool,
    pub desktop_drive_consent: bool,
    /// Optional Windows persistent desktop action pace selected by the owner.
    pub action_rate_per_minute: Option<u16>,
    /// Explicitly consented Windows screen-wide Background action routing.
    /// It never changes the approved capture scope.
    pub background_screen_consent: bool,
    pub confirm: ConfirmPolicy,
    /// `platform` in session.create (macos, windows, linux): the brain plans
    /// ctrl shortcuts on Windows and Linux. From the client name by default.
    pub platform: Option<String>,
    /// The token the launcher started the brain with. Set: `start` sends
    /// the owner proof and fails unless the brain proves the same token, so
    /// nothing is captured for a program that only holds the port.
    pub owner_token: Option<String>,
}

impl ClientConfig {
    pub fn new(client_name: &str) -> Self {
        ClientConfig {
            client_name: client_name.to_string(),
            mode: Mode::DryRun,
            scope: CaptureScope::FullScreen { display: 1 },
            drive_consent: false,
            desktop_drive_consent: false,
            action_rate_per_minute: None,
            background_screen_consent: false,
            confirm: ConfirmPolicy::Deny,
            platform: platform_of(client_name).map(str::to_string),
            owner_token: None,
        }
    }
}

/// `start` with an owner token, when the brain did not prove it holds it.
pub const NOT_OURS: &str = "brain not verified: the program at the brain's address did not prove it is the brain \
     this launch started, so nothing was sent. Another program may hold the port; close Freefall and start it again";

/// The brain's close reason when it serves only the app that started it
/// (in the brain's server/__init__.py).
const OWNER_ONLY_REASON: &str = "serves only the app that started it";

/// Said instead of a bare close when another Freefall's brain holds the port.
pub const ANOTHER_FREEFALL: &str = "another Freefall is running, and its brain serves only the Freefall that started it, \
     so this run sent nothing. Close that Freefall first (on Windows, the \"Freefall brain\" window on the taskbar), \
     then start Freefall again";

fn closed(reason: Option<String>) -> String {
    match reason {
        Some(r) => format!("brain closed the session: {r}"),
        None => "brain closed the session".into(),
    }
}

/// A session refused because another Freefall started the brain gets the
/// plain words; any other error stays as it is.
fn another_freefall(error: String) -> String {
    if error.contains(OWNER_ONLY_REASON) {
        ANOTHER_FREEFALL.into()
    } else {
        error
    }
}

/// Drains the user's input since the last call (the OS monitor).
pub type UserMonitor = Box<dyn FnMut() -> Vec<UserEvent>>;

const KEEP_FRAMES: usize = 40;
const MAX_WINDOWS_FRAME_AGE: f64 = 10.0;
const KEEP_TABLES: usize = 8;
const SEEN_COMMANDS: usize = 512;

const POINTER_REFUSAL_HINT: &str =
    "Background pointer input refused. Check that the requested point is inside the target window and unobstructed.";
const KEYBOARD_REFUSAL_HINT: &str = "Background keyboard/text input refused. Check that the target window is still open and the intended field is selected.";

struct InputRefusal {
    cmd_id: String,
    hint: &'static str,
}

/// Only attribute refusals when the plan identifies exactly one input family.
fn refusal_hint(events: &[plan::PlannedEvent]) -> Option<&'static str> {
    let (mut pointer, mut keys) = (false, false);
    for e in events {
        match e {
            plan::PlannedEvent::MouseMove { .. }
            | plan::PlannedEvent::MouseDown { .. }
            | plan::PlannedEvent::MouseUp { .. }
            | plan::PlannedEvent::Scroll { .. } => pointer = true,
            plan::PlannedEvent::KeyDown { .. }
            | plan::PlannedEvent::KeyUp { .. }
            | plan::PlannedEvent::Unicode { .. } => keys = true,
            plan::PlannedEvent::Sleep { .. } => {}
        }
    }
    match (pointer, keys) {
        (true, false) => Some(POINTER_REFUSAL_HINT),
        (false, true) => Some(KEYBOARD_REFUSAL_HINT),
        _ => None,
    }
}

pub struct Client<T: Transport> {
    pub cfg: ClientConfig,
    t: T,
    b: Backends,
    started: Instant,
    ids: u64,
    pub session: Option<String>,
    seq: u32,
    audio_seq: u32,
    frames: VecDeque<(u32, Mapping)>,
    captured_at: VecDeque<(u32, f64)>,
    frames_held: bool,
    frame_reuse: bool,
    last_jpeg: Option<(u32, Vec<u8>, [u32; 2])>,
    frame_windows: VecDeque<(u32, Vec<privacy::WindowInfo>)>,
    frame_foregrounds: VecDeque<(u32, Option<TargetBinding>)>,
    action_target: Option<TargetBinding>,
    companion: bool,
    companion_events: Vec<Value>,
    frame_keeps: VecDeque<(u32, Option<Vec<[f64; 4]>>)>,
    confirmation: Option<(String, Instant)>,
    guard: FrameGuard,
    tables: VecDeque<(String, Vec<AxElement>)>,
    last_table: Option<(Vec<AxElement>, [u32; 2])>,
    table_serial: u32,
    arbiter: InputArbiter,
    /// Commands not finished yet, the running one first.
    queue: VecDeque<WireCommand>,
    seen_commands: VecDeque<String>,
    /// When the `wait` at the front of the queue is over.
    wake: Option<Instant>,
    /// Results not sent yet.
    finished: Vec<CommandResult>,
    stopped: bool,
    steering_pending: bool,
    steering_announced: bool,
    /// The OS user-input monitor (low-level hooks on Windows), polled between
    /// brain messages and before every command, so takeover and Esc twice
    /// fire while a batch runs.
    monitor: Option<UserMonitor>,
    /// Local-only notes (never sent to the brain or a model).
    pub log: Vec<String>,
    pub said: Vec<String>,
    pub labels: Vec<String>,
    pub results: Vec<CommandResult>,
    /// Local Windows diagnostics, kept separate from the session log and wire results.
    refusals: Vec<InputRefusal>,
}

impl<T: Transport> Client<T> {
    pub fn new(cfg: ClientConfig, t: T, b: Backends) -> Self {
        let guard = FrameGuard::new(&cfg.scope);
        Client {
            cfg,
            t,
            b,
            started: Instant::now(),
            ids: 0,
            session: None,
            seq: 0,
            audio_seq: 0,
            frames: VecDeque::new(),
            captured_at: VecDeque::new(),
            frames_held: false,
            frame_reuse: false,
            last_jpeg: None,
            frame_windows: VecDeque::new(),
            frame_foregrounds: VecDeque::new(),
            action_target: None,
            companion: false,
            companion_events: Vec::new(),
            frame_keeps: VecDeque::new(),
            confirmation: None,
            guard,
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            arbiter: InputArbiter::new(),
            queue: VecDeque::new(),
            seen_commands: VecDeque::new(),
            wake: None,
            finished: Vec::new(),
            stopped: false,
            steering_pending: false,
            steering_announced: false,
            monitor: None,
            log: Vec::new(),
            said: Vec::new(),
            labels: Vec::new(),
            results: Vec::new(),
            refusals: Vec::new(),
        }
    }

    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    fn send(&mut self, kind: &str, data: &impl Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session.as_deref(), self.now(), self.ids, data);
        self.t.send_text(text)
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.cfg.scope.binding()
    }

    fn dynamic_background(&self) -> bool {
        self.cfg.mode == Mode::Background && self.cfg.background_screen_consent
            && self.binding().is_none() && self.cfg.platform.as_deref() == Some("windows")
    }

    fn action_binding(&self) -> Option<TargetBinding> {
        self.binding().or_else(|| self.dynamic_background().then_some(self.action_target).flatten())
    }

    /// Send `session.create` and wait for `session.created`.
    pub fn start(&mut self, timeout: Duration) -> Result<SessionCreated, String> {
        if let Some(rate) = self.cfg.action_rate_per_minute {
            if !matches!(rate, 60 | 120) || self.cfg.platform.as_deref() != Some("windows") || self.cfg.owner_token.is_none() {
                return Err("action rate requires 60 or 120 and an owner-proved Windows session".into());
            }
        }
        if self.cfg.desktop_drive_consent && (self.cfg.platform.as_deref() != Some("windows")
            || self.cfg.mode != Mode::Drive || !self.cfg.drive_consent || self.binding().is_some() || self.cfg.owner_token.is_none())
        {
            return Err("desktop Drive requires explicit consent and an owner-proved Windows screen session".into());
        }
        let mut modes = vec![Mode::DryRun];
        if self.cfg.mode != Mode::DryRun {
            modes.push(self.cfg.mode);
        }
        let target_app = match &self.cfg.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut capabilities = vec![CAPABILITIES[0].to_string()];
        if self.cfg.platform.as_deref() == Some("windows") {
            capabilities.push("frame.reuse".into());
        }
        if target_app.is_some() {
            capabilities.push(CAPABILITIES[1].to_string()); // element tables need a bound target
        }
        // The brain uses the first display until the frame metadata arrives.
        let mut displays = self.b.capture.displays();
        if self.cfg.platform.as_deref() == Some("windows")
            && let CaptureScope::Private { display, .. } = self.cfg.scope
            && let Some(index) = displays.iter().position(|d| d.id == display)
        {
            displays[..=index].rotate_right(1);
        }
        let mut create = SessionCreate {
            client: self.cfg.client_name.clone(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.b.input.name().into()
            },
            target_app,
            capabilities,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            desktop_drive_consent: self.cfg.desktop_drive_consent.then_some(true),
            action_rate_per_minute: self.cfg.action_rate_per_minute,
            platform: self.cfg.platform.clone(),
            owner_nonce: None,
            owner_proof: None,
        };
        let mut expected = None;
        if let Some(token) = &self.cfg.owner_token {
            let nonce = owner::random_hex()?;
            create.owner_proof = Some(owner::proof(token, owner::Role::App, &nonce));
            expected = Some(owner::proof(token, owner::Role::Brain, &nonce));
            create.owner_nonce = Some(nonce);
        }
        self.send(ev::SESSION_CREATE, &create)?;
        let deadline = Instant::now() + timeout;
        // Until the brain proves the token, nothing it sends is acted on:
        // only session.created is read and every other event is dropped (no
        // command runs, no element table or confirmation reply goes out), as
        // in the Mac app. A brain started with a token closes a session that
        // does not prove it; one that does not answer is no more ours.
        while Instant::now() < deadline {
            let text = match self.t.recv(deadline - Instant::now()) {
                Ok(None) | Ok(Some(Incoming::Binary(_))) => continue,
                Ok(Some(Incoming::Text(t))) => t,
                Ok(Some(Incoming::Closed)) => {
                    let why = closed(self.t.close_reason());
                    return Err(another_freefall(format!("{NOT_OURS} ({why})")));
                }
                Err(e) => return Err(format!("{NOT_OURS} ({e})")),
            };
            let Ok(BrainEvent::SessionCreated(c)) = BrainEvent::parse(&text) else {
                continue;
            };
            if let Some(expected) = &expected
                && !c.owner_proof.as_deref().is_some_and(|p| owner::matches(p, expected)) {
                return Err(NOT_OURS.into());
            }
            self.frame_reuse = create.capabilities.iter().any(|cap| cap == "frame.reuse")
                && c.frame_reuse == Some(true);
            self.handle(&BrainEvent::SessionCreated(c.clone()))?;
            return Ok(c);
        }
        if expected.is_some() {
            Err(format!("{NOT_OURS} (no session.created from the brain)"))
        } else {
            Err("no session.created from the brain".into())
        }
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": text }))
    }

    /// Same wire event as the Mac client's on-device transcription fallback.
    pub fn send_spoken(&mut self, text: &str) -> Result<(), String> {
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": text, "spoken": true }))
    }

    /// Original Mac memory.set semantics: an empty string clears the session's
    /// optional local context; no unsolicited persistent history is sent.
    pub fn send_memory(&mut self, text: &str) -> Result<(), String> {
        if text.chars().count() > 2000 {
            return Err("memory exceeds 2000 characters".into());
        }
        self.send(ev::MEMORY_SET, &json!({ "text": text }))
    }

    /// The consented persistent desktop companion supplies a visible overlay and
    /// an explicit user approval UI. Headless clients retain their existing policy.
    pub fn enable_companion(&mut self) { self.companion = true; }

    pub fn companion_events(&mut self) -> Vec<Value> { std::mem::take(&mut self.companion_events) }

    pub fn confirmation_remaining(&self, id: &str) -> Option<f64> {
        self.confirmation.as_ref().filter(|(pending, _)| pending == id)
            .map(|(_, deadline)| deadline.saturating_duration_since(Instant::now()).as_secs_f64())
    }

    pub fn confirm(&mut self, id: &str, approved: bool) -> Result<bool, String> {
        let Some((pending, deadline)) = self.confirmation.as_ref() else { return Ok(false); };
        if pending != id { return Ok(false); }
        let approved = approved && Instant::now() < *deadline && !self.stopped && !self.steering_pending
            && !self.frames_held && self.guard.tripped().is_none();
        let approved = if approved {
            self.b.capture.refresh();
            let display = self.cfg.scope.display();
            self.b.capture.display_bounds(display).is_some_and(|bounds|
                privacy::plan_capture(&self.cfg.scope, bounds, &self.b.capture.windows()).is_ok())
        } else { false };
        let (id, _) = self.confirmation.take().unwrap();
        self.send(ev::CONFIRM_REPLY, &ConfirmReply { confirm_id: id.clone(), approved })?;
        self.companion_events.push(json!({"type":"safety","kind":"confirmation-resolved","confirm_id":id,"approved":approved}));
        Ok(true)
    }

    fn deny_confirmation(&mut self) -> Result<(), String> {
        if let Some((id, _)) = self.confirmation.clone() { self.confirm(&id, false)?; }
        Ok(())
    }

    pub fn task_action(&mut self, kind: &str, id: i64) -> Result<(), String> {
        if id <= 0 || !matches!(kind, ev::TASK_ACTIVATE | ev::TASK_DISMISS | ev::TASK_FINISH) {
            return Err("invalid task action".into());
        }
        self.send(kind, &json!({"task_id": id}))
    }

    /// Send one 24 kHz mono PCM16 chunk using the Mac client's media format.
    /// The caller must first verify the brain's local speech configuration.
    pub fn send_audio_pcm(&mut self, pcm: &[u8]) -> Result<(), String> {
        if self.stopped || pcm.is_empty() || pcm.len() % 2 != 0 || pcm.len() > 24_000 {
            return Err("invalid or stopped local speech chunk".into());
        }
        self.audio_seq = self.audio_seq.checked_add(1).ok_or("audio sequence exhausted")?;
        self.t.send_binary(media::encode(MediaKind::AudioIn, self.now(), self.audio_seq, pcm))
    }

    /// Utterance boundary: the existing brain early/full transcriber consumes
    /// this recording exactly once. No pointer is supplied for local audio.
    pub fn end_audio(&mut self) -> Result<(), String> {
        if self.stopped {
            return Err("local speech stopped".into());
        }
        self.send(ev::INPUT_AUDIO_END, &json!({}))
    }

    /// Explicit new request after a stopped task has acknowledged its end.
    pub fn resume_request(&mut self) -> Result<(), String> {
        if let Some(reason) = self.guard.tripped() {
            return Err(format!("capture stopped: {reason}"));
        }
        self.stopped = false;
        self.steering_pending = false;
        self.steering_announced = false;
        self.arbiter.kill.reset();
        Ok(())
    }

    /// Invalidate every queued command from the old generation before a
    /// correction is sent. Do not emit an escape NACK: the server's Steering
    /// boundary will cancel the old task and open the next one.
    pub fn prepare_steering(&mut self) -> Result<(), String> {
        self.steering_pending = true;
        self.release_input();
        self.wake = None;
        let at = self.now();
        self.finished.extend(self.queue.drain(..).map(|cmd| CommandResult {
            cmd_id: cmd.cmd_id, ok: false, at, error: Some("bad_command: superseded by user correction".into()), observed: None,
        }));
        let results = self.send_results();
        let denied = self.deny_confirmation();
        results.and(denied)
    }

    /// State heartbeat using only the already approved scope.
    pub fn publish_held_state(&mut self, frames_held: bool) -> Result<(), String> {
        let held = self.b.input.held();
        self.send(ev::CLIENT_STATE, &json!({
            "held": held,
            "frontmost_app": null,
            "frames_held": frames_held.then_some("target frame unavailable"),
        }))
    }

    /// Persistent runners have already delivered these local diagnostics.
    pub fn clear_task_diagnostics(&mut self) {
        self.results.clear();
        self.said.clear();
        self.labels.clear();
        self.refusals.clear();
    }

    /// Discard coordinates and AX identifiers for a frame that cannot safely
    /// be shared. Old commands must wait for a newly approved frame.
    fn invalidate_capture_context(&mut self) {
        if !self.frames_held {
            self.b.ax.forget_background_undo();
            self.release_input();
            self.frames.clear();
            self.captured_at.clear();
            self.frame_keeps.clear();
            self.frame_windows.clear();
            self.frame_foregrounds.clear();
            self.tables.clear();
            self.last_table = None;
            if self.companion {
                self.companion_events.push(json!({"type":"companion","kind":"clear"}));
            }
        }
        self.last_jpeg = None;
        self.frames_held = true;
    }

    /// Capture and send one frame if the scope allows it, then the target's
    /// element table (Private mode). Returns whether a frame was sent.
    pub fn capture_once(&mut self) -> Result<bool, String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(false);
        }
        // Live layout first (#748): bounds, windows and input must agree
        // with the OS right now, not with startup coordinates.
        self.b.capture.refresh();
        let display = self.cfg.scope.display();
        let bounds = match self.b.capture.display_bounds(display) {
            Some(bounds) => bounds,
            None if self.cfg.platform.as_deref() == Some("windows") => {
                self.log.push("frame held: shared display is unavailable".into());
                self.invalidate_capture_context();
                return Ok(false);
            }
            None => return Err("unknown display".into()),
        };
        let windows = self.b.capture.windows();
        let plan = match privacy::plan_capture(&self.cfg.scope, bounds, &windows) {
            Ok(p) => p,
            Err(why) => {
                self.log.push(format!("no frame: {why:?}"));
                self.invalidate_capture_context();
                return Ok(false);
            }
        };
        if self.companion && (self.frames.back().is_some_and(|(_, frame)| frame.region != plan.region)
            || self.frame_keeps.back().is_some_and(|(_, keep)| *keep != plan.keep)) {
            self.companion_events.push(json!({"type":"companion","kind":"clear"}));
        }
        // Commands run in this same loop, so every input acknowledged so far
        // was posted before this instant and none during the grab.
        let foreground = if self.cfg.desktop_drive_consent { self.b.input.desktop_drive_foreground().ok() } else { None };
        let captured = self.now();
        let frame = match self.b.capture.grab(display, &plan) {
            Ok(frame) => frame,
            Err(reason) if reason.starts_with("frame held:") || self.cfg.platform.as_deref() == Some("windows") => {
                self.log.push(reason);
                self.invalidate_capture_context();
                return Ok(false);
            }
            Err(reason) => return Err(reason),
        };
        // Secure scanning and WGC can take time. A stop or takeover received
        // during that wait must also prevent sending the just-captured frame.
        self.poll_user()?;
        if self.stopped {
            self.invalidate_capture_context();
            return Ok(false);
        }
        if !self.guard.allow(frame.owner, self.b.probe.as_ref()) {
            self.invalidate_capture_context();
            self.log
                .push(format!("capture stopped: {}", self.guard.tripped().unwrap_or("guard")));
            return Ok(false);
        }
        self.seq += 1;
        let seq = self.seq;
        if self.dynamic_background() || self.cfg.desktop_drive_consent {
            // An action-bearing full-screen frame needs an unambiguous desktop
            // layout on both sides of capture. Never guess if it changed.
            let stable = frame.owner.is_none() && windows.len() <= 2048 && windows == self.b.capture.windows();
            self.frame_windows.push_back((seq, if stable { windows } else { Vec::new() }));
            while self.frame_windows.len() > KEEP_FRAMES { self.frame_windows.pop_front(); }
            if self.cfg.desktop_drive_consent {
                let current = self.b.input.desktop_drive_foreground().ok();
                self.frame_foregrounds.push_back((seq, if stable && foreground == current { current } else { None }));
                while self.frame_foregrounds.len() > KEEP_FRAMES { self.frame_foregrounds.pop_front(); }
            }
        }
        let size = [frame.width, frame.height];
        if self.frame_reuse && !self.frames_held
            && let Some((previous, jpeg, previous_size)) = &self.last_jpeg
            && *previous_size == size && *jpeg == frame.jpeg
            && self.frames.back().is_some_and(|(_, mapping)| mapping.region == plan.region)
            && self.frame_keeps.back().is_some_and(|(_, keep)| *keep == plan.keep)
        {
            self.t.send_binary(media::encode(MediaKind::ScreenReuse, self.now(), seq, &previous.to_be_bytes()))?;
        } else {
            self.t.send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        }
        let private = plan.keep.is_some();
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display,
            scale: frame.width as f64 / plan.region[2],
            changed_rect: None,
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send(ev::FRAME_META, &meta)?;
        // The first full JPEG on recovery can precede the state-clear event.
        // Send another full image on the next capture before reusing it.
        self.last_jpeg = (self.frame_reuse && !self.frames_held).then_some((seq, frame.jpeg, size));
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        self.frame_keeps.push_back((seq, plan.keep));
        self.captured_at.push_back((seq, captured));
        while self.frames.len() > KEEP_FRAMES {
            self.frames.pop_front();
            self.frame_keeps.pop_front();
            self.captured_at.pop_front();
        }
        self.frames_held = false;
        if let Some(target) = self.binding() {
            self.send_table(target, seq, plan.region, size)?;
        }
        Ok(true)
    }

    fn send_table(&mut self, target: TargetBinding, seq: u32, region: [f64; 4], size: [u32; 2]) -> Result<(), String> {
        let tree = self.b.ax.tree(target, region, size)?;
        let (elements, truncated) = privacy::element_table(&tree, target, size);
        if self.last_table.as_ref() == Some(&(elements.clone(), size))
            && let Some((table, _)) = self.tables.back()
        {
            let table = table.clone();
            return self.send(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: None,
                    truncated: None,
                    unchanged: Some(true),
                },
            );
        }
        self.table_serial += 1;
        let table = format!("t{}", self.table_serial);
        self.tables.push_back((table.clone(), elements.clone()));
        while self.tables.len() > KEEP_TABLES {
            self.tables.pop_front();
        }
        self.last_table = Some((elements.clone(), size));
        self.send(
            ev::AX_ELEMENTS,
            &AxElements {
                table,
                frame_seq: seq,
                frame: size,
                elements: Some(elements),
                truncated: truncated.then_some(true),
                unchanged: None,
            },
        )
    }

    /// Receive and handle at most one message, and carry on after a `wait`
    /// that is over. Returns early when a `wait` ends before `timeout`.
    pub fn pump(&mut self, timeout: Duration) -> Result<Option<BrainEvent>, String> {
        if self.confirmation.as_ref().is_some_and(|(_, deadline)| Instant::now() >= *deadline) {
            self.deny_confirmation()?;
        }
        let left = |t: Instant| t.saturating_duration_since(Instant::now());
        let timeout = self.wake.map_or(timeout, |t| timeout.min(left(t)));
        let text = match self.t.recv(timeout)? {
            // Only when nothing has arrived: a stop already sent comes first.
            None => return self.run_queue().map(|_| None),
            Some(Incoming::Binary(_)) => return Ok(None), // agent voice: not in this skeleton
            Some(Incoming::Closed) => return Err(closed(self.t.close_reason())),
            Some(Incoming::Text(t)) => t,
        };
        let event = BrainEvent::parse(&text)?;
        self.handle(&event)?;
        Ok(Some(event))
    }

    fn handle(&mut self, event: &BrainEvent) -> Result<(), String> {
        match event {
            BrainEvent::SessionCreated(c) => {
                if self.session.is_none() {
                    self.session = Some(c.session.clone());
                    self.seen_commands.clear();
                }
            }
            BrainEvent::Label(l) => {
                if l.label == "Steering" {
                    self.prepare_steering()?;
                    self.steering_announced = true;
                }
                if matches!(l.label.as_str(), "Paused" | "Listening") {
                    self.deny_confirmation()?;
                    // The task ended. As on macOS, what is left never runs and
                    // nothing stays held; the brain forgets its holds here too.
                    self.queue.clear();
                    self.wake = None;
                    self.release_input();
                    self.steering_pending = false;
                    self.steering_announced = false;
                }
                self.labels.push(l.label.clone());
            }
            BrainEvent::Say(s) => self.said.push(s.text.clone()),
            BrainEvent::Error(e) => {
                if e.code == "bad_event" {
                    // Recover a rejected reference with a complete image.
                    self.last_jpeg = None;
                }
                self.log.push(format!("brain error {}: {}", e.code, e.message));
            }
            BrainEvent::Commands(c) => {
                for cmd in &c.cmds {
                    if self.seen_commands.contains(&cmd.cmd_id) {
                        continue;
                    }
                    self.seen_commands.push_back(cmd.cmd_id.clone());
                    if self.seen_commands.len() > SEEN_COMMANDS {
                        self.seen_commands.pop_front();
                    }
                    self.queue.push_back(cmd.clone());
                }
                self.run_queue()?;
            }
            BrainEvent::ConfirmRequest(r) => {
                if self.companion {
                    self.deny_confirmation()?;
                    let can_confirm = !self.stopped && !self.steering_pending && self.guard.tripped().is_none()
                        && matches!(self.cfg.mode, Mode::Background | Mode::Drive)
                        && (self.cfg.mode != Mode::Drive || self.cfg.drive_consent)
                        && r.countdown_s.is_finite() && r.countdown_s > 0.0;
                    if can_confirm {
                        self.confirmation = Some((r.confirm_id.clone(), Instant::now() + Duration::from_secs_f64(r.countdown_s.min(10.0))));
                        return Ok(());
                    }
                }
                let approved = !self.companion && self.cfg.confirm == ConfirmPolicy::Approve && !self.stopped;
                self.log.push(format!("confirm {:?}: {}", approved, r.summary));
                self.send(
                    ev::CONFIRM_REPLY,
                    &ConfirmReply {
                        confirm_id: r.confirm_id.clone(),
                        approved,
                    },
                )?;
            }
            BrainEvent::AxQuery(q) => {
                // Only the bound target's elements; without one, nothing (no other app is read).
                let (elements, frame) = match (self.binding(), self.frames.back().map(|(_, m)| *m)) {
                    (Some(target), Some(m)) => {
                        let tree = self.b.ax.tree(target, m.region, m.frame)?;
                        (privacy::element_table(&tree, target, m.frame).0, Some(m.frame))
                    }
                    _ => (Vec::new(), None),
                };
                let app = match &self.cfg.scope {
                    CaptureScope::Private { name, .. } => Some(name.clone()),
                    CaptureScope::FullScreen { .. } => None,
                };
                self.send(
                    ev::AX_RESULT,
                    &AxResult {
                        query_id: q.query_id.clone(),
                        app,
                        elements,
                        frame,
                    },
                )?;
            }
            BrainEvent::SafetyStarted(s) if self.companion => {
                if let Some(target) = &s.target {
                    let _ = self.companion_mark(s.frame_seq, "safety-preview", &s.cmd_id, "", "", &[[target.x, target.y]], None, 10_000);
                }
            }
            BrainEvent::SafetyFinished(s) if self.companion && (s.withdrawn == Some(true) || s.outcome == Some(brain::SafetyOutcome::Block)) => {
                self.companion_events.push(json!({"type":"companion","kind":"safety-clear","id":s.cmd_id}));
            }
            BrainEvent::Ink(i) if self.companion => { let _ = self.ink(i); }
            BrainEvent::TaskUpdated(t) if t.state == "active" && self.steering_announced => {
                self.steering_pending = false;
                self.steering_announced = false;
            }
            BrainEvent::TaskUpdated(_) | BrainEvent::Other(_) | BrainEvent::SafetyStarted(_) | BrainEvent::SafetyFinished(_) | BrainEvent::Ink(_) => {}
        }
        Ok(())
    }

    /// Run queued commands up to a `wait` that is not over, and send their
    /// results. It never sleeps: frames, queries and stop go on meanwhile.
    fn run_queue(&mut self) -> Result<(), String> {
        while let Some(c) = self.queue.front().cloned() {
            // The user moves first: a takeover or Esc twice since the last
            // command NACKs the rest, which then never run.
            if self.poll_user()? != Decision::Ignore {
                break;
            }
            if let Ok(Line::Wait { ms }) = lines::parse(&c.line)
                && !self.stopped && !self.steering_pending
            {
                let now = Instant::now();
                if now < *self.wake.get_or_insert(now + Duration::from_millis(ms)) {
                    break;
                }
                self.wake = None;
            }
            let result = self.execute(&c);
            if self.companion && self.cfg.mode != Mode::Guide {
                self.companion_events.push(json!({"type":"companion","kind":"safety-clear","id":c.cmd_id}));
            }
            self.finished.push(result);
            self.queue.pop_front();
        }
        self.send_results()
    }

    fn send_results(&mut self) -> Result<(), String> {
        if self.finished.is_empty() {
            return Ok(());
        }
        let results = std::mem::take(&mut self.finished);
        self.results.extend(results.iter().cloned());
        self.send(ev::COMMAND_RESULTS, &CommandResults { results })
    }

    fn execute(&mut self, c: &WireCommand) -> CommandResult {
        let outcome = if self.steering_pending {
            Err("bad_command: superseded by user correction".into())
        } else { self.run(c) };
        let at = self.now();
        match outcome {
            Ok(observed) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(observed),
            },
            Err(error) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(error),
                observed: None,
            },
        }
    }

    fn companion_mark(&mut self, seq: Option<u32>, kind: &str, id: &str, shape: &str, label: &str,
        points: &[[f64; 2]], rect: Option<[f64; 4]>, ttl: u64) -> Result<(), String> {
        if self.stopped || self.guard.tripped().is_some() { return Err("overlay stopped".into()); }
        let (seq, mapping) = match seq {
            Some(seq) => self.frames.iter().find(|(s, _)| *s == seq),
            None => self.frames.back(),
        }.ok_or("no_frame_mapping")?;
        if self.cfg.platform.as_deref() == Some("windows")
            && self.captured_at.iter().any(|(id, at)| id == seq && self.now() - *at > MAX_WINDOWS_FRAME_AGE) {
            return Err("stale overlay frame".into());
        }
        let prior = self.frame_keeps.iter().find(|(s, _)| s == seq).ok_or("no_frame_mapping")?;
        self.b.capture.refresh();
        let display = self.cfg.scope.display();
        let bounds = self.b.capture.display_bounds(display).ok_or("unknown display")?;
        let current = privacy::plan_capture(&self.cfg.scope, bounds, &self.b.capture.windows()).map_err(|_| "overlay target unavailable")?;
        if current.region != mapping.region || current.keep != prior.1 { return Err("stale overlay target".into()); }
        let keep = current.keep.unwrap_or_else(|| vec![current.region]);
        if keep.len() > 8 { return Err("too many overlay target windows".into()); }
        let map = |p: [f64; 2]| -> Result<[f64; 2], String> {
            if !p.iter().all(|v| v.is_finite()) { return Err("invalid overlay point".into()); }
            let (x, y) = mapping.to_global(p[0].round() as i64, p[1].round() as i64)?;
            if !keep.iter().any(|r| x >= r[0] && x < r[0]+r[2] && y >= r[1] && y < r[1]+r[3]) {
                return Err("overlay point outside target".into());
            }
            Ok([x,y])
        };
        let points = points.iter().copied().map(map).collect::<Result<Vec<_>, _>>()?;
        let rect = if let Some([x,y,w,h]) = rect {
            if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 { return Err("invalid overlay rectangle".into()); }
            let p = map([x,y])?;
            let q = map([x+w,y+h])?;
            Some([p[0],p[1],q[0]-p[0],q[1]-p[1]])
        } else { None };
        self.companion_events.push(json!({"type":"companion","kind":kind,"id":id,"shape":shape,
            "label":label.chars().filter(|c| !c.is_control()).take(160).collect::<String>(),
            "points":points,"rect":rect,"clip":keep,"ttl_ms":ttl.clamp(100,30_000)}));
        Ok(())
    }

    fn guide(&mut self, c: &WireCommand) -> Option<Result<(), String>> {
        let mut args = c.line.split_whitespace();
        let verb = args.next()?;
        let seq = c.frame_seq.or(c.seq);
        if !matches!(verb, "point" | "circle" | "arrow" | "highlight" | "clear") { return None; }
        Some((|| {
            if c.mode.is_some_and(|m| m != Mode::Guide) { return Err("wrong overlay mode".into()); }
            if verb == "clear" {
                self.companion_events.push(json!({"type":"companion","kind":"clear"}));
                return Ok(());
            }
            let number = |a: Option<&str>| -> Result<f64,String> { a.ok_or("missing coordinate")?.parse().map_err(|_| "invalid coordinate".into()) };
            let first = args.next().ok_or("missing coordinate")?;
            let (x,y) = if verb == "point" && first.starts_with('#') {
                let el = c.element.as_ref().ok_or("no element reference")?;
                if first[1..].parse::<u32>().ok() != Some(el.n) { return Err("element mismatch".into()); }
                let element = self.tables.iter().find(|(id,_)| id == &el.table).and_then(|(_, elements)| elements.iter().find(|e| e.n == Some(el.n))).ok_or("unknown element")?;
                (element.x as f64 + element.w as f64 / 2.0, element.y as f64 + element.h as f64 / 2.0)
            } else { (number(Some(first))?,number(args.next())?) };
            let (shape, points, rect) = match verb {
                "point" => ("point", vec![[x,y]], None),
                "circle" => { let r = number(args.next())?; ("circle", vec![], Some([x-r,y-r,2.0*r,2.0*r])) },
                "arrow" => ("arrow", vec![[x,y],[number(args.next())?,number(args.next())?]], None),
                _ => ("highlight", vec![], Some([x,y,number(args.next())?,number(args.next())?])),
            };
            let label = args.collect::<Vec<_>>().join(" ");
            self.companion_mark(seq, if verb == "point" { "point" } else { "draw" }, &c.cmd_id, shape, label.trim_matches('"'), &points, rect, 6000)
        })())
    }

    fn ink(&mut self, i: &brain::InkDraw) -> Result<(), String> {
        use brain::InkShape::*;
        if i.shape == Clear {
            self.companion_events.push(json!({"type":"companion","kind":"clear"}));
            return Ok(());
        }
        let n = |key: &str| i.params.get(key).and_then(Value::as_f64).ok_or("invalid ink coordinate");
        let (shape, points, rect) = match i.shape {
            Circle => { let (x,y,r)=(n("x")?,n("y")?,n("r")?); ("circle",vec![],Some([x-r,y-r,2.0*r,2.0*r])) },
            Rect => ("box",vec![],Some([n("x")?,n("y")?,n("w")?,n("h")?])),
            Arrow | Line => (if i.shape == Arrow {"arrow"} else {"line"},vec![[n("x1")?,n("y1")?],[n("x2")?,n("y2")?]],None),
            Text => ("text",vec![[n("x")?,n("y")?]],None),
            Clear => unreachable!(),
        };
        let label = i.params.get("text").and_then(Value::as_str).unwrap_or("");
        let id = format!("ink-{}-{}", self.seq, self.ids);
        self.companion_mark(None,"draw",&id,shape,label,&points,rect,i.ttl_ms.unwrap_or(6000))
    }

    fn visible_in(windows: &[privacy::WindowInfo], target: TargetBinding, region: [f64; 4]) -> bool {
        windows.iter().any(|window| {
            let [x,y,w,h] = window.rect;
            window.owner == target && window.on_screen && x < region[0] + region[2] && x+w > region[0]
                && y < region[1] + region[3] && y+h > region[1]
        })
    }

    fn live_background_target(&mut self, target: TargetBinding) -> bool {
        self.b.probe.start_time(target.pid) == Some(target.start_time)
            && self.b.input.background_target_valid(target)
    }

    fn resolve_background_target(&mut self, cmd: &WireCommand, line: &Line) -> Result<TargetBinding, String> {
        if line.is_element() { return Err("background element tables require Private mode".into()); }
        let seq = cmd.frame_seq.or(cmd.seq).ok_or("no_frame_mapping")?;
        let mapping = self.frames.iter().find(|(id, _)| *id == seq).map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let windows = &self.frame_windows.iter().find(|(id, _)| *id == seq).ok_or("stale_target")?.1;
        if windows.is_empty() { return Err("stale_target: screen layout unavailable".into()); }
        let target = if let Some((x,y)) = line.point() {
            let mut points = vec![mapping.to_global(x,y)?];
            if let Line::Drag { x2, y2, .. } = line { points.push(mapping.to_global(*x2,*y2)?); }
            let mut target = None;
            for (x,y) in points {
                let expected = windows.iter().find(|w| {
                    let [left,top,width,height] = w.rect;
                    w.on_screen && x >= left && x < left+width && y >= top && y < top+height
                }).map(|w| w.owner).ok_or("no_target_app")?;
                let live = self.b.input.background_target_at(x,y)?;
                if live != expected || target.is_some_and(|old| old != live) { return Err("stale_target: point ownership changed or gesture spans apps".into()); }
                target = Some(live);
            }
            target.ok_or("no_target_app")?
        } else {
            self.action_target.ok_or("no_target_app: point at or open an app first")?
        };
        if !Self::visible_in(windows, target, mapping.region) || !self.live_background_target(target) {
            return Err("stale_target: app is no longer available".into());
        }
        self.b.capture.refresh();
        if self.b.capture.display_bounds(self.cfg.scope.display()) != Some(mapping.region)
            || !Self::visible_in(&self.b.capture.windows(), target, mapping.region) {
            return Err("stale_target: app or shared display changed".into());
        }
        if self.action_target != Some(target) {
            if !self.b.input.held().is_empty() { return Err("target_changed: release held input before switching apps".into()); }
            if let Some(old) = self.action_target { let _ = self.b.ax.background_text(old, BackgroundText::Clear); }
            self.action_target = Some(target);
        }
        Ok(target)
    }

    /// For a global Desktop Drive command, independently bind the observed
    /// frame point/foreground to a live eligible app. A change requires a
    /// fresh frame before the native SendInput backend can post anything.
    fn desktop_drive_target(&mut self, c: &WireCommand, line: &Line) -> Result<Option<TargetBinding>, String> {
        if matches!(line, Line::Release { .. }) { return Ok(None); }
        let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
        let mapping = self.frames.iter().find(|(id, _)| *id == seq).map(|(_, mapping)| *mapping).ok_or("no_frame_mapping")?;
        self.b.capture.refresh();
        if self.b.capture.display_bounds(self.cfg.scope.display()) != Some(mapping.region) {
            return Err("stale_target: shared desktop topology changed".into());
        }
        let windows = &self.frame_windows.iter().find(|(id, _)| *id == seq).ok_or("stale_target: desktop frame unavailable")?.1;
        if windows.is_empty() { return Err("stale_target: desktop layout unavailable".into()); }
        if let Some((x,y)) = line.point() {
            let mut points = vec![mapping.to_global(x,y)?];
            if let Line::Drag { x2, y2, .. } = line { points.push(mapping.to_global(*x2,*y2)?); }
            let mut target = None;
            for (x,y) in points {
                if !self.b.capture.desktop_drive_point_allowed(x,y) { return Err("secure_target: point is masked or unavailable".into()); }
                let expected = windows.iter().find(|w| {
                    let [left,top,width,height] = w.rect;
                    w.on_screen && x >= left && x < left+width && y >= top && y < top+height
                }).map(|w| w.owner).ok_or("off_target_window: no eligible app at desktop point")?;
                let live = self.b.input.desktop_drive_target_at(x,y)?;
                if live != expected || target.is_some_and(|old| old != live) {
                    return Err("stale_target: desktop point changed or gesture spans apps".into());
                }
                target = Some(live);
            }
            return Ok(target);
        }
        let expected = self.frame_foregrounds.iter().find(|(id, _)| *id == seq).and_then(|(_, target)| *target)
            .ok_or("stale_target: no verified foreground from the desktop frame")?;
        if self.b.input.desktop_drive_foreground()? != expected {
            return Err("stale_target: foreground changed; capture a fresh frame".into());
        }
        Ok(Some(expected))
    }

    fn run(&mut self, c: &WireCommand) -> Result<Value, String> {
        if self.stopped {
            return Err("bad_command: stopped by the user".into());
        }
        if self.companion && self.cfg.mode == Mode::Guide && let Some(result) = self.guide(c) {
            return result.map(|_| json!({"via":"overlay"}));
        }
        let line = lines::parse(&c.line).map_err(|e| format!("bad_command: {e}"))?;
        if !line.posts_input() {
            if self.dynamic_background() && let Some(target) = self.action_target {
                let _ = self.b.ax.background_text(target, BackgroundText::Clear);
            }
            return Ok(json!({ "via": "noop" }));
        }
        let dynamic = self.dynamic_background();
        safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, self.binding().is_some() || dynamic)?;
        if self.cfg.mode == Mode::Drive && self.cfg.platform.as_deref() == Some("windows")
            && self.binding().is_none() && !self.cfg.desktop_drive_consent
        {
            return Err("bad_command: desktop Drive needs explicit consent".into());
        }
        if self.frames_held && !matches!(&line, Line::Release { .. }) {
            return Err("stale_target: capture is held".into());
        }
        if self.cfg.platform.as_deref() == Some("windows") && !matches!(&line, Line::Release { .. })
            && let Some(seq) = c.frame_seq.or(c.seq)
            && self.captured_at.iter().any(|(id, at)| *id == seq && self.now() - *at > MAX_WINDOWS_FRAME_AGE)
        {
            return Err("stale_target: refresh the screen before acting".into());
        }
        if let Line::Open { target } = &line {
            if self.cfg.desktop_drive_consent {
                let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
                let mapping = self.frames.iter().find(|(id, _)| *id == seq).map(|(_, mapping)| *mapping).ok_or("no_frame_mapping")?;
                self.b.capture.refresh();
                if self.b.capture.display_bounds(self.cfg.scope.display()) != Some(mapping.region) {
                    return Err("stale_target: shared desktop topology changed".into());
                }
            }
            if self.cfg.platform.as_deref() == Some("windows")
                && let Some(seq) = c.frame_seq.or(c.seq)
                && !self.frames.iter().any(|(id, _)| *id == seq)
            {
                return Err("no_frame_mapping".into());
            }
            return self.open(target);
        }
        if matches!(&line, Line::Release { key } if key == "all") {
            if self.cfg.mode == Mode::DryRun {
                return Ok(json!({ "via": "dry-run", "planned": ["release all"] }));
            }
            let released = self.release(false);
            return Ok(json!({ "via": "hid-events", "released": released }));
        }
        if self.cfg.desktop_drive_consent && matches!(&line, Line::Release { .. }) {
            // Release has no frame coordinate and may never strand input if
            // the shared desktop/layout or foreground is temporarily held.
            let events = plan::plan(&line, &Mapping { region: [0.0,0.0,1.0,1.0], frame: [1,1] })?;
            return match self.b.input.post(&events, self.cfg.mode, None) {
                Ok(via) => Ok(json!({"via":via})),
                Err(error) => { self.release_input(); Err(error) }
            };
        }
        let target = if dynamic {
            match self.resolve_background_target(c, &line) {
                Ok(target) => Some(target),
                Err(error) => { self.release_input(); return Err(error); }
            }
        } else if self.cfg.desktop_drive_consent {
            match self.desktop_drive_target(c, &line) {
                Ok(target) => target,
                Err(error) => { self.release_input(); return Err(error); }
            }
        } else { self.binding() };
        if self.cfg.mode == Mode::Background && let Some(target) = target {
            let operation = match &line {
                Line::Press { keys } if keys.len() == 2
                    && keys.iter().any(|k| k.eq_ignore_ascii_case("a"))
                    && keys.iter().any(|k| matches!(k.to_ascii_lowercase().as_str(), "ctrl" | "control"))
                    && self.b.input.held().is_empty() => BackgroundText::SelectAll,
                Line::Press { keys } if self.cfg.platform.as_deref() == Some("windows") && keys.len() == 2
                    && keys.iter().any(|k| k.eq_ignore_ascii_case("z"))
                    && keys.iter().any(|k| matches!(k.to_ascii_lowercase().as_str(), "ctrl" | "control")) => {
                    if !self.b.input.held().is_empty() { return Err("undo_unavailable: input is held".into()); }
                    BackgroundText::Undo
                }
                Line::Type { text } => BackgroundText::Type(text),
                Line::TypeElement { .. } => BackgroundText::ElementType,
                _ => BackgroundText::Clear,
            };
            let undo = matches!(operation, BackgroundText::Undo);
            if matches!(operation, BackgroundText::SelectAll | BackgroundText::Type(_) | BackgroundText::Undo) {
                let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
                if !self.frames.iter().any(|(s, _)| *s == seq) {
                    return Err("no_frame_mapping".into());
                }
            }
            if let Some(outcome) = self.b.ax.background_text(target, operation) {
                if outcome.is_err() && dynamic { self.release_input(); }
                return outcome.map(|via| json!({ "via": via }));
            }
            // Exact undo is never a posted Ctrl+Z shortcut when the native
            // reversible edit is missing or the backend does not claim it.
            if undo { return Err("undo_unavailable: no verified native edit".into()); }
        }
        if line.is_element() {
            return self.run_element(c, &line);
        }
        let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
        let mapping = self
            .frames
            .iter()
            .find(|(s, _)| *s == seq)
            .map(|(_, m)| *m)
            .ok_or("no_frame_mapping")?;
        let events = plan::plan(&line, &mapping)?;
        if self.cfg.mode == Mode::DryRun {
            let planned: Vec<String> = events.iter().map(ToString::to_string).collect();
            return Ok(json!({ "via": "dry-run", "planned": planned }));
        }
        if self.cfg.platform.as_deref() == Some("windows") && self.cfg.mode == Mode::Background {
            // Raw input has no exact native reversible outcome. Do not let an
            // earlier operation be mistaken for an undo of this input.
            self.b.ax.forget_background_undo();
        }
        match self.b.input.post(&events, self.cfg.mode, target) {
            Ok(via) => Ok(json!({ "via": via })),
            Err(e) => {
                // Part of the events may have gone out: let go of anything
                // the agent still holds before reporting the failure.
                let released = self.release_input();
                if !released.is_empty() {
                    self.log.push(format!("released after a failed post: {released:?}"));
                }
                if self.cfg.platform.as_deref() == Some("windows")
                    && self.cfg.mode == Mode::Background
                    && e == "off_target_window"
                    && let Some(hint) = refusal_hint(&events)
                {
                    self.refusals.push(InputRefusal {
                        cmd_id: c.cmd_id.clone(),
                        hint,
                    });
                }
                Err(e)
            }
        }
    }

    /// Let go of every key and button the agent holds (drive mode), as a stop
    /// does: a held mouse button goes back to where it went down first.
    /// Returns the names released; a failure is logged, never fatal.
    pub fn release_input(&mut self) -> Vec<String> {
        let released = self.release(true);
        self.action_target = None;
        released
    }

    fn release(&mut self, back: bool) -> Vec<String> {
        if self.cfg.mode.posts_nothing() {
            return Vec::new();
        }
        if self.cfg.mode == Mode::Background && let Some(target) = self.action_binding() {
            let _ = self.b.ax.background_text(target, BackgroundText::Clear);
        }
        let res = if back {
            self.b.input.let_go()
        } else {
            self.b.input.release_all()
        };
        match res {
            Ok(names) => names,
            Err(e) => {
                self.log.push(format!("release failed: {e}"));
                Vec::new()
            }
        }
    }

    /// The OS user-input monitor, polled between brain messages and before
    /// every command.
    pub fn set_user_monitor(&mut self, monitor: UserMonitor) {
        self.monitor = Some(monitor);
    }

    /// Feed everything the user did since the last poll to the session.
    /// Returns the strongest decision (KillAll over Interrupt over Ignore).
    pub fn poll_user(&mut self) -> Result<Decision, String> {
        let events = match self.monitor.as_mut() {
            Some(m) => m(),
            None => return Ok(Decision::Ignore),
        };
        let mut strongest = Decision::Ignore;
        for e in events {
            match self.on_user_event(e)? {
                Decision::KillAll => strongest = Decision::KillAll,
                Decision::Interrupt if strongest == Decision::Ignore => strongest = Decision::Interrupt,
                _ => {}
            }
        }
        Ok(strongest)
    }

    /// `open "name"`: no input events. A session with a target app opens only
    /// that app (`Notepad` is `notepad.exe`). Dry-run plans it; the clients
    /// have no launcher yet, so acting says so instead of acknowledging it.
    fn open(&mut self, name: &str) -> Result<Value, String> {
        let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
        if let CaptureScope::Private { name: target, .. } = &self.cfg.scope
            && app(name) != app(target)
        {
            return Err("off_target_app".into());
        }
        if self.cfg.mode == Mode::DryRun {
            return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
        }
        let private = self.binding();
        if self.cfg.mode == Mode::Background {
            // Do not retain keys or selection across a named app switch.
            self.release_input();
            if self.cfg.platform.as_deref() == Some("windows") {
                self.b.ax.forget_background_undo();
            }
        }
        let bound = self.b.input.open_app(name, self.cfg.mode, private)?;
        if private.is_some_and(|expected| expected != bound) { return Err("off_target_app".into()); }
        if self.dynamic_background() {
            let region = self.b.capture.display_bounds(self.cfg.scope.display()).ok_or("no display")?;
            let windows = self.b.capture.windows();
            if !Self::visible_in(&windows, bound, region) || !self.live_background_target(bound) {
                return Err("open target is unavailable on the shared display".into());
            }
            self.action_target = Some(bound);
        }
        Ok(json!({"via":"open-app","open":"app"}))
    }

    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<Value, String> {
        let target = self.binding().ok_or("no_target_app")?;
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => unreachable!(),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let (_, table) = self.tables.iter().find(|(t, _)| *t == r.table).ok_or("stale_target")?;
        let el = table.iter().find(|e| e.n == Some(n)).cloned().ok_or("stale_target")?;
        // Re-read: the element must still be there with the same role, name and frame.
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let tree = self.b.ax.tree(target, m.region, m.frame)?;
        let (now, _) = privacy::element_table(&tree, target, m.frame);
        let same = |e: &AxElement| {
            e.role == el.role
                && (
                    e.title.as_ref(),
                    e.label.as_ref(),
                    e.placeholder.as_ref(),
                    e.id.as_ref(),
                ) == (
                    el.title.as_ref(),
                    el.label.as_ref(),
                    el.placeholder.as_ref(),
                    el.id.as_ref(),
                )
                && (e.x - el.x).abs() <= 1
                && (e.y - el.y).abs() <= 1
                && (e.w - el.w).abs() <= 1
                && (e.h - el.h).abs() <= 1
        };
        let current = now.into_iter().find(same).ok_or("stale_target")?;
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => unreachable!(),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        // Background mode must not steal foreground focus (#747): a Focus
        // action (or Press on a text field, which focuses) is refused
        // recoverably so the planner can use coordinates or ask for Drive.
        // Dry-run above already planned it without posting anything.
        if self.cfg.mode == Mode::Background
            && (matches!(action, AxAction::Focus)
                || (matches!(action, AxAction::Press)
                    && matches!(current.role.as_str(), "field" | "combobox" | "document")))
        {
            return Err(
                "background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode"
                    .into(),
            );
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        let via = self.b.ax.act(target, &current, &action)?;
        Ok(json!({ "via": via, "element": read_back }))
    }

    /// Feed one user input event from the OS monitor. Esc twice stops the
    /// session for good; other user input NACKs what is in flight.
    ///
    /// Takeover follows the macOS client: it applies while commands are in
    /// flight or the agent holds a key or button, and not in background or
    /// guide mode (the user keeps working elsewhere there). Esc twice applies
    /// in every mode. Both let go of whatever the agent holds.
    pub fn on_user_event(&mut self, e: UserEvent) -> Result<Decision, String> {
        let interrupts = !matches!(self.cfg.mode, Mode::Background | Mode::Guide);
        let busy = interrupts && (!self.queue.is_empty() || !self.b.input.held().is_empty());
        let d = self.arbiter.observe(e, busy);
        match d {
            Decision::Ignore => Ok(d),
            Decision::Interrupt => {
                self.interrupt_pending(NackScope::UserInput)?;
                Ok(d)
            }
            Decision::KillAll => {
                self.stop_now()?;
                Ok(d)
            }
        }
    }

    /// Stop the session immediately, using the same terminal path as Esc twice.
    ///
    /// This is the shell/runner entry point for a kill-switch stop: it marks
    /// the session stopped, releases every held input, refuses queued commands,
    /// and reports the existing escape NACK and command results when the
    /// transport is available. Repeating it is safe and does not duplicate
    /// protocol messages.
    pub fn stop_now(&mut self) -> Result<(), String> {
        self.b.ax.forget_background_undo();
        if self.companion { self.companion_events.push(json!({"type":"companion","kind":"clear"})); }
        if self.stopped {
            let _ = self.release_input();
            return self.deny_confirmation();
        }
        self.stopped = true;
        self.arbiter.kill.trigger("stop requested");
        let stopped = self.interrupt_pending(NackScope::Escape);
        let denied = self.deny_confirmation();
        stopped.and(denied)
    }

    fn interrupt_pending(&mut self, scope: NackScope) -> Result<(), String> {
        let released = self.release_input();
        self.wake = None;
        let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
        let at = self.now();
        self.finished.extend(cmd_ids.iter().map(|id| CommandResult {
            cmd_id: id.clone(),
            ok: false,
            at,
            error: Some("bad_command: interrupted by the user".into()),
            observed: None,
        }));
        let nack = InputNack {
            scope,
            cmd_ids,
            released,
        };
        let nack_result = self.send(ev::INPUT_NACK, &nack);
        let results_result = self.send_results();
        nack_result.and(results_result)
    }

    /// `client.state` with the pointer and held keys. `frontmost` is the
    /// frontmost app instance; only the target's name is ever sent.
    pub fn send_state(
        &mut self,
        held: Vec<String>,
        pointer: Point,
        frontmost: Option<TargetBinding>,
    ) -> Result<(), String> {
        let state = ClientState {
            held,
            frontmost_app: privacy::frontmost_for_wire(frontmost, &self.cfg.scope),
            pointer,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
        };
        self.send(ev::CLIENT_STATE, &state)
    }

    /// The CLI prints these once at exit, after releasing input.
    pub fn refusal_hints(&self) -> impl Iterator<Item = String> + '_ {
        self.refusals.iter().map(|r| format!("{}: {}", r.cmd_id, r.hint))
    }
}

/// Exit, an error or a panic: never leave a key or button down.
impl<T: Transport> Drop for Client<T> {
    fn drop(&mut self) {
        let _ = self.release_input();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_drive_requires_fresh_point_and_foreground_owner_and_never_posts_without_consent() {
        use crate::backend::Input;
        use crate::fakes::{self, FakeCapture};
        use crate::privacy::WindowInfo;
        use crate::plan::PlannedEvent;
        use crate::transport::mem_pair;
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        struct DesktopInput {
            inner: Box<dyn Input>,
            left: Rc<Cell<TargetBinding>>,
            right: TargetBinding,
            foreground: Rc<Cell<TargetBinding>>,
            posted: Rc<RefCell<Vec<TargetBinding>>>,
        }
        impl Input for DesktopInput {
            fn name(&self) -> &'static str { "desktop fixture" }
            fn desktop_drive_target_at(&mut self, x: f64, _: f64) -> Result<TargetBinding,String> {
                Ok(if x < 0.0 { self.left.get() } else { self.right })
            }
            fn desktop_drive_foreground(&mut self) -> Result<TargetBinding,String> { Ok(self.foreground.get()) }
            fn post(&mut self, events: &[PlannedEvent], mode: Mode, target: Option<TargetBinding>) -> Result<&'static str,String> {
                if let Some(target) = target { self.posted.borrow_mut().push(target); }
                self.inner.post(events,mode,target)
            }
            fn open_app(&mut self, _: &str, _:Mode, _:Option<TargetBinding>) -> Result<TargetBinding,String> { Ok(self.right) }
        }
        let alpha = TargetBinding { pid: 40, start_time: 1 };
        let beta = TargetBinding { pid: 41, start_time: 1 };
        let left = Rc::new(Cell::new(alpha));
        let foreground = Rc::new(Cell::new(alpha));
        let posted = Rc::new(RefCell::new(Vec::new()));
        let mut capture = FakeCapture::new();
        capture.display.origin = [-640.0, 0.0];
        capture.windows = vec![WindowInfo { owner: alpha, rect: [-640.0,0.0,640.0,800.0], on_screen: true },
            WindowInfo { owner: beta, rect: [0.0,0.0,640.0,800.0], on_screen: true }];
        let (mut backends, _) = fakes::backends(None);
        backends.capture = Box::new(capture);
        backends.input = Box::new(DesktopInput { inner: backends.input, left: left.clone(), right: beta,
            foreground: foreground.clone(), posted: posted.clone() });
        let (end, _brain) = mem_pair();
        let mut cfg = ClientConfig::new("freefall-windows/test");
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        let mut client = Client::new(cfg, end, backends);
        let command = |line: &str, seq: Option<u32>| serde_json::from_value::<WireCommand>(json!({"cmd_id":"cmd", "line":line,"frame_seq":seq})).unwrap();
        assert!(client.capture_once().unwrap());
        assert!(client.run(&command("click 100 100", Some(1))).unwrap_err().contains("explicit consent"));
        client.cfg.desktop_drive_consent = true;
        assert!(client.start(Duration::ZERO).unwrap_err().contains("owner-proved"));
        assert!(client.run(&command("open \"Beta\"", None)).is_err());
        assert!(client.capture_once().unwrap());
        assert!(client.run(&command("click 100 100", Some(2))).is_ok());
        assert!(client.run(&command("click 900 100", Some(2))).is_ok());
        assert!(client.run(&command("drag 100 100 900 100", Some(2))).is_err());
        assert!(client.run(&command("type \"alpha\"", Some(2))).is_ok());
        foreground.set(beta);
        assert!(client.run(&command("type \"wrong\"", Some(2))).is_err());
        left.set(beta);
        assert!(client.run(&command("click 100 100", Some(2))).is_err());
        left.set(alpha);
        assert!(client.capture_once().unwrap());
        assert!(client.run(&command("type \"beta\"", Some(3))).is_ok());
        assert!(client.run(&command("open \"Beta\"", Some(3))).is_ok());
        assert_eq!(*posted.borrow(), vec![alpha,beta,alpha,beta]);
        client.invalidate_capture_context();
        assert!(client.run(&command("click 100 100", Some(3))).is_err());
        assert!(client.run(&command("release shift", None)).is_ok());
    }

    #[test]
    fn frame_reuse_negotiates_and_keeps_fresh_capture_sequence() {
        use crate::fakes;
        use crate::transport::mem_pair;

        for negotiated in [false, true] {
            let (backends, _) = fakes::backends(None);
            let (client, mut brain) = mem_pair();
            let mut client = Client::new(ClientConfig::new("freefall-windows/test"), client, backends);
            brain.send_text(json!({
                "type":"session.created","data":{"session":"s", "brain":"fixture","frame_reuse":negotiated}
            }).to_string()).unwrap();
            client.start(Duration::from_millis(100)).unwrap();
            assert!(matches!(brain.recv(Duration::ZERO).unwrap(), Some(Incoming::Text(_))));
            for seq in 1..=5 {
                if seq == 3 {
                    client.invalidate_capture_context();
                }
                assert!(client.capture_once().unwrap());
                let Some(Incoming::Binary(bytes)) = brain.recv(Duration::ZERO).unwrap() else {
                    panic!("expected observation");
                };
                let (kind, _, number, payload) = media::decode(&bytes).unwrap();
                assert_eq!(seq, number);
                if negotiated && matches!(seq, 2 | 5) {
                    assert_eq!(kind, MediaKind::ScreenReuse);
                    assert_eq!(payload, &(seq - 1).to_be_bytes());
                } else {
                    assert_eq!(kind, MediaKind::ScreenFrame);
                    assert_eq!(payload, fakes::FIXTURE_JPEG);
                }
                let Some(Incoming::Text(meta)) = brain.recv(Duration::ZERO).unwrap() else {
                    panic!("expected fresh observation metadata");
                };
                let meta: Value = serde_json::from_str(&meta).unwrap();
                assert_eq!(meta["data"]["seq"], seq);
                assert!(meta["data"]["captured"].is_number());
            }
        }
    }

    #[test]
    fn privacy_hold_invalidates_old_action_context_and_recovers_only_on_fresh_frame() {
        use crate::backend::{Capture, Frame};
        use crate::fakes;
        use crate::privacy::{CapturePlan, WindowInfo};
        use crate::transport::mem_pair;
        use std::cell::Cell;
        use std::rc::Rc;

        struct CaptureWithHold { source: Box<dyn Capture>, held: Rc<Cell<bool>> }
        impl Capture for CaptureWithHold {
            fn displays(&self) -> Vec<DisplayInfo> { self.source.displays() }
            fn display_bounds(&self, display: u32) -> Option<[f64; 4]> { self.source.display_bounds(display) }
            fn windows(&self) -> Vec<WindowInfo> { self.source.windows() }
            fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
                if self.held.get() { return Err("frame held: test secure control".into()); }
                self.source.grab(display, plan)
            }
        }
        let target = TargetBinding { pid: 42, start_time: 1 };
        let (mut backends, handles) = fakes::backends(Some(target));
        let held = Rc::new(Cell::new(false));
        backends.capture = Box::new(CaptureWithHold { source: backends.capture, held: held.clone() });
        let (client, _brain) = mem_pair();
        let mut cfg = ClientConfig::new("test");
        cfg.platform = Some("windows".into());
        cfg.mode = Mode::Background;
        cfg.scope = CaptureScope::Private { display: 1, binding: target, name: "fixture".into() };
        let mut c = Client::new(cfg, client, backends);
        assert!(c.capture_once().unwrap());
        let cmd = |seq| serde_json::from_value::<WireCommand>(json!({"cmd_id":"click", "line":"click 10 10", "frame_seq":seq})).unwrap();
        c.captured_at[0].1 = -MAX_WINDOWS_FRAME_AGE - 1.0;
        assert!(c.run(&cmd(1)).unwrap_err().contains("refresh the screen"));
        held.set(true);
        assert!(!c.capture_once().unwrap());
        assert!(c.frames.is_empty() && c.tables.is_empty() && c.last_table.is_none());
        assert!(c.run(&cmd(1)).unwrap_err().contains("capture is held"));
        held.set(false);
        assert!(c.capture_once().unwrap());
        assert!(c.run(&cmd(1)).is_err());
        assert!(c.run(&cmd(2)).is_ok());
        assert!(!handles.posted.borrow().is_empty());
    }

    #[test]
    fn a_refusal_hint_needs_one_unambiguous_input_family() {
        use crate::lines::parse;
        use crate::plan::plan;
        let m = Mapping {
            region: [0.0, 0.0, 10.0, 10.0],
            frame: [10, 10],
        };
        let planned = |l: &str| plan(&parse(l).unwrap(), &m).unwrap();
        assert_eq!(refusal_hint(&planned("click 1 1")), Some(POINTER_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned(r#"type "x""#)), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("press a")), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("wait 10")), None, "sleeps only");
        assert_eq!(refusal_hint(&[]), None, "nothing to post");
        let mixed = [planned("click 1 1"), planned("press a")].concat();
        assert_eq!(refusal_hint(&mixed), None, "both families: no guess");
    }
}
