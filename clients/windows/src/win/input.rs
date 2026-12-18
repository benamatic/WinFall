//! Input. Background mode: window messages posted to the bound target only
//! (the window under the point, or the target's focused window), checked
//! against the target's pid and start time; the pointer never moves.
//! Drive mode: SendInput records tagged with EVENT_TAG in dwExtraInfo,
//! refused while the user holds a modifier (keys the agent holds aside), kept
//! on the target's window in Private mode; what the agent holds is tracked
//! and released (`keys::drive`, `Input::release_all`).

use std::time::Duration;

use freefall_client_core::backend::Input;
use freefall_client_core::plan::{Held, PlannedEvent};
use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::Mode;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, IsWindowEnabled,
    KEYBD_EVENT_FLAGS, KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW, SendInput,
    VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ES_PASSWORD, ES_READONLY, EnumChildWindows, GA_ROOT, GUITHREADINFO, GWL_STYLE, GetAncestor, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT, WindowFromPoint,
};
use windows::core::{BOOL, Interface};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, UIA_IsPasswordPropertyId};

use super::{monitor, probe};
use crate::background::{self, Msg};
use crate::keys::{self, EXTRA_INFO, Record};
use crate::winlist;

/// Holds what the agent holds down in drive mode, so the modifier guard
/// skips it and `release_all` lets go of it.
#[derive(Default)]
pub struct WinInput {
    held: Held,
    dynamic_target: Option<TargetBinding>,
    desktop_uia: Option<IUIAutomation>,
    /// The layout the keys in `held` went down with (public #1561).
    held_layout: keys::HeldLayout<HKL>,
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("input: {what}: {e}")
}

/// The window is the bound instance's (same pid, same start time).
fn owned_by(h: HWND, target: TargetBinding) -> bool {
    !h.0.is_null() && probe::pid_of(h) == target.pid && probe::start_time(target.pid) == Some(target.start_time)
}

/// Whether the private target has one actual focused control, or instead
/// a single verified native edit while all its GUI threads report no focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TextTarget {
    pub hwnd: HWND,
    pub inferred: bool,
}

