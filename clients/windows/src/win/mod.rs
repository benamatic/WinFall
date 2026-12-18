//! The real Windows backends. Compiled on Windows only; every decision they
//! make lives in the OS-neutral modules next to this one, tested on any OS.

pub mod ax;
pub mod capture;
pub mod input;
mod launch;
pub mod jpeg;
pub mod monitor;
pub mod probe;
mod secure;

use freefall_client_core::backend::Backends;
use freefall_client_core::privacy::TargetBinding;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

use crate::winlist::{self, ApplicationCandidate, ApplicationIdentity};

const KNOWN_ALIASES: &[(&str, &[&str])] = &[
    ("calc", &["calc", "calculator"]),
    ("cmd", &["cmd", "command prompt"]),
    ("explorer", &["explorer", "file explorer"]),
    ("mspaint", &["mspaint", "paint"]),
    ("notepad", &["notepad"]),
    ("powershell", &["powershell", "powershell ise"]),
    ("pwsh", &["pwsh", "powershell"]),
    ("wt", &["wt", "windows terminal", "windowsterminal"]),
    ("windowsterminal", &["wt", "windows terminal", "windowsterminal"]),
];

/// One locally discovered application instance.
///
/// The identity contains only normalized application metadata.  The binding
/// pins the process id to its creation time so a later pid reuse cannot be
/// mistaken for this instance.  Window titles and secure values are not part
/// of this result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationListing {
    pub identity: ApplicationIdentity,
    pub target_binding: TargetBinding,
    /// Deterministic, executable-based aliases only; no window text is used.
    pub aliases: Vec<String>,
}

/// Enumerate visible, local application instances.  The optional query is a
/// case-insensitive substring filter over display name, executable path, or
/// AppUserModelID.  This API only observes local windows and processes; it
/// never launches an application or contacts the brain.
pub fn enumerate_applications(query: Option<&str>) -> Vec<ApplicationListing> {
    probe::enumerate_applications(query)
}

/// Return the deterministic aliases known for an executable basename.
/// Unknown executables have no aliases.  In particular, terminal aliases
/// identify Windows Terminal itself and never imply a child tab/process.
pub fn known_aliases(executable: &str) -> Vec<String> {
    let basename = executable.rsplit(['\\', '/']).next().unwrap_or(executable);
    let stem = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".EXE"))
        .unwrap_or(basename)
        .to_ascii_lowercase();
    KNOWN_ALIASES
        .iter()
        .find(|(name, _)| *name == stem)
        .map(|(_, aliases)| aliases.iter().map(|alias| (*alias).to_string()).collect())
        .unwrap_or_default()
}

/// Read-only local Start Menu metadata.  Shortcut targets are deliberately
/// not resolved or launched here; use the current process/window probes for
/// actual process-backed identities.
pub fn start_menu_entries() -> Vec<probe::StartMenuEntry> {
    probe::start_menu_entries()
}

/// Read-only `App Paths` registry metadata for the current user and machine.
/// Entries are hints for discovery, not permission to launch or bind a target.
pub fn registry_app_paths() -> Vec<probe::RegistryApplication> {
    probe::registry_app_paths()
}

/// Revalidate a process binding and one of its windows before a sensitive
/// capture, UI Automation read, or input action.
pub fn revalidate_target(target: TargetBinding, window_handle: isize) -> Result<(), String> {
    probe::revalidate_target(target, window_handle)
}

fn normalized_identity(candidate: &ApplicationCandidate) -> ApplicationIdentity {
    let mut identity = candidate.identity();
    identity.display_name = identity.display_name.trim().to_string();
    identity.executable = identity.executable.trim().to_string();
    identity.app_user_model_id = identity
        .app_user_model_id
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());
    identity
}

fn query_matches(identity: &ApplicationIdentity, query: Option<&str>) -> bool {
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return true;
    };
    let query = query.to_ascii_lowercase();
    identity.display_name.to_ascii_lowercase().contains(&query)
        || identity.executable.to_ascii_lowercase().contains(&query)
        || identity
            .app_user_model_id
            .as_deref()
            .is_some_and(|id| id.to_ascii_lowercase().contains(&query))
}

fn query_matches_aliases(aliases: &[String], query: Option<&str>) -> bool {
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return true;
    };
    let query = query.to_ascii_lowercase();
    aliases.iter().any(|alias| alias.to_ascii_lowercase().contains(&query))
}

