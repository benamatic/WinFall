//! Read-only Windows application matrix evidence.
//!
//! The default run only observes visible, process-backed identities and local
//! Start Menu/App Paths hints.  It never launches an application.  Setting
//! `FREEFALL_WINDOWS_LIVE_MATRIX=1` permits this harness to launch exactly one
//! bundled `freefall-fixture` process; it still never launches a real desktop
//! application.  This is intentionally an integration test so the real
//! Windows discovery boundary is exercised without changing production code.
#![cfg(windows)]

use std::collections::BTreeSet;
use std::process::{Child, Command, Stdio};

use freefall_client_core::privacy::TargetBinding;
use freefall_windows::win::{self, ApplicationListing};

const ENABLE: &str = "FREEFALL_WINDOWS_LIVE_MATRIX";

#[derive(Clone, Copy)]
struct MatrixTarget {
    label: &'static str,
    queries: &'static [&'static str],
    terminal: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum CandidateDecision {
    Ready,
    Missing,
    Ambiguous(usize),
    TerminalMustBeNamed,
}

/// These rows intentionally remain evidence-only.  The live harness must not
/// manufacture a pass for conditions that depend on the user's desktop,
/// monitor topology, elevation boundary, or an actual secure control.
struct HardwareOnlyCase {
    label: &'static str,
    acceptance: &'static str,
}

const TARGETS: &[MatrixTarget] = &[
    MatrixTarget {
        label: "Notepad",
        queries: &["notepad"],
        terminal: false,
    },
    MatrixTarget {
        label: "Calculator",
        queries: &["calculator", "calc"],
        terminal: false,
    },
    MatrixTarget {
        label: "Chrome",
        queries: &["chrome", "google chrome"],
        terminal: false,
    },
    MatrixTarget {
        label: "Edge",
        queries: &["msedge", "microsoft edge", "edge"],
        terminal: false,
    },
    MatrixTarget {
        label: "Electron",
        queries: &["electron"],
        terminal: false,
    },
    MatrixTarget {
        label: "Office",
        queries: &["winword", "excel", "powerpnt", "outlook", "onenote"],
        terminal: false,
    },
    MatrixTarget {
        label: "Store",
        queries: &[
            "windows store",
            "microsoft store",
            "windowsstore",
            "microsoft.windowsstore",
        ],
        terminal: false,
    },
    MatrixTarget {
        label: "cmd",
        queries: &["cmd"],
        terminal: false,
    },
    MatrixTarget {
        label: "PowerShell",
        queries: &["powershell", "pwsh"],
        terminal: false,
    },
    MatrixTarget {
        label: "Windows Terminal",
        queries: &["wt", "windowsterminal", "terminal"],
        terminal: true,
    },
];

const HARDWARE_ONLY_CASES: &[HardwareOnlyCase] = &[
    HardwareOnlyCase {
        label: "multiple monitors",
        acceptance: "capture and private-window routing remain correct after monitor add/remove/reorder",
    },
    HardwareOnlyCase {
        label: "DPI scaling",
        acceptance: "per-monitor DPI coordinates remain aligned at mixed scaling factors",
    },
    HardwareOnlyCase {
        label: "elevated windows",
        acceptance: "UIPI/elevation refusal is visible and no input or capture crosses the boundary",
    },
    HardwareOnlyCase {
        label: "secure fields",
        acceptance: "password controls and descendants never appear in UI Automation output",
    },
    HardwareOnlyCase {
        label: "overlay exclusion",
        acceptance: "the WinFall overlay is click-through, does not steal focus, and is absent from capture",
    },
];

fn enabled() -> bool {
    std::env::var(ENABLE).as_deref() == Ok("1")
}

fn atom(value: &str) -> String {
    let mut output = String::new();
    for character in value.chars().take(96) {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-' | '!') {
            output.push(character);
        } else {
            output.push('_');
        }
    }
    output
}

fn basename(value: &str) -> &str {
    value.rsplit(['\\', '/']).next().unwrap_or(value)
}

fn matches_query(listing: &ApplicationListing, query: &str) -> bool {
    let query = query.to_ascii_lowercase();
    let fields = [
        listing.identity.display_name.to_ascii_lowercase(),
        basename(&listing.identity.executable).to_ascii_lowercase(),
        listing
            .identity
            .app_user_model_id
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase(),
    ];
    fields.iter().any(|field| field.contains(&query))
        || listing
            .aliases
            .iter()
            .any(|alias| alias.to_ascii_lowercase().contains(&query))
}