fn target_roots(target: TargetBinding) -> Result<Vec<HWND>, String> {
    let mut roots = Vec::new();
    for (hwnd, _) in winlist::paint_order(&probe::windows(), target) {
        let root = probe::hwnd(probe::owner_of(probe::hwnd(hwnd)).1);
        if !owned_by(root, target) {
            return Err("stale_target: native window ownership changed".into());
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    if roots.is_empty() {
        return Err("selection_unverified: no visible target window".into());
    }
    Ok(roots)
}

fn target_focus(target: TargetBinding, roots: &[HWND]) -> Result<Option<HWND>, String> {
    let mut focused = Vec::new();
    let mut threads = Vec::new();
    for &root in roots {
        let thread = unsafe { GetWindowThreadProcessId(root, None) };
        if thread == 0 {
            return Err("selection_unverified: target GUI thread unavailable".into());
        }
        if threads.contains(&thread) {
            continue;
        }
        threads.push(thread);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetGUIThreadInfo(thread, &mut info) }
            .map_err(|_| "selection_unverified: target focus cannot be checked")?;
        if !info.hwndFocus.0.is_null() {
            if !owned_by(info.hwndFocus, target) {
                return Err("selection_unverified: target thread reports foreign focus".into());
            }
            if !focused.contains(&info.hwndFocus) {
                focused.push(info.hwndFocus);
            }
        }
    }
    match focused.as_slice() {
        [] => Ok(None),
        [focus] => Ok(Some(*focus)),
        _ => Err("selection_unverified: multiple focused target controls".into()),
    }
}

fn native_edit_class(hwnd: HWND) -> bool {
    matches!(
        probe::class_name(hwnd).to_ascii_lowercase().as_str(),
        "edit" | "richedit" | "richedit20a" | "richedit20w" | "richedit50w" | "richeditd2dpt"
    )
}

const MAX_NATIVE_CHILDREN: usize = 1_024;

unsafe extern "system" fn collect_text_child(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: EnumChildWindows is synchronous and this list outlives the call.
    let children = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
    children.push(hwnd);
    BOOL::from(children.len() <= MAX_NATIVE_CHILDREN)
}

fn one_unambiguous_edit(edits: &[HWND]) -> Result<HWND, String> {
    match edits {
        [hwnd] => Ok(*hwnd),
        _ => Err("selection_unverified: target has no unique writable native edit".into()),
    }
}

/// Do not activate the app or guess where its keyboard input goes. If it
/// has no focused GUI control, infer only one known editable native control
/// across that exact private process's visible windows.
pub(super) fn resolve_text_target(target: TargetBinding) -> Result<TextTarget, String> {
    let roots = target_roots(target)?;
    if let Some(hwnd) = target_focus(target, &roots)? {
        return Ok(TextTarget { hwnd, inferred: false });
    }
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || probe::owner_of(foreground).0 == target.pid {
        return Err("selection_unverified: foreground target has no verified focus".into());
    }
    let mut children = roots.clone();
    for root in roots {
        let mut descendants: Vec<HWND> = Vec::new();
        // The Windows API's return value is not used. Bound the synchronous
        // enumeration ourselves, and reject if it hit the cap.
        unsafe {
            let _ = EnumChildWindows(
                Some(root),
                Some(collect_text_child),
                LPARAM(&mut descendants as *mut _ as isize),
            );
        };
        if descendants.len() > MAX_NATIVE_CHILDREN || children.len() + descendants.len() > MAX_NATIVE_CHILDREN {
            return Err("selection_unverified: native child enumeration exceeded its bound".into());
        }
        children.extend(descendants);
    }
    let mut edits = Vec::new();
    for hwnd in children {
        if !native_edit_class(hwnd)
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || !unsafe { IsWindowEnabled(hwnd) }.as_bool()
        {
            continue;
        }
        if !owned_by(hwnd, target) {
            return Err("selection_unverified: visible native edit belongs to another process".into());
        }
        let edit = NativeEdit { hwnd, target };
        if edit.writable()? && !edits.contains(&hwnd) {
            edits.push(hwnd);
        }
    }
    Ok(TextTarget {
        hwnd: one_unambiguous_edit(&edits)?,
        inferred: true,
    })
}

/// Verified classic Win32 edit control. These system messages are below
/// WM_USER, so Windows marshals their buffers across process boundaries.
/// They do not post global input or activate the window.
// The Edit control's system messages (winuser.h).
const EM_GETSEL: u32 = 0x00B0;
const EM_SETSEL: u32 = 0x00B1;
const EM_GETPASSWORDCHAR: u32 = 0x00D2;

#[derive(Clone, Copy)]
pub(super) struct NativeEdit {
    hwnd: HWND,
    target: TargetBinding,
}

impl NativeEdit {
    pub(super) fn new(hwnd: HWND, target: TargetBinding) -> Result<Self, String> {
        if !native_edit_class(hwnd) {
            return Err("selection_unverified: no native edit selection provider".into());
        }
        let edit = Self { hwnd, target };
        edit.check()?;
        Ok(edit)
    }

    pub(super) fn handle(self) -> HWND {
        self.hwnd
    }

    fn writable(self) -> Result<bool, String> {
        if !owned_by(self.hwnd, self.target)
            || !native_edit_class(self.hwnd)
            || !unsafe { IsWindowVisible(self.hwnd) }.as_bool()
            || !unsafe { IsWindowEnabled(self.hwnd) }.as_bool()
        {
            return Err("stale_target: native edit ownership or visibility changed".into());
        }
        let style = unsafe { GetWindowLongPtrW(self.hwnd, GWL_STYLE) } as i32;
        if style == 0 {
            return Err("selection_unverified: native edit style unavailable".into());
        }
        if style & (ES_PASSWORD | ES_READONLY) != 0 {
            return Ok(false);
        }
        let password = self.message(EM_GETPASSWORDCHAR, 0, 0)?;
        if !owned_by(self.hwnd, self.target) {
            return Err("stale_target: native edit ownership changed".into());
        }
        Ok(password == 0)
    }

    fn check(self) -> Result<(), String> {
        if resolve_text_target(self.target)?.hwnd != self.hwnd {
            return Err("stale_target: native edit resolution changed".into());
        }
        if !self.writable()? {
            return Err("selection_unverified: native edit is secure or read-only".into());
        }
        Ok(())
    }

    fn message(self, msg: u32, w: usize, l: isize) -> Result<usize, String> {
        let mut result = 0usize;
        let sent = unsafe {
            SendMessageTimeoutW(
                self.hwnd,
                msg,
                WPARAM(w),
                LPARAM(l),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                500,
                Some(&mut result),
            )
        };
        if sent.0 == 0 {
            Err("selection_unverified: native edit message timed out or was rejected".into())
        } else {
            Ok(result)
        }
    }

    pub(super) fn value(self) -> Result<String, String> {
        self.check()?;
        let length = self.message(WM_GETTEXTLENGTH, 0, 0)?;
        if length > 1_000_000 {
            return Err("selection_unverified: native edit exceeds readback limit".into());
        }
        let mut buf = vec![0u16; length + 1];
        let read = self.message(WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
        if read != length || read >= buf.len() {
            return Err("selection_unverified: native edit value changed during readback".into());
        }
        self.check()?;
        String::from_utf16(&buf[..read]).map_err(|_| "selection_unverified: invalid native edit text".into())
    }

    pub(super) fn select_all(self, length: usize) -> Result<(), String> {
        self.check()?;
        self.message(EM_SETSEL, 0, -1)?;
        self.verify_selection(length)
    }

    pub(super) fn verify_selection(self, length: usize) -> Result<(), String> {
        self.check()?;
        let mut start = u32::MAX;
        let mut end = u32::MAX;
        self.message(
            EM_GETSEL,
            &mut start as *mut u32 as usize,
            &mut end as *mut u32 as isize,
        )?;
        if start == 0 && end as usize == length {
            Ok(())
        } else {
            Err("selection_unverified: the whole native edit is not selected".into())
        }
    }

    pub(super) fn replace(self, text: &str) -> Result<(), String> {
        self.check()?;
        if text.contains('\0') {
            return Err("replacement_unverified: native edit rejects NUL".into());
        }
        let value: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        if self.message(WM_SETTEXT, 0, value.as_ptr() as isize)? == 0 {
            return Err("replacement_unverified: native edit rejected the replacement".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod native_text_tests {
    use super::*;

    // Opt-in only, for the separately created nonactivating disposable
    // Notepad acceptance window. Verify its title and existing synthetic
    // content before running any text action. No brain or capture is used.
    #[test]
    fn unfocused_disposable_notepad_reselects_existing_native_edit() {
        let Ok(value) = std::env::var("FREEFALL_WINDOWS_UNFOCUSED_NOTEPAD_PID") else {
            return;
        };
        let pid: u32 = value.parse().unwrap();
        use freefall_client_core::backend::{Accessibility, BackgroundText};
        crate::win::init().unwrap();
        let target = crate::win::find_target("notepad").unwrap();
        assert_eq!(target.pid, pid);
        let roots = target_roots(target).unwrap();
        assert_eq!(roots.len(), 1);
        assert!(probe::title(roots[0].0 as isize).contains("WinFall-Synthetic-Unfocused-Notepad"));
        let foreground = unsafe { GetForegroundWindow() };
        let resolution = resolve_text_target(target).unwrap();
        assert!(resolution.inferred, "{resolution:?}");
        let edit = NativeEdit::new(resolution.hwnd, target).unwrap();
        let value = "Synthetic disposable text for WinFall acceptance only.";
        assert_eq!(edit.value().unwrap(), value);
        let mut ax = super::super::ax::WinAx::new(true).unwrap();
        assert_eq!(
            ax.background_text(target, BackgroundText::SelectAll).unwrap().unwrap(),
            "ax-select-all"
        );
        assert_eq!(
            ax.background_text(target, BackgroundText::Type("WinFall local Notepad matrix"))
                .unwrap()
                .unwrap(),
            "ax-value"
        );
        assert_eq!(edit.value().unwrap(), "WinFall local Notepad matrix");
        // The disposable window must end with its original synthetic data.
        let undo = ax.background_text(target, BackgroundText::Undo).unwrap();
        if undo.is_ok() {
            assert_eq!(undo.unwrap(), "ax-undo");
        } else {
            // Some classic controls lack a stable UIA identity; exact
            // replacement still works, but local Undo must fail closed.
            assert!(ax.background_text(target, BackgroundText::SelectAll).unwrap().is_ok());
            assert!(ax.background_text(target, BackgroundText::Type(value)).unwrap().is_ok());
        }
        assert_eq!(edit.value().unwrap(), value);
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
        eprintln!("actual unfocused Notepad: native replacement and original readback verified");
    }

    #[test]
    fn known_secure_native_edit_refuses_raw_input() {
        let Ok(value) = std::env::var("FREEFALL_WINDOWS_SECURE_EDIT_PID") else { return; };
        let pid: u32 = value.parse().unwrap();
        let target = crate::win::find_target("freefall-fixture").unwrap();
        assert_eq!(target.pid, pid);
        let root = target_roots(target).unwrap().into_iter().next().unwrap();
        let password = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDlgItem(Some(root), 2) }.unwrap();
        assert!(reject_secure_native(password, target).unwrap_err().starts_with("secure_target"));
    }

    #[test]
    fn unique_unfocused_edit_rejects_ambiguous_and_missing_candidates() {
        let h1 = HWND(1usize as *mut _);
        let h2 = HWND(2usize as *mut _);
        assert_eq!(one_unambiguous_edit(&[h1]), Ok(h1));
        assert!(one_unambiguous_edit(&[]).is_err());
        assert!(one_unambiguous_edit(&[h1, h2]).is_err());
    }
}

/// The broad screen route must never select OS shell/session controls,
/// console multiplexers, WinFall UI or the client's own infrastructure.
fn eligible_screen_executable(path: &str) -> bool {
    let name = path.rsplit(['\\', '/']).next().unwrap_or_default().to_ascii_lowercase();
    !name.is_empty()
        && !matches!(
            name.as_str(),
            "windowsterminal.exe"
                | "wt.exe"
                | "conhost.exe"
                | "openconsole.exe"
                | "cmd.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "applicationframehost.exe"
                | "consent.exe"
                | "logonui.exe"
                | "winlogon.exe"
                | "lsass.exe"
                | "csrss.exe"
                | "dwm.exe"
                | "taskmgr.exe"
                | "shellexperiencehost.exe"
                | "startmenuexperiencehost.exe"
                | "searchhost.exe"
                | "searchapp.exe"
                | "textinputhost.exe"
                | "winfall.windowsshell.exe"
                | "freefall-windows.exe"
                | "python.exe"
                | "pythonw.exe"
        )
}

fn eligible_window(raw: &winlist::RawWindow) -> Option<TargetBinding> {
    if !raw.on_screen() || raw.class.is_empty() || winlist::is_shell_window(&raw.class) {
        return None;
    }
    let (pid, _) = winlist::owner(raw);
    if pid == std::process::id() || !eligible_screen_executable(&probe::image_path(pid)?) || !probe::non_elevated(pid) {
        return None;
    }
    let target = TargetBinding {
        pid,
        start_time: probe::start_time(pid)?,
    };
    if probe::revalidate_target(target, raw.hwnd).is_err() {
        return None;
    }
    Some(target)
}

fn eligible_screen_target(target: TargetBinding) -> bool {
    if probe::start_time(target.pid) != Some(target.start_time) {
        return false;
    }
    // TargetBinding is process-based. Without a stable window binding a
    // second eligible top-level window in the same process is ambiguous for
    // later keyboard commands, so never silently choose between them.
    probe::raw_windows()
        .iter()
        .filter(|w| winlist::owner(w).0 == target.pid)
        .filter(|w| eligible_window(w) == Some(target))
        .take(2)
        .count()
        == 1
}

fn screen_hit_target(x: f64, y: f64) -> Result<TargetBinding, String> {
    if !x.is_finite()
        || !y.is_finite()
        || x < i32::MIN as f64
        || y < i32::MIN as f64
        || x > i32::MAX as f64
        || y > i32::MAX as f64
    {
        return Err("off_target_window".into());
    }
    let point = POINT {
        x: x.floor() as i32,
        y: y.floor() as i32,
    };
    let hit = unsafe { WindowFromPoint(point) };
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    let raw = probe::raw_windows()
        .into_iter()
        .find(|w| w.hwnd == root.0 as isize)
        .ok_or("off_target_window")?;
    let target = eligible_window(&raw).ok_or("off_target_window: screen point is not an eligible app")?;
    if !eligible_screen_target(target) {
        return Err("off_target_window: app window identity is ambiguous".into());
    }
    Ok(target)
}

fn exact_named_target(name: &str) -> Result<TargetBinding, String> {
    let name = name.trim();
    if name.is_empty() || name.contains(['\\', '/', ':']) {
        return Err("open_refused: supply an exact running application name".into());
    }
    let mut targets = Vec::new();
    for listing in super::enumerate_applications(None) {
        let identity = &listing.identity;
        let matches = identity.display_name.eq_ignore_ascii_case(name)
            || winlist::exe_matches(&identity.executable, name)
            || identity
                .app_user_model_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(name))
            || listing.aliases.iter().any(|alias| alias.eq_ignore_ascii_case(name));
        if matches && !targets.contains(&listing.target_binding) {
            targets.push(listing.target_binding);
        }
    }
    match targets.as_slice() {
        [] => Err("open_not_running: no matching visible application is running".into()),
        [target] if eligible_screen_target(*target) => Ok(*target),
        [..] => Err("open_refused: application identity is ambiguous, elevated, or ineligible".into()),
    }
}

fn desktop_window_owner(hwnd: HWND) -> Result<TargetBinding, String> {
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let raw = probe::raw_windows().into_iter().find(|w| w.hwnd == root.0 as isize)
        .ok_or("off_target_window: desktop window is unavailable")?;
    eligible_window(&raw).ok_or_else(|| "off_target_window: elevated, system or ineligible desktop app".into())
}

fn desktop_element_safe(element: &IUIAutomationElement, target: TargetBinding, focused: bool) -> bool {
    if unsafe { element.CurrentProcessId() }.ok() != Some(target.pid as i32) { return false; }
    let explicit = unsafe { element.GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, true) }
        .ok().and_then(|value| bool::try_from(&value).ok());
    match explicit {
        Some(password) => !password,
        None if !focused && unsafe { element.CurrentControlType() }.is_ok_and(|role| role.0 != crate::uia::control::EDIT) =>
            unsafe { element.CurrentIsPassword() }.is_ok_and(|value| !value.as_bool()),
        None => false,
    }
}

fn desktop_point(uia: &IUIAutomation, x: f64, y: f64) -> Result<TargetBinding, String> {
    if !x.is_finite() || !y.is_finite() || x < i32::MIN as f64 || y < i32::MIN as f64
        || x > i32::MAX as f64 || y > i32::MAX as f64 { return Err("off_target_window".into()); }
    let point = POINT { x: x.floor() as i32, y: y.floor() as i32 };
    let hit = unsafe { WindowFromPoint(point) };
    let target = desktop_window_owner(hit)?;
    if probe::pid_of(hit) == target.pid { reject_secure_native(hit, target)?; }
    let element = unsafe { uia.ElementFromPoint(point) }.map_err(|_| "secure_target: point cannot be verified")?;
    if !desktop_element_safe(&element, target, false) { return Err("secure_target: point cannot be verified as nonsecure".into()); }
    Ok(target)
}

fn desktop_foreground(uia: &IUIAutomation) -> Result<TargetBinding, String> {
    let foreground = unsafe { GetForegroundWindow() };
    let target = desktop_window_owner(foreground)?;
    let element = unsafe { uia.GetFocusedElement() }.map_err(|_| "secure_target: foreground control unavailable")?;
    if let Ok(hwnd) = unsafe { element.CurrentNativeWindowHandle() }
        && !hwnd.0.is_null() && probe::pid_of(hwnd) == target.pid {
        reject_secure_native(hwnd, target)?;
    }
    if !desktop_element_safe(&element, target, true) { return Err("secure_target: focused control cannot be verified as nonsecure".into()); }
    Ok(target)
}

fn dynamic_keyboard_window(target: TargetBinding) -> Result<HWND, String> {
    let roots = target_roots(target)?;
    match target_focus(target, &roots)? {
        Some(hwnd) => Ok(hwnd),
        None => Ok(resolve_text_target(target)?.hwnd),
    }
}

fn focus_window(target: TargetBinding) -> Result<HWND, String> {
    let windows = probe::windows();
    let top = winlist::paint_order(&windows, target)
        .last()
        .map(|(h, _)| probe::hwnd(*h))
        .ok_or("off_target_window")?;
    // A Store app's input thread is its CoreWindow's, not the frame host's.
    let top = probe::hwnd(probe::owner_of(top).1);
    // SAFETY: plain queries on a window of the target.
    unsafe {
        let thread = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let candidates = if GetGUIThreadInfo(thread, &mut gui).is_ok() {
            [gui.hwndFocus, gui.hwndCaret, gui.hwndActive].map(|h| h.0 as isize)
        } else {
            [0; 3]
        };
        let h = probe::hwnd(winlist::first_window(&candidates, top.0 as isize));
        if !owned_by(h, target) {
            return Err("off_target_window".into());
        }
        Ok(h)
    }
}

fn post(h: HWND, target: TargetBinding, msg: u32, wparam: usize, lparam: isize) -> Result<(), String> {
    if !owned_by(h, target) {
        return Err("off_target_window".into());
    }
    // SAFETY: PostMessageW copies the values; the window was checked to be the target's.
    unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam)) }.map_err(err("post"))
}

