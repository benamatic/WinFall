//! Local, metadata-only UI Automation password-field scan for WGC.
//! No accessible values, names, help text, or screenshots cross this seam.
use std::time::{Duration, Instant};

use freefall_client_core::privacy::TargetBinding;
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    AutomationElementMode_None, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationElement, TreeScope_Element, TreeScope_Subtree, UIA_BoundingRectanglePropertyId,
    UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_ProcessIdPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::Interface;

use super::probe;
use crate::{uia, winlist};

const MAX_NODES: usize = 6_000;
const MAX_DEPTH: usize = 40;
const TIME_BUDGET: Duration = Duration::from_millis(1_500);
const UIA_TIMEOUT_MS: u32 = 500;

#[derive(Debug, Clone, PartialEq)]
struct WindowMask {
    hwnd: isize,
    root: isize,
    owner: TargetBinding,
    rect: [f64; 4],
    password_rects: Vec<[f64; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Snapshot {
    windows: Vec<WindowMask>,
    focused: Option<[f64; 4]>,
}

impl Snapshot {
    pub(super) fn rects(&self) -> Vec<[f64; 4]> {
        self.windows
            .iter()
            .flat_map(|w| w.password_rects.iter().copied())
            .chain(self.focused)
            .collect()
    }
}

pub(super) struct PasswordMask {
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    focus_cache: IUIAutomationCacheRequest,
}

fn held(reason: &str) -> String {
    format!("frame held: {reason}")
}

fn intersects(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

fn password_rect(password: bool, offscreen: bool, bounds: RECT) -> Result<Option<[f64; 4]>, String> {
    if !password {
        return Ok(None);
    }
    if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        // An explicitly offscreen field with no area contributes no pixels.
        if offscreen {
            return Ok(None);
        }
        return Err(held("password field has no usable bounds"));
    }
    // Mask positive-area bounds even if the provider calls them offscreen.
    Ok(Some([
        bounds.left as f64,
        bounds.top as f64,
        (bounds.right as i64 - bounds.left as i64) as f64,
        (bounds.bottom as i64 - bounds.top as i64) as f64,
    ]))
}

impl PasswordMask {
    pub(super) fn new() -> Result<Self, String> {
        // SAFETY: WinCapture is created on the initialized COM client thread.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| held("UI Automation is unavailable"))?;
            // Bound provider calls; an inaccessible/hung provider must hold,
            // not stall the desktop pipeline or fall back to unmasked pixels.
            let timeouts: IUIAutomation2 = uia.cast().map_err(|e| {
                held(&format!(
                    "UI Automation timeout interface unavailable ({:#010x})",
                    e.code().0
                ))
            })?;
            timeouts
                .SetConnectionTimeout(UIA_TIMEOUT_MS)
                .and_then(|_| timeouts.SetTransactionTimeout(UIA_TIMEOUT_MS))
                .map_err(|e| held(&format!("UI Automation timeout setting failed ({:#010x})", e.code().0)))?;
            let cache = Self::cache(&uia, false)?;
            let focus_cache = Self::cache(&uia, true)?;
            Ok(Self {
                uia,
                cache,
                focus_cache,
            })
        }
    }

    unsafe fn cache(uia: &IUIAutomation, focused: bool) -> Result<IUIAutomationCacheRequest, String> {
        unsafe {
            let cache = uia
                .CreateCacheRequest()
                .map_err(|_| held("password scan cache unavailable"))?;
            for property in [
                UIA_IsPasswordPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_ControlTypePropertyId,
                UIA_ProcessIdPropertyId,
            ] {
                cache
                    .AddProperty(property)
                    .map_err(|_| held("password metadata unavailable"))?;
            }
            cache
                .SetTreeFilter(
                    &uia.RawViewCondition()
                        .map_err(|_| held("password scan tree unavailable"))?,
                )
                .and_then(|_| cache.SetTreeScope(if focused { TreeScope_Element } else { TreeScope_Subtree }))
                .and_then(|_| cache.SetAutomationElementMode(AutomationElementMode_None))
                .map_err(|_| held("password scan cache unavailable"))?;
            Ok(cache)
        }
    }

    fn field_rect(element: &IUIAutomationElement, focused: bool) -> Result<Option<[f64; 4]>, String> {
        unsafe {
            // Query explicit classification first. For an explicitly nonsecure
            // element, visibility and role cannot change the password decision.
            // All nodes still participate in the same bounded raw subtree walk.
            let explicit = element
                .GetCachedPropertyValueEx(UIA_IsPasswordPropertyId, true)
                .ok()
                .and_then(|v| bool::try_from(&v).ok());
            if explicit == Some(false) {
                return Ok(None);
            }
            let offscreen = element
                .CachedIsOffscreen()
                .map_err(|_| held("a control visibility could not be checked"))?
                .as_bool();
            let password = match explicit {
                Some(password) => password,
                None => {
                    let control_type = element.CachedControlType()
                        .map_err(|_| held("a control type could not be checked"))?
                        .0;
                    if focused || (!offscreen && control_type == uia::control::EDIT) {
                        return Err(held("a possibly secure control could not be checked"));
                    }
                    element.CachedIsPassword()
                        .map_err(|_| held("password metadata unavailable"))?
                        .as_bool()
                }
            };
            if !password {
                return Ok(None);
            }
            let bounds = element
                .CachedBoundingRectangle()
                .map_err(|_| held("password bounds unavailable"))?;
            password_rect(true, offscreen, bounds)
        }
    }

    fn walk(
        element: &IUIAutomationElement,
        depth: usize,
        remaining: &mut usize,
        deadline: Instant,
        rects: &mut Vec<[f64; 4]>,
    ) -> Result<(), String> {
        if crate::persistent::shell_interrupt_pending() {
            return Err(held("shell stop pending"));
        }
        if *remaining == 0 {
            return Err(held("password scan exceeded its node budget"));
        }
        if depth > MAX_DEPTH {
            return Err(held("password scan exceeded its depth budget"));
        }
        if Instant::now() >= deadline {
            return Err(held("password scan exceeded its time budget"));
        }
        *remaining -= 1;
        if let Some(rect) = Self::field_rect(element, false)? {
            rects.push(rect);
            // Mask the entire secure control without walking anything under it.
            return Ok(());
        }
        let children = match unsafe { element.GetCachedChildren() } {
            Ok(children) => children,
            // UIA returns S_OK with a null array for a cached leaf.
            // windows-core exposes the null interface as Err(S_OK).
            Err(e) if e.code().is_ok() => return Ok(()),
            Err(e) => {
                return Err(held(&format!(
                    "password scan children unavailable ({:#010x})",
                    e.code().0
                )));
            }
        };
        let count = unsafe { children.Length() }.map_err(|e| {
            held(&format!(
                "password scan child length unavailable ({:#010x})",
                e.code().0
            ))
        })?;
        for i in 0..count {
            let child = unsafe { children.GetElement(i) }
                .map_err(|e| held(&format!("password scan child unavailable ({:#010x})", e.code().0)))?;
            Self::walk(&child, depth + 1, remaining, deadline, rects)?;
        }
        Ok(())
    }

    /// Check the actual desktop window roots, not the UIA element table.
    /// Private scope touches only the bound process's captured windows.
    pub(super) fn scan(&self, target: Option<TargetBinding>, region: [f64; 4]) -> Result<Snapshot, String> {
        let deadline = Instant::now() + TIME_BUDGET;
        let mut remaining = MAX_NODES;
        let mut windows = Vec::new();
        for raw in probe::visible_raw_windows() {
            if crate::persistent::shell_interrupt_pending() {
                return Err(held("shell stop pending"));
            }
            if !raw.on_screen() || !intersects(raw.rect(), region) {
                continue;
            }
            let (pid, root) = winlist::owner(&raw);
            if target.is_some_and(|t| t.pid != pid) {
                continue;
            }
            let owner = TargetBinding {
                pid,
                start_time: probe::start_time(pid).ok_or_else(|| held("window ownership cannot be checked"))?,
            };
            if target.is_some_and(|t| t != owner) {
                return Err(held("private target ownership changed"));
            }
            if Instant::now() >= deadline {
                return Err(held(&format!("password scan timed out ({} windows, {} nodes checked)", windows.len(), MAX_NODES - remaining)));
            }
            // A hosted UIA root can represent more than one enumerated HWND.
            // Reuse only an identical root with the same verified process
            // lifetime in this scan. Every HWND still keeps, and revalidates,
            // its own geometry and ownership. The next scan builds anew.
            let mut password_rects = if let Some(scanned) = windows.iter()
                .find(|window: &&WindowMask| window.root == root && window.owner == owner)
            {
                scanned.password_rects.clone()
            } else {
                let element = unsafe { self.uia.ElementFromHandleBuildCache(probe::hwnd(root), &self.cache) }
                    .map_err(|_| held("a captured window cannot be checked for password fields"))?;
                if unsafe { element.CachedProcessId() }.ok() != Some(pid as i32) {
                    return Err(held("password scan window ownership changed"));
                }
                let mut rects = Vec::new();
                Self::walk(&element, 0, &mut remaining, deadline, &mut rects)
                    .map_err(|reason| format!("{reason} ({} windows, {} nodes checked)", windows.len(), MAX_NODES - remaining))?;
                rects
            };
            // Recheck process identity and frame owner after both provider calls.
            let (after_pid, after_root) = probe::owner_of(probe::hwnd(raw.hwnd));
            if (after_pid, after_root) != (pid, root) || probe::start_time(pid) != Some(owner.start_time) {
                return Err(held("password scan window ownership changed"));
            }
            password_rects.sort_by(|a, b| {
                a[0].total_cmp(&b[0])
                    .then(a[1].total_cmp(&b[1]))
                    .then(a[2].total_cmp(&b[2]))
                    .then(a[3].total_cmp(&b[3]))
            });
            password_rects.dedup();
            windows.push(WindowMask {
                hwnd: raw.hwnd,
                root,
                owner,
                rect: raw.rect(),
                password_rects,
            });
        }
        if windows.is_empty() {
            return Err(held("no captured window could be checked for password fields"));
        }

        let foreground = unsafe { GetForegroundWindow() }.0 as isize;
        let focused = if let Some(window) = windows.iter().find(|w| w.hwnd == foreground) {
            // The foreground control may be absent from the ordinary tree
            // during a transient dialog; explicitly check it as well.
            let focus = unsafe { self.uia.GetFocusedElementBuildCache(&self.focus_cache) }
                .map_err(|_| held("focused control cannot be checked for password fields"))?;
            if unsafe { focus.CachedProcessId() }.ok() != Some(window.owner.pid as i32) {
                return Err(held("focused control ownership could not be checked"));
            }
            Self::field_rect(&focus, true)?
        } else {
            None
        };
        if Instant::now() >= deadline {
            return Err(held(&format!("password scan timed out ({} windows, {} nodes checked)", windows.len(), MAX_NODES - remaining)));
        }
        Ok(Snapshot { windows, focused })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_password_with_unknown_bounds_holds_and_offscreen_area_is_masked() {
        let empty = RECT::default();
        assert!(password_rect(true, false, empty).is_err());
        assert_eq!(password_rect(true, true, empty).unwrap(), None);
        let bounds = RECT {
            left: -80,
            top: 7,
            right: -60,
            bottom: 17,
        };
        assert_eq!(
            password_rect(true, true, bounds).unwrap(),
            Some([-80.0, 7.0, 20.0, 10.0])
        );
        assert_eq!(password_rect(false, false, empty).unwrap(), None);
    }
}
