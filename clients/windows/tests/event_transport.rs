use freefall_client_core::protocol::{BrainEvent, ConfirmRequest, ErrorEvent, SessionCreated};
use freefall_windows::events::{
    ConnectionState, EVENT_VERSION, Event, EventEnvelope, LifecycleEvent, LifecycleState, SafetyEvent, TaskEvent,
};

#[test]
fn round_trips_each_process_boundary_event_family() {
    let events = [
        Event::Connection(freefall_windows::events::ConnectionEvent {
            state: ConnectionState::Connected,
            session: Some("session-1".into()),
        }),
        Event::Privacy(freefall_windows::events::PrivacyEvent {
            provider: Some("local".into()),
            decider: Some("rules".into()),
            stt: Some("on-device".into()),
            voice_local: Some(true),
        }),
        Event::Task(TaskEvent::Updated {
            task_id: "task-1".into(),
            state: "active".into(),
            title: "Open Notepad".into(),
            origin: Some("user".into()),
        }),
        Event::Safety(SafetyEvent::ConfirmationRequested {
            confirm_id: "confirm-1".into(),
            command_id: Some("cmd-1".into()),
            summary: "Type into the selected app".into(),
            countdown_s: 3.5,
        }),
        Event::Diagnostic(freefall_windows::events::DiagnosticEvent {
            code: "brain.error".into(),
            message: "recoverable".into(),
        }),
        Event::Lifecycle(LifecycleEvent {
            state: LifecycleState::Running,
            detail: Some("session active".into()),
        }),
        Event::Companion(serde_json::json!({"type":"companion","kind":"point","points":[[10.5,20.5]],"clip":[[0,0,100,100]],"ttl_ms":6000})),
        Event::Safety(SafetyEvent::ConfirmationResolved { confirm_id: "confirm-1".into(), approved: false }),
    ];

    for (sequence, event) in events.into_iter().enumerate() {
        let envelope = EventEnvelope::new(sequence as u64, event);
        let line = envelope.encode_line();
        let decoded = EventEnvelope::decode_line(&line).expect("encoded event must decode");
        assert_eq!(decoded, envelope);
        assert!(line.ends_with('\n'));
        assert!(line.contains(&format!("\"version\":{EVENT_VERSION}")));
    }
}

#[test]
fn brain_urls_proofs_and_secret_text_never_cross_the_boundary() {
    let session = BrainEvent::SessionCreated(SessionCreated {
        session: "session-1".into(),
        brain: "ws://127.0.0.1:8765/v1/session?token=secret".into(),
        provider: Some("provider".into()),
        provider_local: None,
        decider: Some("decider".into()),
        stt: Some("local".into()),
        frame_reuse: None,
        voice_local: Some(true),
        owner_proof: Some("owner-proof-secret".into()),
    });
    let events = EventEnvelope::from_brain_event(10, &session);
    let lines = events.iter().map(EventEnvelope::encode_line).collect::<String>();
    assert!(!lines.contains("ws://"));
    assert!(!lines.contains("127.0.0.1"));
    assert!(!lines.contains("owner-proof-secret"));
    assert!(lines.contains("session-1"));

    let error = BrainEvent::Error(ErrorEvent {
        code: "bad_request".into(),
        message: "failed at https://brain.example/v1?api_key=secret password=hunter2".into(),
        speech_fallback: None,
    });
    let line = EventEnvelope::from_brain_event(20, &error)[0].encode_line();
    assert!(!line.contains("https://"));
    assert!(!line.contains("api_key=secret"));
    assert!(!line.contains("password=hunter2"));
}

#[test]
fn task_and_safety_events_are_mapped_from_brain_events() {
    let task = BrainEvent::parse(r#"{"type":"task.updated","data":{"task_id":42,"state":"done","title":"Finished"}}"#)
        .unwrap();
    let task_line = EventEnvelope::from_brain_event(1, &task)[0].encode_line();
    assert!(matches!(
        EventEnvelope::decode_line(&task_line).unwrap().event,
        Event::Task(TaskEvent::Updated { state, .. }) if state == "done"
    ));

    let confirm = BrainEvent::ConfirmRequest(ConfirmRequest {
        confirm_id: "confirm-2".into(),
        cmd_id: Some("cmd-2".into()),
        summary: "Confirm action".into(),
        countdown_s: 5.0,
    });
    let confirm_line = EventEnvelope::from_brain_event(2, &confirm)[0].encode_line();
    assert!(matches!(
        EventEnvelope::decode_line(&confirm_line).unwrap().event,
        Event::Safety(SafetyEvent::ConfirmationRequested { countdown_s, .. }) if countdown_s == 5.0
    ));
}

#[test]
fn rejects_wrong_version_and_malformed_lines() {
    assert!(matches!(
        EventEnvelope::decode_line(
            r#"{"version":2,"sequence":1,"event":{"type":"lifecycle","state":"running","detail":null}}"#
        ),
        Err(freefall_windows::events::EventError::UnsupportedVersion(2))
    ));
    assert!(EventEnvelope::decode_line("not json\n").is_err());
    assert!(EventEnvelope::decode_line("\n").is_err());
}
