//! Freefall client for Windows.
//!
//! The session, protocol, safety and privacy rules come from
//! `freefall-client-core`. This crate adds the Windows backends:
//!
//! - capture: Windows.Graphics.Capture. Full screen (the default): one
//!   monitor item. Private mode (opt-in): one item per top-level window of
//!   the bound process (pid plus creation time), composited on black; no
//!   window, no frame ([`frame`], [`winlist`], `win::capture`).
//! - accessibility: UI Automation, one cache request on the target's own
//!   windows; password fields are never read ([`uia`], `win::ax`).
//! - input: UIA patterns (Invoke, Toggle, Select, Value, SetFocus) for
//!   element lines and posted window messages for raw lines in background
//!   mode, never moving the pointer ([`background`]); SendInput tagged with
//!   EVENT_TAG only in drive mode, refused while a modifier is held ([`keys`]).
//! - user monitor: low-level keyboard and mouse hooks; Esc twice stops
//!   everything, user input takes over ([`hooks`], `win::monitor`).
//!
//! Everything that decides something is OS-neutral and tested on any OS.
//! The `win` module only calls the Windows APIs and is compiled on Windows
//! (checked from a Mac with `make check-windows`).

pub mod audio;
pub mod background;
pub mod brain;
pub mod credentials;
pub mod events;
pub mod facade;
pub mod frame;
pub mod hooks;
pub mod keys;
pub mod live;
pub mod persistent;
pub mod shell;
pub mod speech;
pub mod uia;
pub mod winlist;

#[cfg(windows)]
pub mod win;

use freefall_client_core::consent::Gate;
use freefall_client_core::fakes;
use freefall_client_core::runner::{self, Args, FAKE_TARGET, RunHooks};

pub const CLIENT_NAME: &str = concat!(
    "freefall-windows/",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR")
);

/// Shown before the first frame: what is shared, with whom, and how to stop.
pub fn disclosure(a: &Args) -> String {
    let what = match &a.private {
        Some(name) => format!("only the windows of {name} (Private mode)"),
        None if a.desktop_drive_consent => "your entire virtual desktop (all active displays)".into(),
        None => "your full screen (display 1)".into(),
    };
    let drive = if a.desktop_drive_consent {
        "Desktop Drive may move your global pointer and send keyboard input across eligible desktop apps. User input interrupts it. "
    } else if a.mode == freefall_client_core::protocol::Mode::Drive {
        "Private Drive may move your pointer and send keyboard input to the selected app. User input interrupts it. "
    } else if a.background_screen_consent {
        "Screen-wide Background may act in different apps on the shared display. The user's pointer stays put. "
    } else {
        ""
    };
    format!(
        "Freefall is sharing {what} with the brain at {} until this run ends. {drive}\
         Windows draws a yellow border around what is shared. Press Esc twice to stop everything. \
         Esc twice may not reach Freefall while a window running as administrator has focus; \
         click another window first, or close this terminal to stop.",
        a.brain
    )
}

/// The binary: `--fake` runs the fake backends on any OS; otherwise the real
/// Windows backends (Windows only).
pub fn main() -> i32 {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|argument| argument == "--capture-wav") {
        return capture_wav_command(&args[1..]);
    }
    let persistent = args.iter().position(|arg| arg == "--session").map(|index| args.remove(index)).is_some();
    let drive_consent = args.iter().position(|arg| arg == "--private-drive-consent")
        .map(|index| args.remove(index)).is_some();
    let desktop_drive_consent = args.iter().position(|arg| arg == "--desktop-drive-consent")
        .map(|index| args.remove(index)).is_some();
    if desktop_drive_consent && !persistent {
        eprintln!("--desktop-drive-consent requires --session");
        return 2;
    }
    let background_screen_consent = args.iter().position(|arg| arg == "--background-screen-consent")
        .map(|index| args.remove(index)).is_some();
    if drive_consent && !persistent {
        eprintln!("--private-drive-consent requires --session");
        return 2;
    }
    if background_screen_consent && !persistent {
        eprintln!("--background-screen-consent requires --session");
        return 2;
    }
    let mut a = match runner::parse_args_with_desktop_consent(&args, drive_consent, background_screen_consent, desktop_drive_consent) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if !persistent && a.action_rate_per_minute.is_some() {
        eprintln!("--action-rate-per-minute requires --session");
        return 2;
    }
    if persistent && !a.fake {
        a.action_rate_per_minute.get_or_insert(60);
    }
    if persistent && (a.text.is_some() || a.seconds == 0 || (!a.fake && !a.yes)) {
        eprintln!("--session uses stdin requests, a positive --seconds, and requires --yes for real capture");
        return 2;
    }
    let print = |line: String| println!("{line}");
    let result = if a.fake {
        // --fake never starts a brain: it is the Start menu entry's check
        // for one that already answers.
        let backends = fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0;
        if persistent {
            persistent::run(&a, backends, RunHooks::fake())
        } else {
            runner::run_with_output(CLIENT_NAME, &a, backends, RunHooks::fake(), print).map_err(explain)
        }
    } else {
        run_real(&a, persistent, print)
    };
    runner::exit_code(result)
}

