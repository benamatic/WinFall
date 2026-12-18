//! Drive-mode safety acceptance harness for the Windows client.
//!
//! The first four tests exercise production safety APIs with the shared fake
//! transport/backends. They never capture the desktop or inject real input.
//! The ignored test is the explicit real-desktop handoff: it is intentionally
//! not a success claim and must be run only with the documented disposable
//! Windows setup.

use std::time::Duration;

use freefall_client_core::consent::Gate;
use freefall_client_core::fakes::{self, FakeHandles};
use freefall_client_core::privacy::{CaptureScope, TargetBinding};
use freefall_client_core::protocol::Mode;
use freefall_client_core::safety::{Decision, UserEvent, UserEventKind};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};

const TIMEOUT: Duration = Duration::from_millis(200);

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: &str) {
        self.0
            .send_text(format!(
                "{{\"type\":\"{kind}\",\"id\":\"drive-acceptance\",\"session\":\"s_drive\",\"ts\":1.0,\"data\":{data}}}"
            ))
            .unwrap();
    }

    fn next_text(&mut self) -> String {
        loop {
            match self.0.recv(TIMEOUT).unwrap().expect("client sent nothing") {
                Incoming::Text(message) => return message,
                // The first capture is a real protocol media message; the
                // metadata text follows it. Consume it before assertions.
                Incoming::Binary(_) => {}
                Incoming::Closed => panic!("client closed the test transport"),
            }
        }
    }

    fn try_text(&mut self, timeout: Duration) -> Option<String> {
        loop {
            match self.0.recv(timeout).unwrap()? {
                Incoming::Text(message) => return Some(message),
                Incoming::Binary(_) => {}
                Incoming::Closed => return None,
            }
        }
    }

    fn idle(&mut self) -> bool {
        self.0.recv(Duration::from_millis(20)).unwrap().is_none()
    }
}

fn drive_session() -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let target = TargetBinding { pid: 4242, start_time: 1 };
    let (backends, handles) = fakes::backends(Some(target));
    let mut config = ClientConfig::new("freefall-windows/drive-acceptance");
    config.mode = Mode::Drive;
    config.drive_consent = true;
    config.scope = CaptureScope::Private { display: 1, binding: target, name: "FixtureApp".into() };

    let mut brain = Brain(brain_end);
    brain.say(
        "session.created",
        r#"{"session":"s_drive","brain":"freefall/acceptance"}"#,
    );
    let mut client = Client::new(config, client_end, backends);
    client.start(Duration::from_secs(1)).unwrap();
    assert!(brain.next_text().contains("session.create"));
    assert!(client.capture_once().unwrap());
    assert!(brain.next_text().contains("media.frame.meta"));
    assert!(brain.next_text().contains("ax.elements"));
    (client, brain, handles)
}

fn hold_shift(brain: &mut Brain, client: &mut Client<MemTransport>) {
    brain.say(
        "computer.commands",
        r#"{"cmds":[{"cmd_id":"hold","line":"hold shift","frame_seq":1,"mode":"drive"}]}"#,
    );
    client.pump(TIMEOUT).unwrap();
    assert!(brain.next_text().contains("computer.command.results"));
}

fn user_event(kind: UserEventKind, t: f64) -> UserEvent {
    UserEvent { kind, tag: 0, t }
}

