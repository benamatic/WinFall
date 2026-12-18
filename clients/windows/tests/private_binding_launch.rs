#![cfg(windows)]

use freefall_client_core::privacy::TargetBinding;
use freefall_windows::facade::{CaptureTarget, FacadeError, ShellMode, ShellRequest};
use freefall_windows::private_app_binding_from_listings;
use freefall_windows::win::{ApplicationListing, known_aliases};
use freefall_windows::winlist::ApplicationIdentity;

fn listing(display_name: &str, process_id: u32, target_pid: u32, window_handle: isize) -> ApplicationListing {
    ApplicationListing {
        identity: ApplicationIdentity {
            display_name: display_name.into(),
            executable: format!(r"C:\Apps\{display_name}.exe"),
            process_id,
            window_handle,
            app_user_model_id: None,
            launch_command: None,
            confidence: 100,
        },
        target_binding: TargetBinding {
            pid: target_pid,
            start_time: 100,
        },
        aliases: known_aliases(display_name),
    }
}

#[test]
fn launcher_constructs_binding_and_routes_it_through_strict_planning() {
    let binding = private_app_binding_from_listings("Editor", &[listing("Editor", 42, 42, 7)]).unwrap();
    assert_eq!(binding.target.pid, 42);
    assert_eq!(binding.window_handle, 7);

    let request = ShellRequest {
        brain_url: "ws://127.0.0.1:8765/v1/session".into(),
        text: "open the document".into(),
        mode: ShellMode::DryRun,
        capture: CaptureTarget::PrivateApp("Editor".into()),
        seconds: 10,
        privacy_accepted: true,
    };
    // The synthetic pid/window is intentionally not live. Reaching this
    // Windows-only revalidation error proves the launcher used strict
    // plan_with_private_binding rather than the legacy permissive plan.
    assert!(matches!(
        request.plan_with_private_binding(Some(binding)),
        Err(FacadeError::PrivateAppTargetInvalid(_))
    ));
}

#[test]
fn launcher_rejects_no_match_and_ambiguity() {
    assert!(
        private_app_binding_from_listings("Editor", &[])
            .unwrap_err()
            .contains("was not found")
    );
    assert!(
        private_app_binding_from_listings("Editor", &[listing("Editor", 42, 42, 7), listing("Editor", 43, 43, 8)])
            .unwrap_err()
            .contains("ambiguous")
    );
}

#[test]
fn launcher_rejects_process_or_window_identity_mismatch() {
    let process_error = private_app_binding_from_listings("Editor", &[listing("Editor", 42, 99, 7)]).unwrap_err();
    assert!(process_error.contains("inconsistent process identity"));

    let window_error = private_app_binding_from_listings("Editor", &[listing("Editor", 42, 42, 0)]).unwrap_err();
    assert!(window_error.contains("no live window identity"));
}
