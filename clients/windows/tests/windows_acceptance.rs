//! Deterministic Windows-client acceptance checks.
//!
//! These tests use the shared fake transport and OS backends. They do not
//! capture the desktop, launch an application, send input, or require a live
//! brain. The ignored test at the end is the explicit hand-off for checks that
//! genuinely require an elevated interactive Windows desktop.

use std::time::Duration;

use freefall_client_core::consent::Gate;
use freefall_client_core::fakes::{self, FakeHandles};
use freefall_client_core::privacy::{CaptureScope, TargetBinding};
use freefall_client_core::protocol::Mode;
use freefall_client_core::safety::{Decision, UserEvent, UserEventKind};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use freefall_windows::facade::{CaptureTarget, ShellRequest, build_plan};
use freefall_windows::shell::ShellMode;

const TIMEOUT: Duration = Duration::from_millis(200);

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: &str) {
        self.0
            .send_text(format!(
                "{{\"type\":\"{kind}\",\"id\":\"acceptance\",\"session\":\"s_acceptance\",\"ts\":1.0,\"data\":{data}}}"
            ))
            .unwrap();
    }

    fn next(&mut self) -> Incoming {
        match self.0.recv(TIMEOUT).unwrap().expect("client sent nothing") {
            message @ Incoming::Text(_) | message @ Incoming::Binary(_) => message,
            Incoming::Closed => panic!("client closed the test transport"),
        }
    }

    fn expect(&mut self, kind: &str) -> String {
        match self.next() {
            Incoming::Text(message) => {
                assert!(
                    message.contains(&format!("\"type\":\"{kind}\"")),
                    "unexpected brain message: {message}"
                );
                message
            }
            Incoming::Binary(_) => {
                assert_eq!(kind, "media", "unexpected binary media while expecting {kind}");
                "media".into()
            }
            Incoming::Closed => unreachable!("closed messages are rejected by next"),
        }
    }

    fn idle(&mut self) -> bool {
        self.0.recv(Duration::from_millis(20)).unwrap().is_none()
    }
}

fn session(mode: Mode) -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let target = (mode == Mode::Drive).then_some(TargetBinding { pid: 4242, start_time: 1 });
    let (backends, handles) = fakes::backends(target);
    let mut config = ClientConfig::new("freefall-windows/0.3");
    config.mode = mode;
    config.drive_consent = mode == Mode::Drive;
    if let Some(binding) = target {
        config.scope = CaptureScope::Private { display: 1, binding, name: "FixtureApp".into() };
    }

    let mut brain = Brain(brain_end);
    brain.say(
        "session.created",
        r#"{"session":"s_acceptance","brain":"freefall/0.3"}"#,
    );
    let mut client = Client::new(config, client_end, backends);
    client.start(Duration::from_secs(1)).unwrap();
    brain.expect("session.create");
    assert!(client.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    if target.is_some() { brain.expect("ax.elements"); }
    (client, brain, handles)
}

