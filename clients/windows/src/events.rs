//! Versioned, redacted JSON-lines events for the native Windows shell.
//!
//! This is a deliberately small process boundary.  It carries display state,
//! never command arguments, credentials, owner proofs, or brain endpoints.
//! Overlay geometry uses the same platform-neutral JSON support as the core.

use std::fmt;

use freefall_client_core::protocol::BrainEvent;

use crate::shell::{
    DiagnosticEvent as ShellDiagnostic, PrivacyEvent as ShellPrivacy, SafetyEvent as ShellSafety, ShellEvent,
    TaskEvent as ShellTask, TaskStatus, classify_brain_event,
};

/// Current process-boundary schema version.
pub const EVENT_VERSION: u16 = 1;

/// A single display event sent as one JSON line to the WPF process.
#[derive(Debug, Clone, PartialEq)]
pub struct EventEnvelope {
    pub version: u16,
    pub sequence: u64,
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connection(ConnectionEvent),
    Privacy(PrivacyEvent),
    Task(TaskEvent),
    Safety(SafetyEvent),
    Diagnostic(DiagnosticEvent),
    Lifecycle(LifecycleEvent),
    Companion(serde_json::Value),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionEvent {
    pub state: ConnectionState,
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivacyEvent {
    pub provider: Option<String>,
    pub decider: Option<String>,
    pub stt: Option<String>,
    pub voice_local: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEvent {
    Updated {
        task_id: String,
        state: String,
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
    Message {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SafetyEvent {
    ConfirmationRequested {
        confirm_id: String,
        command_id: Option<String>,
        summary: String,
        countdown_s: f64,
    },
    ConfirmationResolved { confirm_id: String, approved: bool },
    Protocol {
        kind: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticEvent {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleEvent {
    pub state: LifecycleState,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleState {
    Starting,
    Running,
    Stopping,
    Stopped,
    Finished,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventError {
    Empty,
    InvalidJson(String),
    MissingField(&'static str),
    WrongType(&'static str),
    UnsupportedVersion(u16),
    UnknownEvent(String),
    InvalidNumber(&'static str),
}

impl fmt::Display for EventError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("event line is empty"),
            Self::InvalidJson(reason) => write!(f, "invalid event JSON: {reason}"),
            Self::MissingField(field) => write!(f, "event is missing {field}"),
            Self::WrongType(field) => write!(f, "event field has the wrong type: {field}"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported event version {version}"),
            Self::UnknownEvent(kind) => write!(f, "unknown Windows shell event {kind}"),
            Self::InvalidNumber(field) => write!(f, "invalid numeric event field: {field}"),
        }
    }
}

impl std::error::Error for EventError {}

impl EventEnvelope {
    pub fn new(sequence: u64, event: Event) -> Self {
        Self {
            version: EVENT_VERSION,
            sequence,
            event,
        }
    }

    /// Serialize one envelope, including the JSON-lines newline terminator.
    pub fn encode_line(&self) -> String {
        let event = self.event_json();
        format!(
            "{{\"version\":{},\"sequence\":{},\"event\":{}}}\n",
            self.version, self.sequence, event
        )
    }

    /// Decode one JSON line from the WPF process boundary.
    pub fn decode_line(line: &str) -> Result<Self, EventError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return Err(EventError::Empty);
        }
        // Geometry is array-valued, unlike the original scalar shell schema.
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
            && value["event"]["type"] == "companion" {
            let version = value["version"].as_u64().ok_or(EventError::WrongType("version"))?;
            if version != u64::from(EVENT_VERSION) { return Err(EventError::UnsupportedVersion(version.try_into().unwrap_or(u16::MAX))); }
            let sequence = value["sequence"].as_u64().ok_or(EventError::WrongType("sequence"))?;
            let event = value["event"].clone();
            if !matches!(event["kind"].as_str(), Some("point" | "draw" | "clear" | "erase" | "safety-preview" | "safety-clear")) {
                return Err(EventError::UnknownEvent("companion".into()));
            }
            return Ok(Self::new(sequence, Event::Companion(event)));
        }
        let mut parser = Parser::new(line);
        let root = parser.parse_value().map_err(EventError::InvalidJson)?;
        parser.finish().map_err(EventError::InvalidJson)?;
        let root = root.object()?;
        let version = root.required("version")?.number_u16("version")?;
        if version != EVENT_VERSION {
            return Err(EventError::UnsupportedVersion(version));
        }
        let sequence = root.required("sequence")?.number_u64("sequence")?;
        let event = decode_event(root.required("event")?)?;
        Ok(Self {
            version,
            sequence,
            event,
        })
    }

    /// Convert the already-classified shell event into a process-boundary
    /// event.  Brain URLs and other sensitive text are intentionally dropped
    /// or redacted at this point.
    pub fn from_shell_event(sequence: u64, event: &ShellEvent) -> Self {
        Self::new(sequence, Event::from_shell_event(event))
    }

    /// A brain event may produce more than one shell event (session creation
    /// produces connection and privacy disclosure events).
    pub fn from_brain_event(sequence: u64, event: &BrainEvent) -> Vec<Self> {
        classify_brain_event(event)
            .iter()
            .enumerate()
            .map(|(offset, shell_event)| Self::from_shell_event(sequence + offset as u64, shell_event))
            .collect()
    }

    fn event_json(&self) -> String {
        self.event.json()
    }
}

impl Event {
    pub fn from_shell_event(event: &ShellEvent) -> Self {
        match event {
            ShellEvent::Task(task) => Self::Task(TaskEvent::from_shell(task)),
            ShellEvent::Safety(safety) => Self::Safety(SafetyEvent::from_shell(safety)),
            ShellEvent::Privacy(privacy) => Self::Privacy(PrivacyEvent::from_shell(privacy)),
            ShellEvent::Diagnostic(diagnostic) => Self::Diagnostic(DiagnosticEvent::from_shell(diagnostic)),
        }
    }

    fn json(&self) -> String {
        match self {
            Self::Connection(value) => object(vec![
                ("type", json_string("connection")),
                ("state", json_string(value.state.as_str())),
                ("session", json_option_string(&value.session)),
            ]),
            Self::Privacy(value) => object(vec![
                ("type", json_string("privacy")),
                ("provider", json_option_string(&value.provider)),
                ("decider", json_option_string(&value.decider)),
                ("stt", json_option_string(&value.stt)),
                ("voice_local", json_option_bool(value.voice_local)),
            ]),
            Self::Task(value) => value.json(),
            Self::Safety(value) => value.json(),
            Self::Companion(value) => value.to_string(),
            Self::Diagnostic(value) => object(vec![
                ("type", json_string("diagnostic")),
                ("code", json_string(&redact_text(&value.code))),
                ("message", json_string(&redact_text(&value.message))),
            ]),
            Self::Lifecycle(value) => object(vec![
                ("type", json_string("lifecycle")),
                ("state", json_string(value.state.as_str())),
                ("detail", json_option_string(&value.detail)),
            ]),
        }
    }
}

impl PrivacyEvent {
    fn from_shell(value: &ShellPrivacy) -> Self {
        match value {
            ShellPrivacy::SessionRecipients {
                provider,
                decider,
                stt,
                voice_local,
                ..
            } => Self {
                provider: provider.as_deref().map(redact_text),
                decider: decider.as_deref().map(redact_text),
                stt: stt.as_deref().map(redact_text),
                voice_local: *voice_local,
            },
        }
    }
}

impl DiagnosticEvent {
    fn from_shell(value: &ShellDiagnostic) -> Self {
        match value {
            ShellDiagnostic::SessionConnected { session, .. } => Self {
                code: "session.connected".into(),
                message: format!("session {} connected", redact_text(session)),
            },
            ShellDiagnostic::BrainError { code, message, .. } => Self {
                code: redact_text(code),
                message: redact_text(message),
            },
            ShellDiagnostic::AccessibilityQuery { query_id, app } => Self {
                code: "accessibility.query".into(),
                message: format!(
                    "query {} requested for {}",
                    redact_text(query_id),
                    app.as_deref().map(redact_text).unwrap_or_else(|| "selected app".into())
                ),
            },
            ShellDiagnostic::UnclassifiedBrainEvent { kind } => Self {
                code: "brain.event".into(),
                message: format!("unclassified event {}", redact_text(kind)),
            },
        }
    }
}

impl TaskEvent {
    fn from_shell(value: &ShellTask) -> Self {
        match value {
            ShellTask::Updated { task_id, state, title, origin } => Self::Updated {
                task_id: redact_text(task_id),
                state: task_status(state),
                title: redact_text(title),
                origin: origin.as_deref().map(redact_text),
            },
            ShellTask::Label { label, detail } => Self::Label {
                label: redact_text(label),
                detail: detail.as_deref().map(redact_text),
            },
            ShellTask::PlanReady { command_count } => Self::PlanReady {
                command_count: *command_count,
            },
            ShellTask::Message(message) => Self::Message {
                text: redact_text(message),
            },
        }
    }

    fn json(&self) -> String {
        match self {
            Self::Updated { task_id, state, title, origin } => object(vec![
                ("type", json_string("task")),
                ("kind", json_string("updated")),
                ("task_id", json_string(&redact_text(task_id))),
                ("state", json_string(&redact_text(state))),
                ("title", json_string(&redact_text(title))),
                ("origin", json_option_string(origin)),
            ]),
            Self::Label { label, detail } => object(vec![
                ("type", json_string("task")),
                ("kind", json_string("label")),
                ("label", json_string(&redact_text(label))),
                ("detail", json_option_string(detail)),
            ]),
            Self::PlanReady { command_count } => object(vec![
                ("type", json_string("task")),
                ("kind", json_string("plan-ready")),
                ("command_count", command_count.to_string()),
            ]),
            Self::Message { text } => object(vec![
                ("type", json_string("task")),
                ("kind", json_string("message")),
                ("text", json_string(&redact_text(text))),
            ]),
        }
    }
}

impl SafetyEvent {
    fn from_shell(value: &ShellSafety) -> Self {
        match value {
            ShellSafety::ConfirmationRequested {
                confirm_id,
                cmd_id,
                summary,
                countdown_s,
            } => Self::ConfirmationRequested {
                confirm_id: redact_text(confirm_id),
                command_id: cmd_id.as_deref().map(redact_text),
                summary: redact_text(summary),
                countdown_s: *countdown_s,
            },
            ShellSafety::Protocol { kind } => Self::Protocol {
                kind: redact_text(kind),
            },
        }
    }

    fn json(&self) -> String {
        match self {
            Self::ConfirmationRequested {
                confirm_id,
                command_id,
                summary,
                countdown_s,
            } => object(vec![
                ("type", json_string("safety")),
                ("kind", json_string("confirmation-requested")),
                ("confirm_id", json_string(&redact_text(confirm_id))),
                ("command_id", json_option_string(command_id)),
                ("summary", json_string(&redact_text(summary))),
                ("countdown_s", number_json(*countdown_s)),
            ]),
            Self::Protocol { kind } => object(vec![
                ("type", json_string("safety")),
                ("kind", json_string("protocol")),
                ("protocol", json_string(&redact_text(kind))),
            ]),
            Self::ConfirmationResolved { confirm_id, approved } => object(vec![
                ("type", json_string("safety")),
                ("kind", json_string("confirmation-resolved")),
                ("confirm_id", json_string(confirm_id)),
                ("approved", approved.to_string()),
            ]),
        }
    }
}

impl ConnectionState {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Failed => "failed",
        }
    }
}

impl LifecycleState {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Finished => "finished",
            Self::Failed => "failed",
        }
    }
}

fn task_status(status: &TaskStatus) -> String {
    match status {
        TaskStatus::Queued => "queued".into(),
        TaskStatus::Active => "active".into(),
        TaskStatus::Done => "done".into(),
        TaskStatus::Stopped => "stopped".into(),
        TaskStatus::Other(value) => redact_text(value),
    }
}

fn object(fields: Vec<(&str, String)>) -> String {
    let fields = fields
        .into_iter()
        .map(|(name, value)| format!("{}:{value}", json_string(name)))
        .collect::<Vec<_>>();
    format!("{{{}}}", fields.join(","))
}

fn json_option_string(value: &Option<String>) -> String {
    value
        .as_deref()
        .map(|value| json_string(&redact_text(value)))
        .unwrap_or_else(|| "null".into())
}

fn json_option_bool(value: Option<bool>) -> String {
    value.map(|value| value.to_string()).unwrap_or_else(|| "null".into())
}

fn number_json(value: f64) -> String {
    if value.is_finite() {
        value.to_string()
    } else {
        "0".into()
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn redact_text(value: &str) -> String {
    value.split_inclusive(char::is_whitespace).map(redact_token).collect()
}

fn redact_token(token: &str) -> String {
    let (word, whitespace) = token.split_at(token.trim_end().len());
    let lower = word.to_ascii_lowercase();
    if ["ws://", "wss://", "http://", "https://"]
        .iter()
        .any(|prefix| lower.contains(prefix))
        || [
            "token",
            "secret",
            "password",
            "api_key",
            "apikey",
            "authorization",
            "owner_proof",
        ]
        .iter()
        .any(|name| lower.contains(name))
    {
        "[redacted]".to_owned() + whitespace
    } else {
        token.to_owned()
    }
}

fn decode_event(value: &JsonValue) -> Result<Event, EventError> {
    let object = value.object()?;
    let kind = object.required("type")?.string("type")?;
    match kind {
        "connection" => Ok(Event::Connection(ConnectionEvent {
            state: connection_state(object.required("state")?.string("state")?)?,
            session: object.optional_string("session")?,
        })),
        "privacy" => Ok(Event::Privacy(PrivacyEvent {
            provider: object.optional_string("provider")?,
            decider: object.optional_string("decider")?,
            stt: object.optional_string("stt")?,
            voice_local: object.optional_bool("voice_local")?,
        })),
        "task" => decode_task(object),
        "safety" => decode_safety(object),
        "diagnostic" => Ok(Event::Diagnostic(DiagnosticEvent {
            code: object.required("code")?.string("code")?.to_owned(),
            message: object.required("message")?.string("message")?.to_owned(),
        })),
        "lifecycle" => Ok(Event::Lifecycle(LifecycleEvent {
            state: lifecycle_state(object.required("state")?.string("state")?)?,
            detail: object.optional_string("detail")?,
        })),
        other => Err(EventError::UnknownEvent(other.to_owned())),
    }
}

fn decode_task(object: &[(String, JsonValue)]) -> Result<Event, EventError> {
    let kind = object.required("kind")?.string("kind")?;
    let event = match kind {
        "updated" => TaskEvent::Updated {
            task_id: object.required("task_id")?.string("task_id")?.to_owned(),
            state: object.required("state")?.string("state")?.to_owned(),
            title: object.required("title")?.string("title")?.to_owned(),
            origin: object.optional_string("origin")?,
        },
        "label" => TaskEvent::Label {
            label: object.required("label")?.string("label")?.to_owned(),
            detail: object.optional_string("detail")?,
        },
        "plan-ready" => TaskEvent::PlanReady {
            command_count: object.required("command_count")?.number_usize("command_count")?,
        },
        "message" => TaskEvent::Message {
            text: object.required("text")?.string("text")?.to_owned(),
        },
        other => return Err(EventError::UnknownEvent(format!("task.{other}"))),
    };
    Ok(Event::Task(event))
}

fn decode_safety(object: &[(String, JsonValue)]) -> Result<Event, EventError> {
    let kind = object.required("kind")?.string("kind")?;
    let event = match kind {
        "confirmation-requested" => SafetyEvent::ConfirmationRequested {
            confirm_id: object.required("confirm_id")?.string("confirm_id")?.to_owned(),
            command_id: object.optional_string("command_id")?,
            summary: object.required("summary")?.string("summary")?.to_owned(),
            countdown_s: object.required("countdown_s")?.number_f64("countdown_s")?,
        },
        "protocol" => SafetyEvent::Protocol {
            kind: object.required("protocol")?.string("protocol")?.to_owned(),
        },
        "confirmation-resolved" => SafetyEvent::ConfirmationResolved {
            confirm_id: object.required("confirm_id")?.string("confirm_id")?.to_owned(),
            approved: object.optional_bool("approved")?.ok_or(EventError::MissingField("approved"))?,
        },
        other => return Err(EventError::UnknownEvent(format!("safety.{other}"))),
    };
    Ok(Event::Safety(event))
}

fn connection_state(value: &str) -> Result<ConnectionState, EventError> {
    match value {
        "disconnected" => Ok(ConnectionState::Disconnected),
        "connecting" => Ok(ConnectionState::Connecting),
        "connected" => Ok(ConnectionState::Connected),
        "failed" => Ok(ConnectionState::Failed),
        _ => Err(EventError::UnknownEvent(format!("connection.{value}"))),
    }
}

fn lifecycle_state(value: &str) -> Result<LifecycleState, EventError> {
    match value {
        "starting" => Ok(LifecycleState::Starting),
        "running" => Ok(LifecycleState::Running),
        "stopping" => Ok(LifecycleState::Stopping),
        "stopped" => Ok(LifecycleState::Stopped),
        "finished" => Ok(LifecycleState::Finished),
        "failed" => Ok(LifecycleState::Failed),
        _ => Err(EventError::UnknownEvent(format!("lifecycle.{value}"))),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum JsonValue {
    Object(Vec<(String, JsonValue)>),
    String(String),
    Number(String),
    Bool(bool),
    Null,
}

impl JsonValue {
    fn object(&self) -> Result<&[(String, JsonValue)], EventError> {
        match self {
            Self::Object(value) => Ok(value),
            _ => Err(EventError::WrongType("object")),
        }
    }

    fn string(&self, field: &'static str) -> Result<&str, EventError> {
        match self {
            Self::String(value) => Ok(value),
            _ => Err(EventError::WrongType(field)),
        }
    }

    fn number_u16(&self, field: &'static str) -> Result<u16, EventError> {
        self.number(field)?
            .parse()
            .map_err(|_| EventError::InvalidNumber(field))
    }

    fn number_u64(&self, field: &'static str) -> Result<u64, EventError> {
        self.number(field)?
            .parse()
            .map_err(|_| EventError::InvalidNumber(field))
    }

    fn number_usize(&self, field: &'static str) -> Result<usize, EventError> {
        self.number(field)?
            .parse()
            .map_err(|_| EventError::InvalidNumber(field))
    }

    fn number_f64(&self, field: &'static str) -> Result<f64, EventError> {
        self.number(field)?
            .parse()
            .map_err(|_| EventError::InvalidNumber(field))
    }

    fn number(&self, field: &'static str) -> Result<&str, EventError> {
        match self {
            Self::Number(value) => Ok(value),
            _ => Err(EventError::WrongType(field)),
        }
    }
}

trait ObjectFields {
    fn required(&self, field: &'static str) -> Result<&JsonValue, EventError>;
    fn optional_string(&self, field: &'static str) -> Result<Option<String>, EventError>;
    fn optional_bool(&self, field: &'static str) -> Result<Option<bool>, EventError>;
}

impl ObjectFields for [(String, JsonValue)] {
    fn required(&self, field: &'static str) -> Result<&JsonValue, EventError> {
        self.iter()
            .find(|(name, _)| name == field)
            .map(|(_, value)| value)
            .ok_or(EventError::MissingField(field))
    }

    fn optional_string(&self, field: &'static str) -> Result<Option<String>, EventError> {
        match self.iter().find(|(name, _)| name == field).map(|(_, value)| value) {
            None | Some(JsonValue::Null) => Ok(None),
            Some(JsonValue::String(value)) => Ok(Some(value.clone())),
            Some(_) => Err(EventError::WrongType(field)),
        }
    }

    fn optional_bool(&self, field: &'static str) -> Result<Option<bool>, EventError> {
        match self.iter().find(|(name, _)| name == field).map(|(_, value)| value) {
            None | Some(JsonValue::Null) => Ok(None),
            Some(JsonValue::Bool(value)) => Ok(Some(*value)),
            Some(_) => Err(EventError::WrongType(field)),
        }
    }
}

struct Parser<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input: input.as_bytes(),
            position: 0,
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.whitespace();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.literal(b"true", JsonValue::Bool(true)),
            Some(b'f') => self.literal(b"false", JsonValue::Bool(false)),
            Some(b'n') => self.literal(b"null", JsonValue::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(JsonValue::Number),
            Some(other) => Err(format!("unexpected byte {other}")),
            None => Err("unexpected end of input".into()),
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.expect(b'{')?;
        let mut fields = Vec::new();
        self.whitespace();
        if self.take_if(b'}') {
            return Ok(JsonValue::Object(fields));
        }
        loop {
            self.whitespace();
            let name = self.parse_string()?;
            self.whitespace();
            self.expect(b':')?;
            let value = self.parse_value()?;
            fields.push((name, value));
            self.whitespace();
            if self.take_if(b'}') {
                return Ok(JsonValue::Object(fields));
            }
            self.expect(b',')?;
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut value = String::new();
        while let Some(byte) = self.next() {
            match byte {
                b'"' => return Ok(value),
                b'\\' => match self.next() {
                    Some(b'"') => value.push('"'),
                    Some(b'\\') => value.push('\\'),
                    Some(b'/') => value.push('/'),
                    Some(b'b') => value.push('\u{0008}'),
                    Some(b'f') => value.push('\u{000c}'),
                    Some(b'n') => value.push('\n'),
                    Some(b'r') => value.push('\r'),
                    Some(b't') => value.push('\t'),
                    Some(b'u') => value.push(self.parse_unicode_escape()?),
                    Some(other) => return Err(format!("invalid escape byte {other}")),
                    None => return Err("unterminated escape".into()),
                },
                byte if byte < 0x20 => return Err("control byte in string".into()),
                byte => {
                    let start = self.position - 1;
                    let width = utf8_width(byte).ok_or_else(|| "invalid UTF-8".to_string())?;
                    if width > 1 {
                        if self.position + width - 1 > self.input.len() {
                            return Err("truncated UTF-8".into());
                        }
                        self.position = start + width;
                    }
                    let text = std::str::from_utf8(&self.input[start..self.position])
                        .map_err(|_| "invalid UTF-8".to_string())?;
                    value.push_str(text);
                }
            }
        }
        Err("unterminated string".into())
    }

    fn parse_unicode_escape(&mut self) -> Result<char, String> {
        if self.position + 4 > self.input.len() {
            return Err("truncated unicode escape".into());
        }
        let text = std::str::from_utf8(&self.input[self.position..self.position + 4])
            .map_err(|_| "invalid unicode escape".to_string())?;
        self.position += 4;
        let value = u16::from_str_radix(text, 16).map_err(|_| "invalid unicode escape".to_string())?;
        char::from_u32(value as u32).ok_or_else(|| "invalid unicode scalar".into())
    }

    fn parse_number(&mut self) -> Result<String, String> {
        let start = self.position;
        while matches!(self.peek(), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
            self.position += 1;
        }
        String::from_utf8(self.input[start..self.position].to_vec()).map_err(|_| "invalid number".into())
    }

    fn literal(&mut self, literal: &[u8], value: JsonValue) -> Result<JsonValue, String> {
        if self.input.get(self.position..self.position + literal.len()) == Some(literal) {
            self.position += literal.len();
            Ok(value)
        } else {
            Err("invalid literal".into())
        }
    }

    fn finish(&mut self) -> Result<(), String> {
        self.whitespace();
        if self.position == self.input.len() {
            Ok(())
        } else {
            Err("trailing data".into())
        }
    }

    fn whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.position += 1;
        }
    }

    fn expect(&mut self, expected: u8) -> Result<(), String> {
        if self.take_if(expected) {
            Ok(())
        } else {
            Err(format!("expected byte {expected}"))
        }
    }

    fn take_if(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.position += 1;
        Some(byte)
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.position).copied()
    }
}

fn utf8_width(byte: u8) -> Option<usize> {
    match byte {
        0x00..=0x7f => Some(1),
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}