/// Password style/character are metadata only. Do not route raw Background
/// messages to a known secure native edit, including a control whose password
/// character was set independently of its initial style.
fn reject_secure_native(hwnd: HWND, target: TargetBinding) -> Result<(), String> {
    if !owned_by(hwnd, target) { return Err("off_target_window".into()); }
    if native_edit_class(hwnd) {
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as i32;
        let edit = NativeEdit { hwnd, target };
        if style == 0 || style & ES_PASSWORD != 0 || edit.message(EM_GETPASSWORDCHAR, 0, 0)? != 0 {
            return Err("secure_target: raw input to a secure or unverifiable edit is refused".into());
        }
    }
    Ok(())
}

fn background(events: &[PlannedEvent], target: TargetBinding, dynamic: bool) -> Result<&'static str, String> {
    let msgs = background::messages(events)?;
    let mut focus: Option<HWND> = None;
    if dynamic && !eligible_screen_target(target) {
        return Err("off_target_window: app target is stale or ambiguous".into());
    }
    for m in msgs {
        match m {
            Msg::Mouse { msg, x, y, wparam } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                if dynamic && screen_hit_target(x, y)? != target {
                    return Err("off_target_window".into());
                }
                // SAFETY: plain queries; the result is checked before use.
                let h = unsafe { WindowFromPoint(screen) };
                reject_secure_native(h, target)?;
                let mut client = screen;
                // SAFETY: valid window and out pointer.
                unsafe {
                    let _ = ScreenToClient(h, &mut client);
                }
                post(h, target, msg, wparam, background::point_lparam(client.x, client.y))?;
            }
            Msg::Wheel { msg, x, y, delta } => {
                let screen = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                if dynamic && screen_hit_target(x, y)? != target {
                    return Err("off_target_window".into());
                }
                // SAFETY: as above.
                let h = unsafe { WindowFromPoint(screen) };
                if !owned_by(h, target) {
                    return Err("off_target_window".into());
                }
                post(
                    h,
                    target,
                    msg,
                    ((delta as u16) as usize) << 16,
                    background::point_lparam(screen.x, screen.y),
                )?;
            }
            Msg::Key { msg, vk } => {
                let h = match focus {
                    Some(h) => h,
                    None => {
                        let hwnd = if dynamic { dynamic_keyboard_window(target)? } else { focus_window(target)? };
                        reject_secure_native(hwnd, target)?;
                        *focus.insert(hwnd)
                    },
                };
                // SAFETY: a pure mapping call.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                let extended = keys::EXTENDED_VKS.contains(&vk);
                post(h, target, msg, vk as usize, background::key_lparam(msg, scan, extended))?;
            }
            Msg::Char { unit } => {
                // A stop can interrupt long posted text without leaving a
                // synthetic key or mouse button down halfway through a pair.
                if crate::persistent::shell_interrupt_pending() {
                    return Err("input interrupted by shell stop".into());
                }
                let h = match focus {
                    Some(h) => h,
                    None => {
                        let hwnd = if dynamic { dynamic_keyboard_window(target)? } else { focus_window(target)? };
                        reject_secure_native(hwnd, target)?;
                        *focus.insert(hwnd)
                    },
                };
                post(h, target, background::WM_CHAR, unit as usize, 1)?;
            }
            Msg::Sleep { ms } => std::thread::sleep(Duration::from_millis(ms)),
        }
    }
    Ok("pid-events")
}

