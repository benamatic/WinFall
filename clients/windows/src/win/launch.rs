//! Exact registered desktop application launch for consented Background mode.
//! No shell, command-line arguments, elevation, or fuzzy executable search.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetCurrentProcess, OpenProcessToken, PROCESS_INFORMATION,
    STARTF_USESHOWWINDOW, STARTUPINFOW, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNOACTIVATE};
use windows::core::{PCWSTR, PWSTR};

use super::probe::{self, RegistryApplication};
use crate::winlist;

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) { let _ = unsafe { CloseHandle(self.0) }; }
}

struct UserEnvironment(*mut core::ffi::c_void);
impl Drop for UserEnvironment {
    fn drop(&mut self) { let _ = unsafe { DestroyEnvironmentBlock(self.0) }; }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn normalized_path(path: &Path) -> String {
    path.to_string_lossy().trim_start_matches(r"\\?\").to_ascii_lowercase()
}

fn exact_registration(name: &str, entries: &[RegistryApplication]) -> Result<String, String> {
    if name.trim() != name || name.is_empty() || name.contains(['\\', '/', ':', '"', '\0']) {
        return Err("open_refused: supply a registered application name".into());
    }
    let mut matches = Vec::new();
    for item in entries {
        if winlist::exe_matches(&item.executable_name, name)
            || super::known_aliases(&item.executable_name).iter().any(|alias| alias.eq_ignore_ascii_case(name))
        {
            if !matches.iter().any(|old: &&RegistryApplication| old.executable.eq_ignore_ascii_case(&item.executable)) {
                matches.push(item);
            }
        }
    }
    let item = match matches.as_slice() {
        [item] => *item,
        [] => return Err("open_not_running: no exact desktop App Paths registration; open the application yourself".into()),
        _ => return Err("open_refused: more than one executable is registered for this app".into()),
    };
    let value = item.executable.trim();
    let value = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value);
    let path = Path::new(value);
    if value.contains(['"', '\0', '%']) || !path.is_absolute()
        || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || !path.file_name().is_some_and(|basename| basename.eq_ignore_ascii_case(&item.executable_name))
    {
        return Err("open_refused: registration is not an exact executable path".into());
    }
    Ok(value.to_owned())
}

/// Read only the bounded PE headers and require a Windows GUI subsystem.
fn gui_executable(file: &mut File) -> bool {
    fn check(file: &mut File) -> Option<bool> {
        let mut dos = [0u8; 64];
        file.read_exact(&mut dos).ok()?;
        if &dos[..2] != b"MZ" { return Some(false); }
        let pe = u32::from_le_bytes(dos[60..64].try_into().ok()?);
        if !(64..=1_048_576).contains(&pe) { return Some(false); }
        file.seek(SeekFrom::Start(u64::from(pe))).ok()?;
        let mut header = [0u8; 94];
        file.read_exact(&mut header).ok()?;
        let optional_size = u16::from_le_bytes(header[20..22].try_into().ok()?);
        let format = u16::from_le_bytes(header[24..26].try_into().ok()?);
        let subsystem = u16::from_le_bytes(header[92..94].try_into().ok()?);
        Some(&header[..4] == b"PE\0\0" && optional_size >= 70 && matches!(format, 0x10b | 0x20b) && subsystem == 2)
    }
    check(file).unwrap_or(false)
}

fn local_image(path: &Path) -> Result<(PathBuf, File), String> {
    let canonical = path.canonicalize().map_err(|_| "open_refused: registered executable is unavailable")?;
    let normalized = normalized_path(&canonical);
    let bytes = normalized.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return Err("open_refused: executable is not on a local drive".into());
    }
    let root = wide(Path::new(&normalized[..3]));
    // DRIVE_FIXED = 3. Network/removable/device paths are not eligible.
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3
        || canonical.file_name().is_none_or(|name| !path.file_name().is_some_and(|expected| name.eq_ignore_ascii_case(expected)))
    {
        return Err("open_refused: registered executable identity changed".into());
    }
    // Deny writes/deletes while validating and launching this exact image.
    let mut image = OpenOptions::new().read(true).share_mode(1).open(&canonical)
        .map_err(|_| "open_refused: registered executable could not be verified")?;
    if !gui_executable(&mut image) {
        return Err("open_refused: only registered Windows GUI executables may launch".into());
    }
    Ok((canonical, image))
}

fn matching_process_exists(image: &Path) -> Result<bool, String> {
    let basename = image.file_name().ok_or("open_refused: executable name unavailable")?.to_string_lossy();
    let snapshot = OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|_| "open_refused: running app identities could not be checked")?);
    let mut process = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    unsafe { Process32FirstW(snapshot.0, &mut process) }.map_err(|_| "open_refused: running app identities could not be checked")?;
    loop {
        let end = process.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(process.szExeFile.len());
        if String::from_utf16_lossy(&process.szExeFile[..end]).eq_ignore_ascii_case(&basename) { return Ok(true); }
        match unsafe { Process32NextW(snapshot.0, &mut process) } {
            Ok(()) => {},
            Err(error) if error.code().0 as u32 == 0x80070012 => return Ok(false), // ERROR_NO_MORE_FILES
            Err(_) => return Err("open_refused: running app identities could not be checked".into()),
        }
    }
}

