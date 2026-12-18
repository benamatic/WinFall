//! Process identity (OpenProcess plus GetProcessTimes) and the top-level
//! window list (EnumWindows, visible, not cloaked). The decisions are in
//! [`crate::winlist`]; this only reads the raw values.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use freefall_client_core::privacy::{ProcessProbe, WindowInfo};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RECT, WAIT_TIMEOUT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

use crate::winlist::{self, RawWindow};

const ERROR_INSUFFICIENT_BUFFER: i32 = 122;
const ERROR_MORE_DATA: i32 = 234;
const ERROR_NO_MORE_ITEMS: i32 = 259;
const ERROR_SUCCESS: i32 = 0;
const KEY_READ: u32 = 0x0002_0019;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetApplicationUserModelId(
        process: HANDLE,
        application_user_model_id_length: *mut u32,
        application_user_model_id: *mut u16,
    ) -> i32;
}

type RawHkey = *mut c_void;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCloseKey(key: RawHkey) -> i32;
    fn RegEnumKeyExW(
        key: RawHkey,
        index: u32,
        name: *mut u16,
        name_length: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_length: *mut u32,
        last_write_time: *mut FILETIME,
    ) -> i32;
    fn RegOpenKeyExW(key: RawHkey, sub_key: *const u16, options: u32, desired_access: u32, result: *mut RawHkey)
    -> i32;
    fn RegQueryValueExW(
        key: RawHkey,
        value_name: *const u16,
        reserved: *mut u32,
        value_type: *mut u32,
        data: *mut u8,
        data_size: *mut u32,
    ) -> i32;
}

const HKEY_CURRENT_USER_RAW: RawHkey = (-2_147_483_647isize) as RawHkey;
const HKEY_LOCAL_MACHINE_RAW: RawHkey = (-2_147_483_646isize) as RawHkey;

/// A Start Menu file observed without resolving or executing its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartMenuEntry {
    pub display_name: String,
    pub path: String,
}

/// One read-only `App Paths` registry entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryApplication {
    pub executable_name: String,
    pub executable: String,
}

struct RegistryKey(RawHkey);

impl Drop for RegistryKey {
    fn drop(&mut self) {
        // SAFETY: the handle came from RegOpenKeyExW and is closed once.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess and is closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(pid: u32) -> Option<Process> {
    if pid == 0 {
        return None;
    }
    // SAFETY: query access plus SYNCHRONIZE (to tell a live process from an
    // exited one); the handle is owned by Process.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
        .ok()
        .map(Process)
}

/// Screen-wide Background must never route input to an elevated process.
/// An inaccessible token is unknown, and therefore ineligible too.
pub(super) fn non_elevated(pid: u32) -> bool {
    let Some(process) = open(pid) else { return false };
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let token = Process(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut bytes = 0u32;
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut bytes,
        )
    }
    .is_ok()
        && bytes >= size_of::<TOKEN_ELEVATION>() as u32
        && elevation.TokenIsElevated == 0
}

