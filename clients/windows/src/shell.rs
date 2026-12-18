//! OS-neutral state and event boundary for a future Windows desktop shell.
//!
//! This module deliberately does not own capture, UI Automation, input, or
//! safety decisions.  It only gives a shell a small, testable vocabulary for
//! user intent and for displaying the events already defined by the brain
//! protocol.

use std::fmt;

use freefall_client_core::protocol::{BrainEvent, ConfirmRequest, ErrorEvent, LabelUpdated, Mode, TaskUpdated};

/// Connection state as seen by the shell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BrainConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Failed(String),
}

/// Lifecycle state of the current shell-owned run/session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RunState {
    #[default]
    Idle,
    Starting,
    Running,
    Stopping,
    Stopped,
    Finished,
    Failed(String),
}

/// Modes the shell may present.  Drive is represented so a future consent
/// flow can enable it, but it is not available in the default shell state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellMode {
    #[default]
    DryRun,
    Background,
    Guide,
    Drive,
}

impl ShellMode {
    pub const fn as_protocol(self) -> Mode {
        match self {
            Self::DryRun => Mode::DryRun,
            Self::Background => Mode::Background,
            Self::Guide => Mode::Guide,
            Self::Drive => Mode::Drive,
        }
    }

    pub const fn is_available(self, drive_available: bool) -> bool {
        match self {
            Self::Drive => drive_available,
            Self::DryRun | Self::Background | Self::Guide => true,
        }
    }

    /// The safe default mode list.  Drive is opt-in and absent unless the
    /// caller has an explicit consent-capable flow.
    pub fn available(drive_available: bool) -> Vec<Self> {
        let mut modes = vec![Self::DryRun, Self::Background, Self::Guide];
        if drive_available {
            modes.push(Self::Drive);
        }
        modes
    }
}

/// Text task submission requested by the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskTextSubmission {
    pub text: String,
}

impl TaskTextSubmission {
    pub fn new(text: impl Into<String>) -> Result<Self, TaskTextError> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(TaskTextError::Empty);
        }
        Ok(Self { text })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskTextError {
    Empty,
}

impl fmt::Display for TaskTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("task text must not be empty"),
        }
    }
}

impl std::error::Error for TaskTextError {}

/// Intent emitted by a shell control and consumed by the client/session
/// integration.  The boundary carries intent; it does not perform it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellIntent {
    SubmitText(TaskTextSubmission),
    StopNow,
}

pub fn submit_text(text: impl Into<String>) -> Result<ShellIntent, TaskTextError> {
    TaskTextSubmission::new(text).map(ShellIntent::SubmitText)
}