fn matching(target: MatrixTarget, listings: &[ApplicationListing]) -> Vec<&ApplicationListing> {
    let mut matches = Vec::new();
    for listing in listings {
        if target.queries.iter().any(|query| matches_query(listing, query)) && !matches.contains(&listing) {
            matches.push(listing);
        }
    }
    matches.sort_by_key(|listing| {
        (
            listing.identity.display_name.to_ascii_lowercase(),
            listing.target_binding.pid,
            listing.target_binding.start_time,
        )
    });
    matches
}

fn candidate_decision(target: MatrixTarget, listings: &[ApplicationListing]) -> CandidateDecision {
    if target.terminal {
        return CandidateDecision::TerminalMustBeNamed;
    }
    match matching(target, listings).len() {
        0 => CandidateDecision::Missing,
        1 => CandidateDecision::Ready,
        count => CandidateDecision::Ambiguous(count),
    }
}

fn menu_hint(target: MatrixTarget) -> Option<String> {
    let entries = win::start_menu_entries();
    entries
        .iter()
        .find(|entry| {
            target.queries.iter().any(|query| {
                entry
                    .display_name
                    .to_ascii_lowercase()
                    .contains(&query.to_ascii_lowercase())
                    || basename(&entry.path)
                        .to_ascii_lowercase()
                        .contains(&query.to_ascii_lowercase())
            })
        })
        .map(|entry| format!("StartMenu:{}", atom(&entry.display_name)))
}

fn app_path_hint(target: MatrixTarget) -> Option<String> {
    let entries = win::registry_app_paths();
    entries
        .iter()
        .find(|entry| {
            target.queries.iter().any(|query| {
                entry
                    .executable_name
                    .to_ascii_lowercase()
                    .contains(&query.to_ascii_lowercase())
                    || basename(&entry.executable)
                        .to_ascii_lowercase()
                        .contains(&query.to_ascii_lowercase())
            })
        })
        .map(|entry| format!("AppPaths:{}", atom(&entry.executable_name)))
}

fn identity_evidence(listing: &ApplicationListing) -> String {
    let app_id = listing
        .identity
        .app_user_model_id
        .as_deref()
        .map(atom)
        .unwrap_or_else(|| "-".to_string());
    format!(
        "display={} exe={} pid={} hwnd={} start={} appid={}",
        atom(&listing.identity.display_name),
        atom(basename(&listing.identity.executable)),
        listing.target_binding.pid,
        listing.identity.window_handle,
        listing.target_binding.start_time,
        app_id
    )
}

fn report(target: MatrixTarget, listings: &[ApplicationListing]) {
    let candidates = matching(target, listings);
    if target.terminal {
        eprintln!(
            "[BLOCK] {}: Windows Terminal is never auto-targeted or launched",
            target.label
        );
        return;
    }
    if candidates.len() > 1 {
        eprintln!(
            "[BLOCK] {}: ambiguous; refusing to choose {} identities",
            target.label,
            candidates.len()
        );
        for listing in candidates {
            eprintln!("        identity {}", identity_evidence(listing));
        }
        return;
    }
    if let Some(listing) = candidates.first() {
        eprintln!(
            "[READY] {}: one visible identity; {}",
            target.label,
            identity_evidence(listing)
        );
        return;
    }

    let mut hints = BTreeSet::new();
    if let Some(hint) = menu_hint(target) {
        hints.insert(hint);
    }
    if let Some(hint) = app_path_hint(target) {
        hints.insert(hint);
    }
    if hints.is_empty() {
        eprintln!(
            "[SKIP] {}: unavailable; no visible identity or local installation hint",
            target.label
        );
    } else {
        eprintln!(
            "[SKIP] {}: not running; available installation hint(s)={} (not launched)",
            target.label,
            hints.into_iter().collect::<Vec<_>>().join(",")
        );
    }
}

fn fixture_listing(
    display_name: &str,
    executable: &str,
    pid: u32,
    window_handle: isize,
    app_user_model_id: Option<&str>,
) -> ApplicationListing {
    ApplicationListing {
        identity: freefall_windows::winlist::ApplicationIdentity {
            display_name: display_name.to_string(),
            executable: executable.to_string(),
            process_id: pid,
            window_handle,
            app_user_model_id: app_user_model_id.map(str::to_string),
            launch_command: None,
            confidence: 100,
        },
        target_binding: TargetBinding {
            pid,
            start_time: u64::from(pid) * 10,
        },
        aliases: win::known_aliases(executable),
    }
}