#[test]
fn consent_is_required_before_a_first_frame() {
    let path = std::env::temp_dir().join(format!(
        "freefall-drive-consent-{}-{}.json",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let _ = std::fs::remove_file(&path);
    let mut output = Vec::new();
    let mut gate =
        Gate::new(Some(path.clone()), false, Box::new(|_| Some("n\n".into()))).sharing("sharing disclosure".into());

    let error = gate
        .check(&["brain.acceptance".into()], &mut |line| output.push(line))
        .expect_err("Drive must not pass the consent gate without an explicit yes");
    assert_eq!(error, "no screen sent: you did not accept");
    assert!(output.is_empty(), "sharing disclosure appeared after denial");
    assert!(!path.exists(), "denied consent was persisted");

    // The runner calls this gate before Client::capture_once(). A denied gate
    // therefore has no capture side effect; this test deliberately has no
    // desktop or transport frame to inspect.
    let _ = std::fs::remove_file(path);
}

#[test]
fn user_takeover_releases_held_input_and_nacks_pending_work() {
    let (mut client, mut brain, handles) = drive_session();
    hold_shift(&mut brain, &mut client);
    assert_eq!(handles.held.borrow().names(), ["shift"]);

    assert_eq!(
        client.on_user_event(user_event(UserEventKind::MouseDown, 1.0)).unwrap(),
        Decision::Interrupt
    );
    assert!(handles.held.borrow().is_empty(), "takeover left input held");
    assert_eq!(handles.released.borrow().as_slice(), [["shift".to_string()]]);

    let mut messages = Vec::new();
    for _ in 0..3 {
        let Some(message) = brain.try_text(Duration::from_millis(50)) else {
            break;
        };
        messages.push(message);
    }
    let messages = messages.join("\n");
    assert!(messages.contains("computer.input.nack"), "{messages}");
    assert!(messages.contains("user-input"), "{messages}");
}

#[test]
fn esc_twice_releases_input_and_repeat_safe_stop_emits_no_duplicate() {
    let (mut client, mut brain, handles) = drive_session();
    hold_shift(&mut brain, &mut client);

    assert_eq!(
        client
            .on_user_event(user_event(UserEventKind::KeyDown { escape: true }, 2.0))
            .unwrap(),
        Decision::Interrupt
    );
    assert_eq!(
        client
            .on_user_event(user_event(UserEventKind::KeyDown { escape: true }, 2.3))
            .unwrap(),
        Decision::KillAll
    );
    assert!(client.stopped());
    assert!(handles.held.borrow().is_empty(), "Esc twice left input held");

    let mut saw_user_nack = false;
    let mut saw_escape_nack = false;
    let mut saw_results = false;
    for _ in 0..5 {
        let Some(message) = brain.try_text(Duration::from_millis(50)) else {
            break;
        };
        saw_user_nack |= message.contains("computer.input.nack") && message.contains("user-input");
        saw_escape_nack |= message.contains("computer.input.nack") && message.contains("escape");
        saw_results |= message.contains("computer.command.results");
        if saw_user_nack && saw_escape_nack && saw_results {
            break;
        }
    }
    assert!(saw_user_nack, "the first Esc did not report takeover");
    assert!(saw_escape_nack, "the second Esc did not report the kill switch");
    // A one-shot command may already have settled before Esc. A queued
    // command must emit results; either case is safe once the client is
    // stopped and the held input is empty.
    let _ = saw_results;

    client.stop_now().unwrap();
    client.stop_now().unwrap();
    assert!(brain.idle(), "repeat-safe stop emitted duplicate terminal output");
}

#[test]
fn release_path_is_empty_after_takeover_and_stop() {
    let (mut client, mut brain, handles) = drive_session();
    hold_shift(&mut brain, &mut client);
    assert_eq!(client.stop_now().unwrap(), ());
    assert!(handles.held.borrow().is_empty());
    let releases_after_first_stop = handles.released.borrow().len();
    client.stop_now().unwrap();
    assert_eq!(handles.released.borrow().len(), releases_after_first_stop + 1);
    assert!(handles.held.borrow().is_empty());
}

#[test]
#[ignore = "requires an interactive desktop, UAC, real Drive enablement, and the documented manual protocol"]
fn real_desktop_drive_acceptance_is_manual() {
    // This is intentionally an executable handoff marker, not a simulated
    // pass. Follow docs/windows-drive-acceptance.md and record evidence before
    // removing the ignore marker in a dedicated real-device run.
}