pub const fn stop_now() -> ShellIntent {
    ShellIntent::StopNow
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEvent {
    Updated {
        task_id: String,
        state: TaskStatus,
        title: String,
        origin: Option<String>,
    },
    Label {
        label: String,
        detail: Option<String>,
    },
    PlanReady {
        command_count: usize,
    },
    Message(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Queued,
    Active,
    Done,
    Stopped,
    Other(String),
}

impl From<&str> for TaskStatus {
    fn from(state: &str) -> Self {
        match state {
            "queued" => Self::Queued,
            "active" => Self::Active,
            "done" => Self::Done,
            "stopped" => Self::Stopped,
            other => Self::Other(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SafetyEvent {
    ConfirmationRequested {
        confirm_id: String,
        cmd_id: Option<String>,
        summary: String,
        countdown_s: f64,
    },
    /// A safety event whose payload is not decoded by the shared protocol
    /// type yet.  The shell may display the kind without interpreting risk.
    Protocol { kind: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivacyEvent {
    SessionRecipients {
        brain: String,
        provider: Option<String>,
        decider: Option<String>,
        stt: Option<String>,
        voice_local: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticEvent {
    SessionConnected {
        session: String,
        brain: String,
    },
    BrainError {
        code: String,
        message: String,
        speech_fallback: bool,
    },
    AccessibilityQuery {
        query_id: String,
        app: Option<String>,
    },
    UnclassifiedBrainEvent {
        kind: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ShellEvent {
    Task(TaskEvent),
    Safety(SafetyEvent),
    Privacy(PrivacyEvent),
    Diagnostic(DiagnosticEvent),
}

/// The small mutable state a desktop shell needs to render its controls.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShellState {
    pub brain: BrainConnectionState,
    pub run: RunState,
    pub mode: ShellMode,
    pub task: Option<TaskEvent>,
    pub last_diagnostic: Option<String>,
    drive_available: bool,
}

impl ShellState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn drive_available(&self) -> bool {
        self.drive_available
    }

    pub fn available_modes(&self) -> Vec<ShellMode> {
        ShellMode::available(self.drive_available)
    }

    pub fn set_drive_available(&mut self, available: bool) {
        self.drive_available = available;
        if !available && self.mode == ShellMode::Drive {
            self.mode = ShellMode::DryRun;
        }
    }

    pub fn set_mode(&mut self, mode: ShellMode) -> Result<(), ModeSelectionError> {
        if !mode.is_available(self.drive_available) {
            return Err(ModeSelectionError::DriveUnavailable);
        }
        self.mode = mode;
        Ok(())
    }

    /// Apply an already decoded brain event and return displayable events.
    /// Safety policy remains in the shared session/brain; this only mirrors
    /// the protocol for presentation.
    pub fn apply_brain_event(&mut self, event: &BrainEvent) -> Vec<ShellEvent> {
        let events = classify_brain_event(event);
        match event {
            BrainEvent::SessionCreated(_) => {
                self.brain = BrainConnectionState::Connected;
                if matches!(self.run, RunState::Starting) {
                    self.run = RunState::Running;
                }
            }
            BrainEvent::TaskUpdated(task) => {
                let status = TaskStatus::from(task.state.as_str());
                self.run = match &status {
                    TaskStatus::Queued | TaskStatus::Active | TaskStatus::Other(_) => RunState::Running,
                    TaskStatus::Done => RunState::Finished,
                    TaskStatus::Stopped => RunState::Stopped,
                };
                self.task = Some(TaskEvent::Updated {
                    task_id: display_task_id(&task.task_id),
                    state: status,
                    title: task.title.clone(),
                    origin: task.origin.clone(),
                });
            }
            BrainEvent::Error(error) => {
                self.run = RunState::Failed(error.message.clone());
                self.last_diagnostic = Some(error.message.clone());
            }
            BrainEvent::Label(label) => {
                self.task = Some(TaskEvent::Label {
                    label: label.label.clone(),
                    detail: label.detail.clone(),
                });
            }
            BrainEvent::Other(kind) if kind == "computer.safety.started" => {
                self.run = RunState::Running;
            }
            _ => {}
        }
        for event in &events {
            if let ShellEvent::Diagnostic(diagnostic) = event {
                self.last_diagnostic = Some(diagnostic_message(diagnostic));
            }
        }
        events
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeSelectionError {
    DriveUnavailable,
}

impl fmt::Display for ModeSelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DriveUnavailable => f.write_str("drive mode is unavailable until shell consent exists"),
        }
    }
}

impl std::error::Error for ModeSelectionError {}

/// Convert protocol events into shell-facing display events.  A session
/// creation produces both connection and privacy-disclosure events.
pub fn classify_brain_event(event: &BrainEvent) -> Vec<ShellEvent> {
    match event {
        BrainEvent::SessionCreated(created) => vec![
            ShellEvent::Diagnostic(DiagnosticEvent::SessionConnected {
                session: created.session.clone(),
                brain: created.brain.clone(),
            }),
            ShellEvent::Privacy(PrivacyEvent::SessionRecipients {
                brain: created.brain.clone(),
                provider: created.provider.clone(),
                decider: created.decider.clone(),
                stt: created.stt.clone(),
                voice_local: created.voice_local,
            }),
        ],
        BrainEvent::Label(label) => vec![ShellEvent::Task(task_event_from_label(label))],
        BrainEvent::TaskUpdated(task) => vec![ShellEvent::Task(task_event_from_task(task))],
        BrainEvent::Commands(commands) => vec![ShellEvent::Task(TaskEvent::PlanReady {
            command_count: commands.cmds.len(),
        })],
        BrainEvent::Say(say) => vec![ShellEvent::Task(TaskEvent::Message(say.text.clone()))],
        BrainEvent::ConfirmRequest(confirm) => {
            vec![ShellEvent::Safety(safety_event_from_confirm(confirm))]
        }
        BrainEvent::Error(error) => vec![ShellEvent::Diagnostic(diagnostic_from_error(error))],
        BrainEvent::AxQuery(query) => vec![ShellEvent::Diagnostic(DiagnosticEvent::AccessibilityQuery {
            query_id: query.query_id.clone(),
            app: query.app.clone(),
        })],
        BrainEvent::Other(kind) if kind == "computer.safety.started" || kind == "computer.safety.finished" => {
            vec![ShellEvent::Safety(SafetyEvent::Protocol { kind: kind.clone() })]
        }
        BrainEvent::SafetyStarted(_) => vec![ShellEvent::Safety(SafetyEvent::Protocol { kind: "computer.safety.started".into() })],
        BrainEvent::SafetyFinished(_) => vec![ShellEvent::Safety(SafetyEvent::Protocol { kind: "computer.safety.finished".into() })],
        BrainEvent::Ink(_) => vec![],
        BrainEvent::Other(kind) => {
            vec![ShellEvent::Diagnostic(DiagnosticEvent::UnclassifiedBrainEvent {
                kind: kind.clone(),
            })]
        }
    }
}

pub fn classify(event: &BrainEvent) -> Vec<ShellEvent> {
    classify_brain_event(event)
}

fn task_event_from_label(label: &LabelUpdated) -> TaskEvent {
    TaskEvent::Label {
        label: label.label.clone(),
        detail: label.detail.clone(),
    }
}

fn task_event_from_task(task: &TaskUpdated) -> TaskEvent {
    TaskEvent::Updated {
        task_id: display_task_id(&task.task_id),
        state: TaskStatus::from(task.state.as_str()),
        title: task.title.clone(),
        origin: task.origin.clone(),
    }
}

fn safety_event_from_confirm(confirm: &ConfirmRequest) -> SafetyEvent {
    SafetyEvent::ConfirmationRequested {
        confirm_id: confirm.confirm_id.clone(),
        cmd_id: confirm.cmd_id.clone(),
        summary: confirm.summary.clone(),
        countdown_s: confirm.countdown_s,
    }
}

fn diagnostic_from_error(error: &ErrorEvent) -> DiagnosticEvent {
    DiagnosticEvent::BrainError {
        code: error.code.clone(),
        message: error.message.clone(),
        speech_fallback: error.speech_fallback.unwrap_or(false),
    }
}

fn display_task_id(id: &impl fmt::Display) -> String {
    let rendered = id.to_string();
    rendered
        .strip_prefix('"')
        .and_then(|id| id.strip_suffix('"'))
        .unwrap_or(&rendered)
        .to_string()
}

fn diagnostic_message(event: &DiagnosticEvent) -> String {
    match event {
        DiagnosticEvent::SessionConnected { session, brain } => {
            format!("session {session} connected to {brain}")
        }
        DiagnosticEvent::BrainError { code, message, .. } => format!("{code}: {message}"),
        DiagnosticEvent::AccessibilityQuery { query_id, .. } => {
            format!("accessibility query {query_id}")
        }
        DiagnosticEvent::UnclassifiedBrainEvent { kind } => format!("brain event {kind}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::protocol::{BrainEvent, ErrorEvent, SessionCreated};

    #[test]
    fn default_state_is_dry_run_and_drive_is_unavailable() {
        let mut state = ShellState::new();
        assert_eq!(state.mode, ShellMode::DryRun);
        assert!(!state.drive_available());
        assert_eq!(
            state.available_modes(),
            vec![ShellMode::DryRun, ShellMode::Background, ShellMode::Guide]
        );
        assert_eq!(
            state.set_mode(ShellMode::Drive),
            Err(ModeSelectionError::DriveUnavailable)
        );
    }

    #[test]
    fn drive_can_only_be_selected_after_explicit_enablement() {
        let mut state = ShellState::default();
        state.set_drive_available(true);
        assert!(state.set_mode(ShellMode::Drive).is_ok());
        assert!(state.available_modes().contains(&ShellMode::Drive));
        state.set_drive_available(false);
        assert_eq!(state.mode, ShellMode::DryRun);
    }

    #[test]
    fn intents_validate_text_and_keep_stop_explicit() {
        assert_eq!(submit_text("  "), Err(TaskTextError::Empty));
        assert_eq!(
            submit_text("open notepad").unwrap(),
            ShellIntent::SubmitText(TaskTextSubmission {
                text: "open notepad".into()
            })
        );
        assert_eq!(stop_now(), ShellIntent::StopNow);
    }

    #[test]
    fn session_event_exposes_connection_and_privacy_without_policy() {
        let event = BrainEvent::SessionCreated(SessionCreated {
            session: "s1".into(),
            brain: "brain/0.3".into(),
            provider: Some("local".into()),
            provider_local: None,
            decider: Some("local".into()),
            stt: None,
            frame_reuse: None,
            voice_local: None,
            owner_proof: None,
        });
        let events = classify_brain_event(&event);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ShellEvent::Diagnostic(DiagnosticEvent::SessionConnected { .. })))
        );
        assert!(events.iter().any(|event| matches!(event, ShellEvent::Privacy(PrivacyEvent::SessionRecipients { provider: Some(provider), .. }) if provider == "local")));
    }

    #[test]
    fn task_and_safety_events_are_displayable_and_stateful() {
        let task =
            BrainEvent::parse(r#"{"type":"task.updated","data":{"task_id":7,"state":"done","title":"open notepad"}}"#)
                .unwrap();
        let confirmation = BrainEvent::ConfirmRequest(ConfirmRequest {
            confirm_id: "c1".into(),
            cmd_id: Some("cmd1".into()),
            summary: "press Enter".into(),
            countdown_s: 5.0,
        });
        let mut state = ShellState::default();
        assert!(matches!(
            state.apply_brain_event(&task).as_slice(),
            [ShellEvent::Task(TaskEvent::Updated {
                state: TaskStatus::Done,
                ..
            })]
        ));
        assert_eq!(state.run, RunState::Finished);
        assert!(
            matches!(classify_brain_event(&confirmation).as_slice(), [ShellEvent::Safety(SafetyEvent::ConfirmationRequested { summary, .. })] if summary == "press Enter")
        );
    }

    #[test]
    fn opaque_safety_events_are_forwarded_without_reimplementing_safety() {
        let event = BrainEvent::Other("computer.safety.finished".into());
        assert!(
            matches!(classify(&event).as_slice(), [ShellEvent::Safety(SafetyEvent::Protocol { kind })] if kind == "computer.safety.finished")
        );
    }

    #[test]
    fn error_updates_diagnostic_state() {
        let event = BrainEvent::Error(ErrorEvent {
            code: "missing_key".into(),
            message: "configure a provider".into(),
            speech_fallback: Some(false),
        });
        let mut state = ShellState::default();
        state.apply_brain_event(&event);
        assert_eq!(state.run, RunState::Failed("configure a provider".into()));
        assert_eq!(
            state.last_diagnostic.as_deref(),
            Some("missing_key: configure a provider")
        );
    }
}
