//! OS-neutral acceptance checklist for the Windows shell boundary.
//!
//! These tests intentionally stop at public, deterministic contracts.  They
//! do not start a brain, inspect the desktop, launch an application, read a
//! secret, or require Windows APIs.  The real-desktop gaps are listed in the
//! final test so this file remains the acceptance checklist for the shell
//! slice rather than an end-to-end desktop test.

use freefall_client_core::protocol::{BrainEvent, ConfirmRequest, SessionCreated};
use freefall_windows::facade::{CaptureTarget, FacadeError, ShellRequest, build_plan};
use freefall_windows::shell::{
    BrainConnectionState, DiagnosticEvent, ModeSelectionError, PrivacyEvent, SafetyEvent, ShellEvent, ShellIntent,
    ShellMode, ShellState, TaskStatus, classify_brain_event, stop_now, submit_text,
};
use freefall_windows::winlist::{ApplicationCandidate, ApplicationIdentity, resolve_application};

fn candidate(
    display_name: &str,
    executable: &str,
    process_id: u32,
    window_handle: isize,
    app_user_model_id: Option<&str>,
    confidence: u8,
) -> ApplicationCandidate {
    ApplicationCandidate {
        display_name: display_name.into(),
        executable: executable.into(),
        process_id,
        window_handle,
        app_user_model_id: app_user_model_id.map(str::to_owned),
        launch_command: None,
        confidence,
        title: "private acceptance fixture title".into(),
    }
}

fn accepted_request() -> ShellRequest {
    ShellRequest {
        brain_url: "ws://127.0.0.1:8765/v1/session".into(),
        text: "open the acceptance fixture".into(),
        mode: ShellMode::DryRun,
        capture: CaptureTarget::Screen,
        seconds: 15,
        privacy_accepted: true,
    }
}