fn listing_key(listing: &ApplicationListing) -> (String, String, String, u32, u64, isize) {
    (
        listing.identity.display_name.to_ascii_lowercase(),
        listing.identity.executable.to_ascii_lowercase(),
        listing
            .identity
            .app_user_model_id
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase(),
        listing.target_binding.pid,
        listing.target_binding.start_time,
        listing.identity.window_handle,
    )
}

fn instance_key(listing: &ApplicationListing) -> (String, String, String, u32, u64) {
    let key = listing_key(listing);
    (key.0, key.1, key.2, key.3, key.4)
}

/// Convert pure resolver candidates into stable process-backed listings.
/// Candidates whose process has exited or whose identity is unreadable are
/// omitted.  Multiple windows from one process become one listing; the
/// smallest window handle is selected only as a deterministic diagnostic
/// representative, never as a target-selection decision.
pub(crate) fn list_application_candidates(
    candidates: &[ApplicationCandidate],
    start_time: &dyn Fn(u32) -> Option<u64>,
    query: Option<&str>,
) -> Vec<ApplicationListing> {
    let mut listings: Vec<ApplicationListing> = candidates
        .iter()
        .filter_map(|candidate| {
            let identity = normalized_identity(candidate);
            if identity.display_name.is_empty()
                || identity.executable.is_empty()
                || winlist::is_frame_host_image(&identity.executable)
            {
                return None;
            }
            let aliases = known_aliases(&identity.executable);
            if !query_matches(&identity, query) && !query_matches_aliases(&aliases, query) {
                return None;
            }
            let start_time = start_time(candidate.process_id)?;
            Some(ApplicationListing {
                identity,
                target_binding: TargetBinding {
                    pid: candidate.process_id,
                    start_time,
                },
                aliases,
            })
        })
        .collect();

    listings.sort_by_key(listing_key);
    listings.dedup_by(|current, previous| instance_key(current) == instance_key(previous));
    listings
}

/// Once per process, on the thread that runs the session: per-monitor DPI
/// awareness (every coordinate is a physical pixel) and a COM apartment.
pub fn init() -> Result<(), String> {
    // SAFETY: process-wide settings, called before any window or COM object.
    unsafe {
        // Fails when already set (by a manifest): fine either way.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() {
            return Err(format!("COM: {}", windows::core::Error::from(hr)));
        }
    }
    Ok(())
}

/// The app instance for `--private NAME`: the process of the topmost visible
/// window whose executable is NAME.exe (a Store app's through its frame).
/// When none matches, the error lists the windows that were considered.
pub fn find_target(name: &str) -> Result<TargetBinding, String> {
    winlist::find_target_in(
        &probe::raw_windows(),
        name,
        &probe::memo_start_time(),
        &probe::image_path,
        &probe::title,
    )
}

pub(crate) fn binding_matches(target: TargetBinding, observed_start_time: Option<u64>, owner_pid: u32) -> bool {
    target.pid != 0 && observed_start_time == Some(target.start_time) && owner_pid == target.pid
}

/// Capture, UI Automation, input and the process probe. `target` is the
/// bound instance in Private mode; None for full screen.
pub fn backends(target: Option<TargetBinding>, background: bool) -> Result<Backends, String> {
    backends_with_max_edge(target, background, crate::frame::MAX_EDGE)
}

pub fn backends_with_max_edge(target: Option<TargetBinding>, background: bool, max_edge: u32) -> Result<Backends, String> {
    if let Some(target) = target
        && (probe::start_time(target.pid) != Some(target.start_time) || !probe::non_elevated(target.pid))
    {
        return Err("off_target_app: private process identity or non-elevated status is unavailable".into());
    }
    Ok(Backends {
        capture: Box::new(capture::WinCapture::with_max_edge(target, max_edge)?),
        ax: Box::new(ax::WinAx::for_target(background, target)?),
        input: Box::new(input::WinInput::default()),
        probe: Box::new(probe::WinProbe),
    })
}

