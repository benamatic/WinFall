use freefall_client_core::protocol::{BrainEvent, ConfirmRequest, ErrorEvent, SessionCreated};
use freefall_windows::shell::{
    BrainConnectionState, DiagnosticEvent, ModeSelectionError, PrivacyEvent, SafetyEvent, ShellEvent, ShellIntent,
    ShellMode, ShellState, TaskTextError, classify_brain_event, stop_now, submit_text,
};

#[test]
fn default_shell_is_dry_run_and_drive_is_unavailable() {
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
fn text_submission_rejects_blank_text_and_stop_now_is_explicit() {
    assert_eq!(submit_text(" \n\t "), Err(TaskTextError::Empty));
    assert_eq!(
        submit_text("open notepad"),
        Ok(ShellIntent::SubmitText(freefall_windows::shell::TaskTextSubmission {
            text: "open notepad".into(),
        }))
    );
    assert_eq!(stop_now(), ShellIntent::StopNow);
}

#[test]
fn session_created_maps_to_connection_and_privacy_events() {
    let event = BrainEvent::SessionCreated(SessionCreated {
        session: "session-1".into(),
        brain: "brain.local".into(),
        provider: Some("provider.local".into()),
        provider_local: None,
        decider: Some("decider.local".into()),
        stt: Some("stt.local".into()),
        frame_reuse: None,
        voice_local: Some(true),
        owner_proof: None,
    });

    let events = classify_brain_event(&event);

    assert_eq!(events.len(), 2);
    assert!(matches!(
        &events[0],
        ShellEvent::Diagnostic(DiagnosticEvent::SessionConnected { session, brain })
            if session == "session-1" && brain == "brain.local"
    ));
    assert!(matches!(
        &events[1],
        ShellEvent::Privacy(PrivacyEvent::SessionRecipients {
            brain,
            provider: Some(provider),
            decider: Some(decider),
            stt: Some(stt),
            ..
        })
            if brain == "brain.local"
                && provider == "provider.local"
                && decider == "decider.local"
                && stt == "stt.local"
    ));

    let mut state = ShellState::new();
    state.apply_brain_event(&event);
    assert_eq!(state.brain, BrainConnectionState::Connected);
}

#[test]
fn confirm_request_maps_to_a_safety_prompt() {
    let event = BrainEvent::ConfirmRequest(ConfirmRequest {
        confirm_id: "confirm-1".into(),
        cmd_id: Some("command-1".into()),
        summary: "Submit the form".into(),
        countdown_s: 3.5,
    });

    let events = classify_brain_event(&event);

    assert!(matches!(
        events.as_slice(),
        [ShellEvent::Safety(SafetyEvent::ConfirmationRequested {
            confirm_id,
            cmd_id: Some(cmd_id),
            summary,
            countdown_s,
        })]
            if confirm_id == "confirm-1"
                && cmd_id == "command-1"
                && summary == "Submit the form"
                && (*countdown_s - 3.5).abs() < f64::EPSILON
    ));
}

#[test]
fn error_maps_to_a_diagnostic() {
    let event = BrainEvent::Error(ErrorEvent {
        code: "provider_unavailable".into(),
        message: "provider is offline".into(),
        speech_fallback: Some(true),
    });

    let events = classify_brain_event(&event);

    assert!(matches!(
        events.as_slice(),
        [ShellEvent::Diagnostic(DiagnosticEvent::BrainError {
            code,
            message,
            speech_fallback: true,
        })]
            if code == "provider_unavailable" && message == "provider is offline"
    ));

    let mut state = ShellState::new();
    state.apply_brain_event(&event);
    assert_eq!(state.brain, BrainConnectionState::Disconnected);
    assert_eq!(
        state.last_diagnostic.as_deref(),
        Some("provider_unavailable: provider is offline")
    );
}