fn input(r: &Record) -> Option<INPUT> {
    Some(match *r {
        Record::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Sleep { .. } => return None,
    })
}

/// One SendInput call; returns how many records Windows accepted.
fn send(records: &[Record]) -> usize {
    let inputs: Vec<INPUT> = records.iter().filter_map(input).collect();
    if inputs.is_empty() {
        return records.len();
    }
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
}

/// The virtual screen and the foreground thread's keyboard layout.
fn screen_and_layout() -> (keys::VirtualScreen, HKL) {
    // SAFETY: system metrics and the foreground thread's layout are plain reads.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ];
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        (screen, GetKeyboardLayout(thread))
    }
}

fn layout_fn(layout: HKL) -> impl Fn(char) -> Option<i16> {
    move |c| {
        let mut units = [0u16; 2];
        // SAFETY: VkKeyScanExW is a pure lookup in the layout.
        (c.encode_utf16(&mut units).len() == 1).then(|| unsafe { VkKeyScanExW(units[0], layout) })
    }
}

impl WinInput {
    pub fn desktop_drive() -> Result<Self, String> {
        // A separate metadata-only UIA client checks the live point/focus.
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
            .map_err(err("desktop input verification"))?;
        let timeouts: IUIAutomation2 = uia.cast().map_err(err("desktop input timeout interface"))?;
        unsafe { timeouts.SetConnectionTimeout(500).and_then(|_| timeouts.SetTransactionTimeout(500)) }
            .map_err(err("desktop input timeout setup"))?;
        Ok(Self { desktop_uia: Some(uia), ..Self::default() })
    }