/// Capture one bounded local microphone sample for the WPF shell's speech
/// button. This is deliberately a separate, non-agent command: it never
/// opens a screen, starts a brain, or sends audio anywhere. The caller owns
/// the temporary WAV lifecycle and may immediately hand it to the local
/// Parakeet runtime.
fn capture_wav_command(args: &[String]) -> i32 {
    use std::time::Duration;

    let parsed: Result<(String, u64, Option<String>), String> = (|| {
        let mut output = None;
        let mut seconds = 3u64;
        let mut device_id = None;
        let mut index = 0;
        while index < args.len() {
            let flag = &args[index];
            let value = |index: &mut usize| -> Result<String, String> {
                *index += 1;
                args.get(*index)
                    .cloned()
                    .ok_or_else(|| format!("{flag} needs a value"))
            };
            match flag.as_str() {
                "--path" => output = Some(value(&mut index)?),
                "--seconds" => {
                    seconds = value(&mut index)?.parse().map_err(|_| "seconds must be a number".to_owned())?;
                }
                "--device-id" => device_id = Some(value(&mut index)?),
                "--help" | "-h" => return Err("__help__".to_owned()),
                path if !path.starts_with('-') && output.is_none() => output = Some(path.to_owned()),
                other => return Err(format!("unknown capture argument {other}")),
            }
            index += 1;
        }
        let output = output.ok_or_else(|| "--capture-wav requires --path FILE".to_owned())?;
        Ok((output, seconds, device_id))
    })();
    let (output, seconds, device_id) = match parsed {
        Ok(parsed) => parsed,
        Err(error) if error == "__help__" => {
            eprintln!("usage: --capture-wav FILE [--seconds N] [--device-id ID]");
            return 0;
        }
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    if !(1..=30).contains(&seconds) {
        eprintln!("capture seconds must be between 1 and 30");
        return 2;
    }
    let limits = match audio::CaptureLimits::new(
        Duration::from_secs(seconds),
        audio::MAX_CAPTURE_SAMPLES,
    ) {
        Ok(limits) => limits,
        Err(error) => {
            eprintln!("audio capture limits invalid: {error}");
            return 2;
        }
    };
    let stop = audio::CaptureStop::new();
    let capture = match device_id.as_deref() {
        // The WPF compatibility enumerator exposes wave-in labels while the
        // actual capture backend uses stable WASAPI endpoint IDs. Treat those
        // labels as the user's Windows default rather than guessing at an ID.
        None => audio::capture_default_input_device(limits, &stop),
        Some(id) if id.starts_with("wave-in:") => audio::capture_default_input_device(limits, &stop),
        Some(id) => audio::capture_input_device(id, limits, &stop),
    };
    let capture = match capture {
        Ok(capture) => capture,
        Err(error) => {
            eprintln!("microphone capture failed: {error}");
            return 1;
        }
    };

    if let Err(error) = write_pcm16_wav(&output, capture.sample_rate, &capture.samples) {
        eprintln!("microphone WAV write failed: {error}");
        return 1;
    }
    0
}

fn write_pcm16_wav(path: &str, sample_rate: u32, samples: &[i16]) -> std::io::Result<()> {
    use std::io::Write;

    let data_bytes = u32::try_from(samples.len().saturating_mul(2))
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "capture is too large"))?;
    let riff_bytes = 36u32
        .checked_add(data_bytes)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "WAV size overflow"))?;
    let mut file = std::fs::File::create(path)?;
    file.write_all(b"RIFF")?;
    file.write_all(&riff_bytes.to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&sample_rate.to_le_bytes())?;
    file.write_all(&(sample_rate.saturating_mul(2)).to_le_bytes())?;
    file.write_all(&2u16.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data_bytes.to_le_bytes())?;
    for sample in samples {
        file.write_all(&sample.to_le_bytes())?;
    }
    file.flush()
}