/// The creation time of a running process (FILETIME ticks), None when the
/// pid is gone, has exited, or cannot be opened.
pub fn start_time(pid: u32) -> Option<u64> {
    let p = open(pid)?;
    // A process object outlives its process while anyone holds a handle.
    // Signalled means exited. (GetProcessTimes' exit time is undefined while
    // the process runs, so it cannot answer this.)
    // SAFETY: a zero timeout wait on a handle we own.
    if unsafe { WaitForSingleObject(p.0, 0) } != WAIT_TIMEOUT {
        return None;
    }
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: four valid out pointers for the duration of the call.
    unsafe { GetProcessTimes(p.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    let t = winlist::filetime(created.dwLowDateTime, created.dwHighDateTime);
    (t != 0).then_some(t)
}

/// [`start_time`] remembered per pid for one read (a tree has thousands of
/// nodes from a handful of processes).
pub fn memo_start_time() -> impl Fn(u32) -> Option<u64> {
    let seen = std::cell::RefCell::new(std::collections::HashMap::new());
    move |pid| *seen.borrow_mut().entry(pid).or_insert_with(|| start_time(pid))
}

/// Enumerate local application instances through the raw window/process
/// probes and the OS-neutral candidate resolver.  The same memoized process
/// probe is used to discover candidates and create their TargetBindings, so a
/// pid is not rebound to a second observation within one enumeration.
pub fn enumerate_applications(query: Option<&str>) -> Vec<super::ApplicationListing> {
    let start_time = memo_start_time();
    let raws = raw_windows();
    let mut candidates = winlist::application_candidates(&raws, &start_time, &image_path, &title);
    for candidate in &mut candidates {
        candidate.app_user_model_id = app_user_model_id(candidate.process_id);
    }
    super::list_application_candidates(&candidates, &start_time, query)
}

/// Read the process-level AppUserModelID when Windows exposes one.  Desktop
/// processes normally return no application identity, which is not an error.
pub fn app_user_model_id(pid: u32) -> Option<String> {
    let process = open(pid)?;
    let mut length = 0u32;
    // SAFETY: the process handle is owned and has PROCESS_QUERY_LIMITED_INFORMATION.
    let status = unsafe { GetApplicationUserModelId(process.0, &mut length, std::ptr::null_mut()) };
    if status != ERROR_INSUFFICIENT_BUFFER || length == 0 || length > 1024 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: buffer has the size requested by the first call and lives through the call.
    let status = unsafe { GetApplicationUserModelId(process.0, &mut length, buffer.as_mut_ptr()) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let value = String::from_utf16_lossy(&buffer[..length.saturating_sub(1) as usize])
        .trim()
        .to_string();
    (!value.is_empty()).then_some(value)
}

fn start_menu_roots() -> Vec<PathBuf> {
    [
        std::env::var_os("ProgramData").map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
    ]
    .into_iter()
    .flatten()
    .map(|root| root.join(r"Microsoft\Windows\Start Menu\Programs"))
    .collect()
}

fn collect_start_menu(root: &Path, entries: &mut Vec<StartMenuEntry>) {
    let Ok(directory) = std::fs::read_dir(root) else {
        return;
    };
    for item in directory.flatten() {
        let path = item.path();
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_start_menu(&path, entries);
            continue;
        }
        let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
            continue;
        };
        if !extension.eq_ignore_ascii_case("exe") && !extension.eq_ignore_ascii_case("lnk") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        entries.push(StartMenuEntry {
            display_name: stem.trim().to_string(),
            path: path.to_string_lossy().into_owned(),
        });
    }
}

/// Enumerate Start Menu `.exe` and `.lnk` files without resolving shortcuts.
pub fn start_menu_entries() -> Vec<StartMenuEntry> {
    let mut entries = Vec::new();
    for root in start_menu_roots() {
        collect_start_menu(&root, &mut entries);
    }
    entries.sort_by_key(|entry| (entry.display_name.to_ascii_lowercase(), entry.path.to_ascii_lowercase()));
    entries.dedup_by(|current, previous| current.path.eq_ignore_ascii_case(&previous.path));
    entries
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn registry_default_value(key: RawHkey) -> Option<String> {
    let mut value_type = 0u32;
    let mut bytes = (2048 * std::mem::size_of::<u16>()) as u32;
    let mut buffer = vec![0u16; 2048];
    // SAFETY: the key is open, the null value name requests the default value,
    // and the buffer/size pointers are valid for the call.
    let status = unsafe {
        RegQueryValueExW(
            key,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut value_type,
            buffer.as_mut_ptr() as *mut u8,
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS || (value_type != 1 && value_type != 2) {
        return None;
    }
    let units = (bytes as usize / std::mem::size_of::<u16>()).min(buffer.len());
    let value = String::from_utf16_lossy(&buffer[..units])
        .trim_end_matches('\0')
        .trim()
        .to_string();
    (!value.is_empty()).then_some(value)
}

fn registry_app_paths_from(root: RawHkey, sub_key: &str, entries: &mut Vec<RegistryApplication>) {
    let sub_key = wide(sub_key);
    let mut raw_key = std::ptr::null_mut();
    // SAFETY: root is a predefined registry handle and sub_key is terminated.
    let status = unsafe { RegOpenKeyExW(root, sub_key.as_ptr(), 0, KEY_READ, &mut raw_key) };
    if status != ERROR_SUCCESS || raw_key.is_null() {
        return;
    }
    let key = RegistryKey(raw_key);
    for index in 0..4096 {
        let mut name = [0u16; 260];
        let mut name_length = (name.len() - 1) as u32;
        // SAFETY: name and length are valid output storage; optional class and
        // timestamp outputs are intentionally omitted.
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                name.as_mut_ptr(),
                &mut name_length,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status == ERROR_MORE_DATA || status != ERROR_SUCCESS {
            continue;
        }
        let executable_name = String::from_utf16_lossy(&name[..name_length as usize]);
        let mut child_raw = std::ptr::null_mut();
        let child_name = wide(&executable_name);
        // SAFETY: child_name is terminated and the parent key remains open.
        let status = unsafe { RegOpenKeyExW(key.0, child_name.as_ptr(), 0, KEY_READ, &mut child_raw) };
        if status != ERROR_SUCCESS || child_raw.is_null() {
            continue;
        }
        let child = RegistryKey(child_raw);
        if let Some(executable) = registry_default_value(child.0) {
            entries.push(RegistryApplication {
                executable_name,
                executable,
            });
        }
    }
}

/// Read `App Paths` from both registry views available to the current user.
/// No registry value is executed or treated as a target binding.
pub fn registry_app_paths() -> Vec<RegistryApplication> {
    let mut entries = Vec::new();
    let sub_key = r"Software\Microsoft\Windows\CurrentVersion\App Paths";
    registry_app_paths_from(HKEY_CURRENT_USER_RAW, sub_key, &mut entries);
    registry_app_paths_from(HKEY_LOCAL_MACHINE_RAW, sub_key, &mut entries);
    entries.sort_by_key(|entry| {
        (
            entry.executable_name.to_ascii_lowercase(),
            entry.executable.to_ascii_lowercase(),
        )
    });
    entries.dedup_by(|current, previous| {
        current.executable_name.eq_ignore_ascii_case(&previous.executable_name)
            && current.executable.eq_ignore_ascii_case(&previous.executable)
    });
    entries
}

/// Confirm both halves of a target identity immediately before a sensitive
/// operation.  A reused pid or a window owned by another process fails closed.
pub fn revalidate_target(
    target: freefall_client_core::privacy::TargetBinding,
    window_handle: isize,
) -> Result<(), String> {
    if window_handle == 0 {
        return Err("target window is unavailable".to_string());
    }
    let observed_start_time = start_time(target.pid);
    let (owner_pid, _) = owner_of(hwnd(window_handle));
    if super::binding_matches(target, observed_start_time, owner_pid) {
        Ok(())
    } else {
        Err(format!(
            "stale or foreign target binding for pid {} and window {}",
            target.pid, window_handle
        ))
    }
}

/// Full image path of a process (for `--private NAME`).
pub fn image_path(pid: u32) -> Option<String> {
    let p = open(pid)?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buf holds len u16s; len is updated to the written length.
    unsafe { QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

pub fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

pub fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: valid out pointer; an invalid hwnd yields pid 0.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

unsafe extern "system" fn collect(h: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the &mut Vec<HWND> passed to EnumWindows or
    // EnumChildWindows below, alive for the call.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    out.push(h);
    BOOL(1)
}

fn top_level_handles() -> Vec<HWND> {
    let mut hwnds: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes into `hwnds`, which outlives the call.
    if unsafe { EnumWindows(Some(collect), LPARAM(&mut hwnds as *mut Vec<HWND> as isize)) }.is_err() {
        return Vec::new();
    }
    hwnds
}

/// Every top-level window, topmost first, including hidden discovery candidates.
pub fn raw_windows() -> Vec<RawWindow> {
    top_level_handles().into_iter().map(raw_window).collect()
}

/// Fresh, topmost-first visibility snapshot for capture. The existing raw
/// metadata and visibility checks still run for every visible window. Hidden
/// entries would have been rejected by both capture and password scanning, so
/// skip the expensive DWM/hosted-window requests for those entries only.
pub(super) fn visible_raw_windows() -> Vec<RawWindow> {
    top_level_handles().into_iter()
        .filter(|&handle| unsafe { IsWindowVisible(handle) }.as_bool())
        .map(raw_window)
        .filter(|window| window.visible)
        .collect()
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buf is a valid out buffer; a stale handle yields 0 characters.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// A window's title (only read to list the windows `--private NAME`
/// considered when none matched).
pub fn title(raw: isize) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buf is a valid out buffer; a stale handle yields 0 characters.
    let n = unsafe { GetWindowTextW(hwnd(raw), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// A Store app frame's child windows as (class, pid, hwnd); empty for any
/// other window (only the frame is ever re-attributed, see winlist::owner).
fn hosted(h: HWND, class: &str) -> Vec<(String, u32, isize)> {
    if class != winlist::FRAME_HOST_CLASS {
        return Vec::new();
    }
    let mut children: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes into `children`, which outlives the call.
    let _ = unsafe { EnumChildWindows(Some(h), Some(collect), LPARAM(&mut children as *mut Vec<HWND> as isize)) };
    children
        .into_iter()
        .map(|c| (class_name(c), pid_of(c), c.0 as isize))
        .collect()
}

/// The app process a top-level window belongs to, and the window UI
/// Automation starts from (a Store app's CoreWindow, else the window).
pub fn owner_of(h: HWND) -> (u32, isize) {
    let class = class_name(h);
    let pid = pid_of(h);
    let raw = RawWindow {
        hwnd: h.0 as isize,
        pid,
        hosted: hosted(h, &class),
        frame_host: frame_host(pid, &class),
        class,
        ..Default::default()
    };
    winlist::owner(&raw)
}

/// The window's process is ApplicationFrameHost.exe; only asked for windows
/// of the Store frame class (an image path read per frame, not per window).
fn frame_host(pid: u32, class: &str) -> bool {
    class == winlist::FRAME_HOST_CLASS && image_path(pid).is_some_and(|p| winlist::is_frame_host_image(&p))
}

fn raw_window(h: HWND) -> RawWindow {
    // SAFETY: read-only queries on a window handle; a stale handle fails harmlessly.
    unsafe {
        let mut cloaked = 0u32;
        let cloaked =
            DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, 4).is_ok() && cloaked != 0;
        let mut r = RECT::default();
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            let _ = GetWindowRect(h, &mut r);
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let class = class_name(h);
        let pid = pid_of(h);
        RawWindow {
            hwnd: h.0 as isize,
            pid,
            hosted: hosted(h, &class),
            frame_host: frame_host(pid, &class),
            class,
            visible: IsWindowVisible(h).as_bool(),
            cloaked,
            iconic: IsIconic(h).as_bool(),
            tool: ex & WS_EX_TOOLWINDOW.0 != 0 && ex & WS_EX_APPWINDOW.0 == 0,
            bounds: [r.left, r.top, r.right, r.bottom],
        }
    }
}

/// Visible top-level windows with their app instance, topmost first.
pub fn windows() -> Vec<(isize, WindowInfo)> {
    winlist::window_infos(&visible_raw_windows(), &start_time)
}

/// The real process probe for the frame guard.
pub struct WinProbe;

impl ProcessProbe for WinProbe {
    fn start_time(&self, pid: u32) -> Option<u64> {
        start_time(pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_process_has_a_stable_start_time_and_an_exited_one_has_none() {
        let me = std::process::id();
        let t = start_time(me).expect("own start time");
        assert_eq!(start_time(me), Some(t), "the same instance answers the same time");
        assert!(image_path(me).unwrap().to_ascii_lowercase().ends_with(".exe"));

        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // `child` still holds its handle, so the pid cannot be reused yet:
        // the exited process must answer None anyway. (From public #75.)
        assert_eq!(start_time(pid), None);
        assert_eq!(start_time(0), None);
    }

    #[test]
    fn an_ordinary_window_is_its_own_owner() {
        for w in raw_windows()
            .into_iter()
            .filter(|w| w.class != winlist::FRAME_HOST_CLASS)
            .take(20)
        {
            assert_eq!(owner_of(hwnd(w.hwnd)), (w.pid, w.hwnd));
        }
    }
}