    fn drive(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        // SAFETY: GetAsyncKeyState only reads key state.
        keys::modifier_guard(
            &|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0,
            &keys::held_vks(&self.held),
        )?;
        if let Some(uia) = self.desktop_uia.as_ref() {
            if let Some(expected) = target {
                let mut cursor = POINT::default();
                unsafe { GetCursorPos(&mut cursor) }.map_err(err("desktop pointer position"))?;
                let on_target = |x: f64,y: f64| desktop_point(uia,x,y).ok() == Some(expected);
                keys::require_on_target(events, (cursor.x as f64,cursor.y as f64), &on_target,
                    desktop_foreground(uia).ok() == Some(expected))?;
            } else if !events.iter().all(|event| matches!(event, PlannedEvent::KeyUp { .. } | PlannedEvent::MouseUp { .. })) {
                return Err("off_target_window: desktop input requires a verified frame target".into());
            }
        } else if let Some(target) = target {
            // Private mode: the pointer and the keys stay on the bound app,
            // as in background mode. Checked before anything is sent.
            let mut cursor = POINT::default();
            // SAFETY: plain reads; results are checked before use.
            let (cursor, front) = unsafe {
                let _ = GetCursorPos(&mut cursor);
                (cursor, GetForegroundWindow())
            };
            let on_target = |x: f64, y: f64| {
                // SAFETY: a plain query; the window is checked against the target.
                owned_by(
                    unsafe {
                        WindowFromPoint(POINT {
                            x: x.floor() as i32,
                            y: y.floor() as i32,
                        })
                    },
                    target,
                )
            };
            keys::require_on_target(
                events,
                (cursor.x as f64, cursor.y as f64),
                &on_target,
                owned_by(front, target),
            )?;
        }
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_batch(front_layout);
        // Checked again before each typed character after the first (#939
        // review): Esc, a takeover, a held modifier or another window in
        // front stops the line within one pause.
        let user_input = monitor::user_input_count;
        // SAFETY: GetAsyncKeyState only reads key state.
        let modifiers =
            |held: &Held| keys::modifier_guard(&|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0, &keys::held_vks(held));
        // SAFETY: a plain read.
        let front = || unsafe { GetForegroundWindow() }.0 as isize;
        let desktop = self.desktop_uia.as_ref();
        let on_target = |w: isize| if let Some(uia) = desktop {
            target.is_some_and(|expected| desktop_foreground(uia).ok() == Some(expected))
        } else { target.is_none_or(|t| owned_by(HWND(w as *mut _), t)) };
        let mut watch = keys::TypingWatch::new(&user_input, &modifiers, &front, &on_target);
        let driven = keys::drive(
            events,
            screen,
            &layout_fn(layout),
            &mut self.held,
            &mut send,
            &mut |ms| std::thread::sleep(Duration::from_millis(ms)),
            &mut |ms, held| {
                std::thread::sleep(Duration::from_millis(ms));
                if crate::persistent::shell_interrupt_pending() {
                    return Err("input interrupted by shell stop".into());
                }
                watch.check(held)
            },
        );
        self.held_layout.after_batch(&self.held, layout);
        driven?;
        Ok("hid-events")
    }
}