pub fn desktop_drive_backends(max_edge: u32) -> Result<Backends, String> {
    if !probe::non_elevated(std::process::id()) {
        return Err("desktop Drive refuses an elevated client".into());
    }
    Ok(Backends {
        capture: Box::new(capture::WinCapture::desktop_drive(max_edge)?),
        ax: Box::new(ax::WinAx::new(false)?),
        input: Box::new(input::WinInput::desktop_drive()?),
        probe: Box::new(probe::WinProbe),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(
        display_name: &str,
        executable: &str,
        process_id: u32,
        window_handle: isize,
        app_user_model_id: Option<&str>,
    ) -> ApplicationCandidate {
        ApplicationCandidate {
            display_name: display_name.into(),
            executable: executable.into(),
            process_id,
            window_handle,
            app_user_model_id: app_user_model_id.map(str::to_owned),
            launch_command: None,
            confidence: 100,
            title: "private title must not escape".into(),
        }
    }

    #[test]
    fn private_backends_refuse_stale_process_before_capture_or_input() {
        let pid = std::process::id();
        let stale = TargetBinding { pid, start_time: probe::start_time(pid).unwrap().wrapping_add(1) };
        assert!(backends(Some(stale), true).err().unwrap().contains("non-elevated status"));
    }

    #[test]
    fn listings_filter_dead_processes_deduplicate_and_sort_deterministically() {
        let candidates = vec![
            candidate(" Zed ", r"C:\Apps\Zed.exe", 20, 9, None),
            candidate("Alpha", r"C:\Apps\Alpha.exe", 10, 7, None),
            candidate("Alpha", r"C:\Apps\Alpha.exe", 10, 3, None),
            candidate("Dead", r"C:\Apps\Dead.exe", 30, 1, None),
            candidate("Store", r"C:\Apps\Store.exe", 40, 2, Some("Contoso.Store_abc!App")),
        ];
        let start_time = |pid| match pid {
            10 => Some(100),
            20 => Some(200),
            40 => Some(400),
            _ => None,
        };

        let listings = list_application_candidates(&candidates, &start_time, None);

        assert_eq!(
            listings
                .iter()
                .map(|listing| listing.identity.display_name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "Store", "Zed"]
        );
        assert_eq!(listings[0].identity.window_handle, 3);
        assert_eq!(
            listings[0].target_binding,
            TargetBinding {
                pid: 10,
                start_time: 100
            }
        );
        assert!(!listings.iter().any(|listing| listing.target_binding.pid == 30));
        assert!(listings.iter().all(|listing| listing.identity.window_handle != 0));
    }

    #[test]
    fn query_matches_display_executable_and_app_user_model_id_case_insensitively() {
        let candidates = vec![
            candidate("Alpha Editor", r"C:\Apps\Alpha.exe", 10, 1, None),
            candidate("Store", r"C:\Apps\Store.exe", 20, 2, Some("Contoso.Store_abc!App")),
        ];
        let start_time = |_| Some(100);

        assert_eq!(
            list_application_candidates(&candidates, &start_time, Some("EDITOR")).len(),
            1
        );
        assert_eq!(
            list_application_candidates(&candidates, &start_time, Some("apps\\STORE")).len(),
            1
        );
        assert_eq!(
            list_application_candidates(&candidates, &start_time, Some("contoso.store_ABC")).len(),
            1
        );
        assert_eq!(
            list_application_candidates(&candidates, &start_time, Some(" ")).len(),
            2
        );
    }

    #[test]
    fn known_aliases_are_stable_and_terminal_aliases_do_not_cover_child_apps() {
        assert_eq!(
            known_aliases(r"C:\Windows\System32\cmd.exe"),
            vec!["cmd".to_string(), "command prompt".to_string()]
        );
        assert_eq!(
            known_aliases(r"C:\Windows\System32\WindowsTerminal.exe"),
            vec![
                "wt".to_string(),
                "windows terminal".to_string(),
                "windowsterminal".to_string()
            ]
        );
        assert!(known_aliases(r"C:\Apps\unknown.exe").is_empty());

        let terminal = candidate("Windows Terminal", r"C:\Apps\wt.exe", 10, 1, None);
        let powershell = candidate("PowerShell", r"C:\Apps\powershell.exe", 20, 2, None);
        let start_time = |_| Some(1);
        let terminal_result = list_application_candidates(&[terminal], &start_time, Some("windows terminal"));
        let child_result = list_application_candidates(&[powershell], &start_time, Some("windows terminal"));
        assert_eq!(terminal_result.len(), 1);
        assert!(child_result.is_empty());
    }

    #[test]
    fn stale_or_reused_bindings_fail_closed() {
        let target = TargetBinding {
            pid: 42,
            start_time: 100,
        };
        assert!(binding_matches(target, Some(100), 42));
        assert!(!binding_matches(target, Some(101), 42));
        assert!(!binding_matches(target, Some(100), 43));
        assert!(!binding_matches(target, None, 42));
    }
}