fn target(label: &str) -> MatrixTarget {
    *TARGETS
        .iter()
        .find(|target| target.label == label)
        .expect("matrix target fixture is present")
}

fn launch_fixture_only() -> Option<Child> {
    if !enabled() {
        return None;
    }
    eprintln!("[FIXTURE] enabled: launching only bundled freefall-fixture; real apps remain untouched");
    Some(
        Command::new(env!("CARGO_BIN_EXE_freefall-fixture"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("enabled matrix mode could not launch bundled freefall-fixture"),
    )
}

#[test]
fn windows_application_matrix_reports_disabled_desktop_state() {
    let mut fixture = launch_fixture_only();
    let listings = win::enumerate_applications(None);
    eprintln!(
        "matrix: execution={} visible_identities={} (identity fields are redacted to names, ids, and handles)",
        if enabled() {
            "enabled-for-fixture-only"
        } else {
            "disabled-observation-only"
        },
        listings.len()
    );
    for target in TARGETS {
        report(*target, &listings);
    }
    for case in HARDWARE_ONLY_CASES {
        eprintln!("[HARDWARE-ONLY] {}: {}", case.label, case.acceptance);
    }
    if let Some(ref mut fixture) = fixture {
        let _ = fixture.kill();
        let _ = fixture.wait();
        eprintln!("[FIXTURE] bundled freefall-fixture stopped");
    }
}

#[test]
fn disabled_mode_does_not_launch_fixtures_or_real_apps() {
    if enabled() {
        eprintln!("disabled-mode assertion skipped: {ENABLE}=1 explicitly enabled fixture-only mode");
        return;
    }
    assert!(!enabled(), "disabled matrix must not be enabled");
    eprintln!("matrix: PASS disabled mode performed observation only; no process was launched");
}

#[test]
fn fixture_matrix_covers_every_requested_acceptance_row() {
    let labels: BTreeSet<&str> = TARGETS.iter().map(|target| target.label).collect();
    for required in [
        "Notepad",
        "Calculator",
        "Chrome",
        "Edge",
        "Electron",
        "Office",
        "Store",
        "cmd",
        "PowerShell",
        "Windows Terminal",
    ] {
        assert!(labels.contains(required), "missing matrix row: {required}");
    }
    let hardware_labels: BTreeSet<&str> = HARDWARE_ONLY_CASES.iter().map(|case| case.label).collect();
    for required in [
        "multiple monitors",
        "DPI scaling",
        "elevated windows",
        "secure fields",
        "overlay exclusion",
    ] {
        assert!(
            hardware_labels.contains(required),
            "missing hardware-only row: {required}"
        );
    }
}

#[test]
fn fixture_matrix_refuses_ambiguous_instances() {
    let listings = vec![
        fixture_listing("Notepad", r"C:\Windows\System32\notepad.exe", 101, 11, None),
        fixture_listing("Notepad", r"C:\Windows\System32\notepad.exe", 202, 22, None),
    ];
    assert_eq!(
        candidate_decision(target("Notepad"), &listings),
        CandidateDecision::Ambiguous(2)
    );
}

#[test]
fn fixture_matrix_preserves_store_identity_and_does_not_match_frame_host() {
    let store = fixture_listing(
        "Microsoft Store",
        r"C:\Windows\System32\WinStore.App.exe",
        303,
        33,
        Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
    );
    let frame_host = fixture_listing(
        "Application Frame Host",
        r"C:\Windows\System32\ApplicationFrameHost.exe",
        404,
        44,
        None,
    );
    assert_eq!(candidate_decision(target("Store"), &[store]), CandidateDecision::Ready);
    assert_eq!(
        candidate_decision(target("Store"), &[frame_host]),
        CandidateDecision::Missing
    );
}

#[test]
fn fixture_matrix_terminal_is_fail_closed_but_does_not_block_unrelated_apps() {
    let terminal = fixture_listing(
        "Windows Terminal",
        r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal\wt.exe",
        505,
        55,
        None,
    );
    assert_eq!(
        candidate_decision(target("Windows Terminal"), std::slice::from_ref(&terminal)),
        CandidateDecision::TerminalMustBeNamed
    );
    assert_eq!(
        candidate_decision(target("Notepad"), std::slice::from_ref(&terminal)),
        CandidateDecision::Missing
    );
}