impl Input for WinInput {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn background_target_at(&mut self, x: f64, y: f64) -> Result<TargetBinding, String> {
        let target = screen_hit_target(x, y)?;
        self.dynamic_target = Some(target);
        Ok(target)
    }

    fn background_target_valid(&mut self, target: TargetBinding) -> bool {
        eligible_screen_target(target)
    }

    fn desktop_drive_target_at(&mut self, x: f64, y: f64) -> Result<TargetBinding, String> {
        desktop_point(self.desktop_uia.as_ref().ok_or("desktop Drive consent unavailable")?, x, y)
    }

    fn desktop_drive_foreground(&mut self) -> Result<TargetBinding, String> {
        desktop_foreground(self.desktop_uia.as_ref().ok_or("desktop Drive consent unavailable")?)
    }

    fn open_app(&mut self, name: &str, mode: Mode, private: Option<TargetBinding>) -> Result<TargetBinding, String> {
        if mode != Mode::Background && !(mode == Mode::Drive && self.desktop_uia.is_some() && private.is_none()) {
            return Err("open_refused: only nonactivating Background app resolution is supported".into());
        }
        let target = match exact_named_target(name) {
            Ok(target) => target,
            Err(error) if private.is_none() && error.starts_with("open_not_running:") => {
                super::launch::registered_app(name, eligible_screen_executable, eligible_screen_target)?
            }
            Err(error) => return Err(error),
        };
        if let Some(private) = private {
            if private != target {
                return Err("off_target_app".into());
            }
        } else {
            self.dynamic_target = Some(target);
        }
        // The already-running window remains where the user left it. There
        // is no foreground activation, global key, or shell execution.
        Ok(target)
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        if crate::persistent::shell_interrupt_pending() {
            return Err("input interrupted by shell stop".into());
        }
        match mode {
            Mode::Background => {
                let target = target.ok_or("no_target_app")?;
                background(events, target, self.dynamic_target == Some(target))
            }
            Mode::Drive => self.drive(events, target),
            Mode::DryRun | Mode::Guide => Err("bad_command: nothing is posted in this mode".into()),
        }
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::release_records)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_with(keys::let_go_records)
    }
}

type Records = fn(&Held, keys::VirtualScreen, &dyn Fn(char) -> Option<i16>) -> Vec<keys::Record>;

impl WinInput {
    fn release_with(&mut self, records_for: Records) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let names = self.held.names();
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_release(front_layout);
        let records = records_for(&self.held, screen, &layout_fn(layout));
        // Forget them either way: retrying a blocked release would only repeat.
        self.held.clear();
        if send(&records) < records.len() {
            return Err(format!("input: Windows blocked releasing {}", names.join(", ")));
        }
        Ok(names)
    }
}