#[test]
fn port_acceptance_checklist() {
    // 1. Public shell facade: the accepted request becomes an explicit,
    // deterministic client invocation, while unsafe/unfinished requests do
    // not become process arguments.
    let plan = build_plan(&accepted_request()).expect("accepted shell request must plan");
    assert_eq!(
        plan.args(),
        [
            "--brain",
            "ws://127.0.0.1:8765/v1/session",
            "--text",
            "open the acceptance fixture",
            "--mode",
            "dry-run",
            "--seconds",
            "15",
            "--yes",
        ]
    );

    let defaults = ShellRequest::default();
    assert_eq!(defaults.mode, ShellMode::DryRun);
    assert_eq!(defaults.capture, CaptureTarget::Screen);
    assert!(!defaults.privacy_accepted);
    assert_eq!(
        build_plan(&defaults),
        Err(FacadeError::TaskTextEmpty),
        "an empty default request must not launch a client"
    );

    let mut drive_request = accepted_request();
    drive_request.mode = ShellMode::Drive;
    assert_eq!(build_plan(&drive_request), Err(FacadeError::DriveModeUnavailable));

    let mut background_request = accepted_request();
    background_request.mode = ShellMode::Background;
    assert_eq!(
        build_plan(&background_request),
        Err(FacadeError::BackgroundRequiresPrivateApp)
    );

    // 2. Safe shell state: dry-run is the initial mode and Drive is absent
    // until an explicit capability/consent boundary enables it. Removing
    // that capability safely returns the state to dry-run.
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
    state.set_drive_available(true);
    assert!(state.set_mode(ShellMode::Drive).is_ok());
    state.set_drive_available(false);
    assert_eq!(state.mode, ShellMode::DryRun);
    assert!(!state.available_modes().contains(&ShellMode::Drive));

    // 3. Stop-now contract: the shell emits a typed, standalone intent. It
    // carries no task text and therefore cannot be confused with submission.
    assert_eq!(stop_now(), ShellIntent::StopNow);
    assert!(matches!(submit_text("acceptance task"), Ok(ShellIntent::SubmitText(_))));
    assert!(submit_text(" \n\t ").is_err());

    // 4. Shell event boundary: connection/privacy disclosure, confirmation,
    // task updates, and safety protocol events remain typed display events.
    let session = BrainEvent::SessionCreated(SessionCreated {
        session: "acceptance-session".into(),
        brain: "brain.local".into(),
        provider: Some("provider.local".into()),
        provider_local: None,
        decider: Some("decider.local".into()),
        stt: Some("stt.local".into()),
        frame_reuse: None,
        voice_local: Some(true),
        owner_proof: None,
    });
    let events = classify_brain_event(&session);
    assert!(matches!(
        events.as_slice(),
        [
            ShellEvent::Diagnostic(DiagnosticEvent::SessionConnected { session, brain }),
            ShellEvent::Privacy(PrivacyEvent::SessionRecipients {
                brain: privacy_brain,
                provider: Some(provider),
                decider: Some(decider),
                stt: Some(stt),
                ..
            })
        ] if session == "acceptance-session"
            && brain == "brain.local"
            && privacy_brain == "brain.local"
            && provider == "provider.local"
            && decider == "decider.local"
            && stt == "stt.local"
    ));

    let mut state = ShellState::new();
    assert_eq!(state.apply_brain_event(&session).len(), 2);
    assert_eq!(state.brain, BrainConnectionState::Connected);

    let confirmation = BrainEvent::ConfirmRequest(ConfirmRequest {
        confirm_id: "confirm-acceptance".into(),
        cmd_id: Some("command-acceptance".into()),
        summary: "Submit the acceptance fixture".into(),
        countdown_s: 2.0,
    });
    assert!(matches!(
        classify_brain_event(&confirmation).as_slice(),
        [ShellEvent::Safety(SafetyEvent::ConfirmationRequested {
            confirm_id,
            cmd_id: Some(cmd_id),
            summary,
            countdown_s,
        })]
            if confirm_id == "confirm-acceptance"
                && cmd_id == "command-acceptance"
                && summary == "Submit the acceptance fixture"
                && (*countdown_s - 2.0).abs() < f64::EPSILON
    ));
    assert!(matches!(
        classify_brain_event(&BrainEvent::Other("computer.safety.finished".into())).as_slice(),
        [ShellEvent::Safety(SafetyEvent::Protocol { kind })]
            if kind == "computer.safety.finished"
    ));

    let task = BrainEvent::TaskUpdated(freefall_client_core::protocol::TaskUpdated {
        task_id: "task-acceptance".into(),
        state: "done".into(),
        title: "Acceptance fixture".into(),
        origin: Some("user".into()),
    });
    state.apply_brain_event(&task);
    assert!(matches!(
        state.task,
        Some(freefall_windows::shell::TaskEvent::Updated {
            state: TaskStatus::Done,
            ..
        })
    ));

    // 5. Application identity: matching is deterministic, one process with
    // several windows is one identity, and distinct matching processes are
    // refused rather than silently selected.
    let one_process = vec![
        candidate("Editor", r"C:\Apps\Editor.exe", 42, 20, None, 90),
        candidate("Editor", r"C:\Apps\Editor.exe", 42, 10, None, 100),
    ];
    let identity = resolve_application(&one_process, "editor.exe").expect("one process must resolve");
    assert_eq!(
        identity,
        ApplicationIdentity {
            display_name: "Editor".into(),
            executable: r"C:\Apps\Editor.exe".into(),
            process_id: 42,
            window_handle: 10,
            app_user_model_id: None,
            launch_command: None,
            confidence: 100,
        }
    );

    let ambiguous = vec![
        candidate("Editor", r"C:\Apps\Editor.exe", 42, 10, None, 100),
        candidate("Editor", r"C:\Apps\Editor.exe", 43, 11, None, 100),
    ];
    let error = resolve_application(&ambiguous, "Editor").expect_err("two processes must be refused");
    assert!(error.contains("ambiguous application match"), "{error}");
    assert!(
        !error.contains("pid"),
        "diagnostics must not invent a pid label: {error}"
    );

    let store = vec![
        candidate(
            "Store App",
            r"C:\Windows\System32\ApplicationFrameHost.exe",
            50,
            1,
            Some("Contoso.Store_abc!App"),
            100,
        ),
        candidate(
            "Store App",
            r"C:\Apps\ContosoStore.exe",
            51,
            2,
            Some("Contoso.Store_abc!App"),
            100,
        ),
    ];
    assert_eq!(
        resolve_application(&store, "contoso.store_ABC!app").unwrap().process_id,
        51
    );

    let terminal = vec![candidate(
        "WindowsTerminal",
        r"C:\Windows\System32\WindowsTerminal.exe",
        60,
        3,
        None,
        100,
    )];
    let terminal_error = resolve_application(&terminal, "notepad").expect_err("terminal tabs are unsafe");
    assert!(terminal_error.contains("Windows Terminal"), "{terminal_error}");
}