/// A real run, with the bundled brain started first when none listens
/// (public #1213), before anything is shared.
fn run_real(a: &Args, persistent: bool, print: impl FnMut(String)) -> Result<(), String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let ensured = brain::ensure_selected(&a.brain, &exe, brain::START_WAIT, a.expected_provider.as_deref(), persistent)?;
    let mut started = ensured.started;
    if let Some(b) = &started {
        for note in b.notes() {
            eprintln!("brain: {note}");
        }
    }
    // The brain may listen on the next free port (another program held the asked one).
    let a = &Args {
        brain: ensured.url,
        ..a.clone()
    };
    let owner_token = ensured.owner_token;
    // A run without --text only checks the connection: no capture backend,
    // no input hooks; the fake ones stand in and no frame is sent. It still
    // proves the token of the brain this run started.
    let result = if a.text.is_none() && !persistent {
        let backends = fakes::backends(None).0;
        let hooks = RunHooks {
            owner_token,
            ..RunHooks::fake()
        };
        runner::run_with_output(CLIENT_NAME, a, backends, hooks, print)
    } else {
        real(a, owner_token, persistent, print)
    };
    match &mut started {
        // The brain this run started: if it died, its own output says why.
        Some(b) => result.map_err(|e| match b.exited() {
            Some(why) => format!("{e}\n{why}"),
            None => e,
        }),
        None => result.map_err(explain),
    }
}

/// "cannot reach the brain" alone does not say what to do: add how to start
/// one. Only for a brain this run did not start.
pub fn explain(error: String) -> String {
    if error.starts_with("cannot reach the brain:") {
        format!("{error}\n{}", brain::START_HINT)
    } else {
        error
    }
}

#[cfg(windows)]
fn real(a: &Args, owner_token: Option<String>, persistent: bool, output: impl FnMut(String)) -> Result<(), String> {
    win::init()?;
    let binding = a
        .private
        .as_deref()
        .map(|name| {
            let listings = win::enumerate_applications(Some(name));
            private_app_binding_from_listings(name, &listings)
        })
        .transpose()?;
    if let (Some(name), Some(binding)) = (a.private.as_deref(), binding.as_ref()) {
        strict_private_plan(a, name, binding)?;
    }
    let target = binding.as_ref().map(|binding| binding.target);
    let background = a.mode == freefall_client_core::protocol::Mode::Background;
    let backends = if a.desktop_drive_consent {
        let max_edge = if a.expected_provider.as_deref().is_some_and(|provider| provider.starts_with("ollama:")) { 1280 } else { 2048 };
        win::desktop_drive_backends(max_edge)?
    } else if persistent
        && a.expected_provider.as_deref().is_some_and(|provider| provider.starts_with("ollama:"))
    {
        // Match the original Mac client's 1280-pixel capture cap for local vision latency.
        win::backends_with_max_edge(target, background, 1280)?
    } else {
        win::backends(target, background)?
    };
    let monitor = win::monitor::Monitor::start()?;
    let hooks = RunHooks {
        // Unused without --private (full screen binds nothing).
        target: target.unwrap_or(FAKE_TARGET),
        // The session owns the monitor; the hooks come off when it ends.
        user_events: Box::new(move || monitor.drain()),
        // What is shared, printed once the user said yes.
        consent: Some(Gate::terminal(a.yes).sharing(disclosure(a))),
        owner_token,
    };
    if persistent {
        persistent::run(a, backends, hooks)
    } else {
        runner::run_with_output(CLIENT_NAME, a, backends, hooks, output)
    }
}