fn command(brain: &mut Brain, client: &mut Client<MemTransport>, commands: &str) -> String {
    brain.say("computer.commands", &format!(r#"{{"cmds":{commands}}}"#));
    client.pump(TIMEOUT).unwrap();
    brain.expect("computer.command.results")
}

fn esc(at: f64) -> UserEvent {
    UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t: at,
    }
}

#[test]
fn dry_run_plans_without_posting_input() {
    let request = ShellRequest {
        brain_url: "ws://127.0.0.1:8765/v1/session".into(),
        text: "type the safe fixture text".into(),
        mode: ShellMode::DryRun,
        capture: CaptureTarget::Screen,
        seconds: 10,
        privacy_accepted: true,
    };
    let plan = build_plan(&request).expect("accepted dry-run request must plan");
    assert_eq!(
        plan.args(),
        [
            "--brain",
            "ws://127.0.0.1:8765/v1/session",
            "--text",
            "type the safe fixture text",
            "--mode",
            "dry-run",
            "--seconds",
            "10",
            "--yes",
        ]
    );

    let (mut client, mut brain, handles) = session(Mode::DryRun);
    let results = command(
        &mut brain,
        &mut client,
        r#"[{"cmd_id":"click","line":"click 640 360","frame_seq":1,"mode":"dry-run"},{"cmd_id":"type","line":"type \"safe fixture\"","frame_seq":1,"mode":"dry-run"},{"cmd_id":"say","line":"say \"planned only\"","frame_seq":1,"mode":"dry-run"}]"#,
    );
    assert!(results.matches("\"ok\":true").count() >= 3, "{results}");
    assert!(results.contains("\"via\":\"dry-run\""), "{results}");
    assert!(results.contains("\"via\":\"noop\""), "{results}");
    assert!(handles.posted.borrow().is_empty(), "dry-run posted input");
}

#[test]
fn privacy_denial_sends_no_media_or_sharing_output() {
    let (_client_end, mut brain_end) = mem_pair();
    let mut gate = Gate::new(None, false, Box::new(|_| Some("n\n".into())));
    let recipients = vec!["provider.example".to_owned()];
    let mut output = Vec::new();

    let error = gate
        .check(&recipients, &mut |line| output.push(line))
        .expect_err("privacy denial must stop before the first frame");
    assert_eq!(error, "no screen sent: you did not accept");
    assert!(output.is_empty(), "sharing disclosure was emitted after denial");
    assert!(
        brain_end.recv(Duration::from_millis(20)).unwrap().is_none(),
        "privacy denial must not send a protocol message or media"
    );
}

#[test]
fn esc_twice_converges_at_the_client_boundary_and_stop_is_repeat_safe() {
    let (mut client, mut brain, handles) = session(Mode::Drive);
    let results = command(
        &mut brain,
        &mut client,
        r#"[{"cmd_id":"hold","line":"hold shift","frame_seq":1,"mode":"drive"},{"cmd_id":"wait","line":"wait 100","frame_seq":1,"mode":"drive"}]"#,
    );
    assert!(results.matches("\"ok\":true").count() >= 1, "{results}");
    assert_eq!(handles.held.borrow().names(), ["shift"]);

    assert_eq!(client.on_user_event(esc(1.0)).unwrap(), Decision::Interrupt);
    match brain.next() {
        Incoming::Text(message) if message.contains("\"type\":\"computer.command.results\"") => {
            assert!(message.contains("interrupted by the user"));
            loop {
                match brain.next() {
                    Incoming::Text(message) if message.contains("\"type\":\"computer.input.nack\"") => {
                        assert!(message.contains("\"scope\":\"user-input\""));
                        break;
                    }
                    Incoming::Text(message) if message.contains("\"type\":\"computer.command.results\"") => {}
                    Incoming::Binary(_) => panic!("unexpected media before the first safety NACK"),
                    Incoming::Text(message) => panic!("unexpected brain message: {message}"),
                    Incoming::Closed => panic!("client closed before the first safety NACK"),
                }
            }
        }
        Incoming::Text(message) => {
            assert!(message.contains("\"type\":\"computer.input.nack\""));
            assert!(message.contains("\"scope\":\"user-input\""));
        }
        Incoming::Binary(_) => panic!("unexpected media before the first safety NACK"),
        Incoming::Closed => panic!("client closed before the first safety NACK"),
    }
    assert_eq!(client.on_user_event(esc(1.3)).unwrap(), Decision::KillAll);
    let mut saw_escape_nack = false;
    let mut saw_command_results = false;
    while !saw_escape_nack || !saw_command_results {
        match brain.next() {
            Incoming::Text(message) if message.contains("\"type\":\"computer.input.nack\"") => {
                assert!(message.contains("\"scope\":\"escape\""));
                saw_escape_nack = true;
            }
            Incoming::Text(message) if message.contains("\"type\":\"computer.command.results\"") => {
                saw_command_results = true;
            }
            Incoming::Text(message) => panic!("unexpected brain message: {message}"),
            Incoming::Binary(_) => panic!("unexpected media after the second safety NACK"),
            Incoming::Closed => panic!("client closed before stop completed"),
        }
    }

    assert!(client.stopped());
    assert!(handles.held.borrow().is_empty(), "held input survived Esc twice");
    client.stop_now().unwrap();
    assert!(brain.idle(), "repeated stop emitted duplicate terminal messages");
}

#[test]
#[ignore = "requires an interactive elevated Windows desktop; run the documented real-device acceptance plan"]
fn live_desktop_acceptance_requires_manual_runner() {
    // Manual instructions: build/publish the WPF shell, install the MSI from
    // an Administrator PowerShell, then exercise the checklist on a disposable
    // Windows account with Notepad, a Store app, multiple monitors/DPI scales,
    // an elevated target, a secure field, tray recovery, and Esc twice. Record
    // the expected evidence before enabling this test for a real device.
}
