//! Security audit tests for shell-facing events and diagnostics.
//!
//! The owner proof is an authentication value, not display data. These tests
//! ensure the typed shell projection never copies it into display events or
//! the shell's diagnostic state, while still exposing recipient metadata.

use freefall_client_core::protocol::{BrainEvent, ErrorEvent, SessionCreated};
use freefall_windows::events::EventEnvelope;
use freefall_windows::shell::{DiagnosticEvent, PrivacyEvent, ShellEvent, ShellState, classify_brain_event};

const API_KEY: &str = concat!("sk-", "winfall-fixture-only-0000000000000000");

#[test]
fn owner_proof_is_not_present_in_shell_events_or_diagnostics() {
    let event = BrainEvent::SessionCreated(SessionCreated {
        session: "audit-session".into(),
        brain: "brain.local".into(),
        provider: Some("provider.local".into()),
        provider_local: None,
        decider: Some("decider.local".into()),
        stt: Some("local-stt".into()),
        frame_reuse: None,
        voice_local: Some(true),
        owner_proof: Some(API_KEY.into()),
    });

    let events = classify_brain_event(&event);
    assert!(events.iter().any(|item| matches!(
        item,
        ShellEvent::Privacy(PrivacyEvent::SessionRecipients { provider: Some(provider), .. })
            if provider == "provider.local"
    )));
    let event_debug = format!("{events:?}");
    assert!(!event_debug.contains(API_KEY), "owner proof leaked into shell events");

    let mut state = ShellState::new();
    state.apply_brain_event(&event);
    let state_debug = format!("{state:?}");
    assert!(!state_debug.contains(API_KEY), "owner proof leaked into shell state");
    assert!(!state.last_diagnostic.as_deref().unwrap_or_default().contains(API_KEY));
}

#[test]
fn ordinary_error_diagnostics_do_not_invent_or_echo_credentials() {
    let event = BrainEvent::Error(ErrorEvent {
        code: "missing_key".into(),
        message: "configure the provider in the local brain".into(),
        speech_fallback: Some(false),
    });
    let events = classify_brain_event(&event);
    assert!(matches!(
        events.as_slice(),
        [ShellEvent::Diagnostic(DiagnosticEvent::BrainError { code, message, .. })]
            if code == "missing_key" && message == "configure the provider in the local brain"
    ));
    assert!(!format!("{events:?}").contains(API_KEY));

    let mut state = ShellState::new();
    state.apply_brain_event(&event);
    assert_eq!(
        state.last_diagnostic.as_deref(),
        Some("missing_key: configure the provider in the local brain")
    );
    assert!(!state.last_diagnostic.as_deref().unwrap_or_default().contains(API_KEY));
}

#[test]
fn serialized_diagnostics_redact_api_key_values() {
    let event = BrainEvent::Error(ErrorEvent {
        code: "provider_error".into(),
        message: format!("api_key={API_KEY}"),
        speech_fallback: Some(false),
    });

    let lines = EventEnvelope::from_brain_event(7, &event);
    assert_eq!(lines.len(), 1);
    let encoded = lines[0].encode_line();
    assert!(
        !encoded.contains(API_KEY),
        "API key leaked into shell diagnostics: {encoded}"
    );
    assert!(encoded.contains("[redacted]"), "diagnostic was not redacted: {encoded}");
}