fn user_environment() -> Result<UserEnvironment, String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) }
        .map_err(|_| "open_refused: current user token unavailable")?;
    let token = OwnedHandle(token);
    let mut environment = std::ptr::null_mut();
    // The normal user's environment, without inheriting WinFall's process-local credentials.
    unsafe { CreateEnvironmentBlock(&mut environment, Some(token.0), false) }
        .map_err(|_| "open_refused: user environment unavailable")?;
    Ok(UserEnvironment(environment))
}

pub(super) fn registered_app(
    name: &str,
    eligible_image: impl Fn(&str) -> bool,
    eligible_target: impl Fn(TargetBinding) -> bool,
) -> Result<TargetBinding, String> {
    let path = exact_registration(name.trim(), &probe::registry_app_paths())?;
    let (image, _verified_file) = local_image(Path::new(&path))?;
    if !eligible_image(&image.to_string_lossy()) || !probe::non_elevated(std::process::id()) {
        return Err("open_refused: registered app is ineligible or client is elevated".into());
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || crate::persistent::shell_interrupt_pending() {
        return Err("open_refused: desktop or user stop prevents launch".into());
    }
    let path = wide(&image);
    let directory = wide(image.parent().ok_or("open_refused: executable directory unavailable")?);
    let mut command_line = Vec::with_capacity(path.len() + 2);
    command_line.push('"' as u16);
    command_line.extend_from_slice(&path[..path.len() - 1]);
    command_line.extend(['"' as u16, 0]);
    let environment = user_environment()?;
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_SHOWNOACTIVATE.0 as u16,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    if unsafe { GetForegroundWindow() } != foreground || crate::persistent::shell_interrupt_pending() {
        return Err("open_refused: foreground changed before launch".into());
    }
    if matching_process_exists(&image)? {
        return Err("open_refused: matching app process already exists without a unique visible window".into());
    }
    // lpApplicationName is explicit; no shell, PATH lookup, arguments, elevation or inherited handles.
    unsafe {
        CreateProcessW(PCWSTR(path.as_ptr()), Some(PWSTR(command_line.as_mut_ptr())), None, None, false,
            CREATE_UNICODE_ENVIRONMENT, Some(environment.0), PCWSTR(directory.as_ptr()), &startup, &mut process)
    }.map_err(|_| "open_refused: Windows could not launch the registered desktop app without elevation")?;
    let handle = OwnedHandle(process.hProcess);
    let _thread = OwnedHandle(process.hThread);
    let pid = process.dwProcessId;
    let target = TargetBinding { pid, start_time: probe::start_time(pid).ok_or("open_refused: launched process identity unavailable")? };
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut verified_since = None;
    while Instant::now() < deadline {
        // Windows apps can disregard the startup hint. Never bind an app if
        // the user foreground changed. Do not forcefully restore/close apps.
        if unsafe { GetForegroundWindow() } != foreground || crate::persistent::shell_interrupt_pending() {
            return Err("open_refused: launched app could not preserve the foreground; no input was sent".into());
        }
        if unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_TIMEOUT {
            return Err("open_refused: app exited or forwarded launch to another process".into());
        }
        let exact = probe::start_time(pid) == Some(target.start_time) && probe::non_elevated(pid)
            && probe::image_path(pid).and_then(|p| Path::new(&p).canonicalize().ok())
                .is_some_and(|actual| normalized_path(&actual) == normalized_path(&image));
        if exact && eligible_target(target) {
            let since = verified_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_millis(100) { return Ok(target); }
        } else { verified_since = None; }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err("open_refused: no verified, nonactivating window from the launched app; no input was sent".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(executable_name: &str, executable: &str) -> RegistryApplication {
        RegistryApplication { executable_name: executable_name.into(), executable: executable.into() }
    }

    #[test]
    fn process_probe_identifies_an_existing_image_even_without_app_window() {
        let image = std::env::current_exe().unwrap();
        assert!(matching_process_exists(&image).unwrap());
        assert!(!gui_executable(&mut File::open(image).unwrap()), "test binary is not a GUI app");
    }

    #[test]
    fn registered_launch_requires_exact_unique_executable_without_arguments() {
        let good = entry("Editor.exe", r#""C:\Program Files\Editor\Editor.exe""#);
        assert_eq!(exact_registration("editor", &[good.clone()]).unwrap(), r"C:\Program Files\Editor\Editor.exe");
        assert!(exact_registration("edit", &[good.clone()]).is_err());
        assert!(exact_registration(r"C:\Editor.exe", &[good.clone()]).is_err());
        assert!(exact_registration("editor", &[good.clone(), entry("Editor.exe", r"C:\Other\Editor.exe")]).is_err());
        assert!(exact_registration("editor", &[entry("Editor.exe", r#""C:\Editor.exe" --arg"#)]).is_err());
        assert!(exact_registration("editor", &[entry("Editor.exe", r"C:\Other.exe")]).is_err());
        assert!(exact_registration("editor", &[entry("Editor.exe", r"%LOCALAPPDATA%\Editor.exe")]).is_err());
    }
}