#[cfg(windows)]
fn strict_private_plan(
    a: &Args,
    name: &str,
    binding: &facade::PrivateAppBinding,
) -> Result<facade::ClientInvocationPlan, String> {
    let request = facade::ShellRequest {
        brain_url: a.brain.clone(),
        // A connection-only launch does not capture, but using a non-empty
        // sentinel keeps the same strict request path available for both
        // launch forms. The real consent gate still runs in the client before
        // the first frame when --yes was not supplied.
        text: a.text.clone().unwrap_or_else(|| "connection check".to_string()),
        mode: match a.mode {
            freefall_client_core::protocol::Mode::DryRun => facade::ShellMode::DryRun,
            freefall_client_core::protocol::Mode::Background => facade::ShellMode::Background,
            freefall_client_core::protocol::Mode::Guide => facade::ShellMode::Guide,
            freefall_client_core::protocol::Mode::Drive => facade::ShellMode::Drive,
        },
        capture: facade::CaptureTarget::PrivateApp(name.to_string()),
        seconds: a.seconds,
        // This is a target-integrity preflight, not the user consent decision;
        // runner::run_with_output still owns the consent gate.
        privacy_accepted: true,
    };
    let plan = if a.mode == freefall_client_core::protocol::Mode::Drive && a.yes {
        request.plan_with_private_drive_consent(binding.clone())
    } else {
        request.plan_with_private_binding(Some(binding.clone()))
    };
    plan.map_err(|error| error.to_string())
}

/// Convert one live Windows discovery result into the binding consumed by the
/// strict shell facade. A launcher must never choose between processes, and a
/// listing whose process/window identity is internally inconsistent is not a
/// safe target.
#[cfg(windows)]
pub fn private_app_binding_from_listings(
    name: &str,
    listings: &[win::ApplicationListing],
) -> Result<facade::PrivateAppBinding, String> {
    let listing = match listings {
        [] => return Err(format!("private app {name:?} was not found")),
        [listing] => listing,
        _ => return Err(format!("private app {name:?} is ambiguous; choose one target")),
    };
    if listing.identity.process_id != listing.target_binding.pid {
        return Err(format!("private app {name:?} has inconsistent process identity"));
    }
    if listing.identity.window_handle == 0 {
        return Err(format!("private app {name:?} has no live window identity"));
    }
    Ok(facade::PrivateAppBinding {
        application: name.to_string(),
        target: listing.target_binding,
        window_handle: listing.identity.window_handle,
    })
}

#[cfg(not(windows))]
fn real(a: &Args, owner_token: Option<String>, _: bool, _: impl FnMut(String)) -> Result<(), String> {
    let _ = RunHooks {
        target: FAKE_TARGET,
        user_events: Box::new(Vec::new),
        consent: Some(Gate::terminal(a.yes)),
        owner_token,
    };
    Err("the real Windows backends run on Windows only; use --fake here".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_name_reports_the_package_release() {
        let release = CLIENT_NAME.strip_prefix("freefall-windows/").unwrap();
        assert!(release.split('.').eq(env!("CARGO_PKG_VERSION").split('.').take(2)));
    }

    #[test]
    fn the_disclosure_names_what_is_shared() {
        let full = runner::parse_args(&["--fake".to_string()]).unwrap();
        assert!(disclosure(&full).contains("full screen"));
        assert!(disclosure(&full).contains("Esc twice"));
        assert!(
            disclosure(&full).contains("running as administrator has focus"),
            "the hooks' known gap is said"
        );
        let private = runner::parse_args(&["--private".to_string(), "notepad".to_string()]).unwrap();
        assert!(disclosure(&private).contains("only the windows of notepad"));
    }

    #[test]
    fn a_refused_brain_says_how_to_start_one() {
        let refused = "cannot reach the brain: connection refused (os error 10061)".to_string();
        let explained = explain(refused.clone());
        assert!(explained.starts_with(&refused));
        assert!(explained.contains("freefall-brain.cmd"), "{explained}");
        assert!(explained.contains("--port"), "{explained}");
        let other = "handshake failed: bad response".to_string();
        assert_eq!(explain(other.clone()), other);
    }

    #[test]
    fn real_backends_say_where_they_run() {
        #[cfg(not(windows))]
        assert!(
            real(&runner::parse_args(&[]).unwrap(), None, |_| {})
                .unwrap_err()
                .contains("Windows only")
        );
    }
}
