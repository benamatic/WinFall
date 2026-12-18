//! UI Automation on the bound target only: ElementFromHandleBuildCache on each
//! of the target's top-level windows with one cache request (control view,
//! subtree), then `uia::to_ax`. Field values are read afterwards for plain
//! text fields only; a password field, and anything under one, is never read.
//!
//! A Store app is read from its CoreWindow (winlist::owner), never from the
//! frame host that draws every Store app.
//!
//! Acting never touches the pointer: InvokePattern, TogglePattern,
//! SelectionItemPattern, ExpandCollapsePattern, ValuePattern.SetValue and
//! SetFocus on the element the session picked from the table, and as the last
//! press choice LegacyIAccessible DoDefaultAction (classic Win32 controls with
//! none of those patterns). One action is chosen in `uia::plan_act`; never a
//! password field.

use std::collections::VecDeque;

use freefall_client_core::backend::{Accessibility, AxAction, BackgroundText};
use freefall_client_core::privacy::{AxNode, TargetBinding};
use freefall_client_core::protocol::AxElement;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern, IUIAutomationSelectionItemPattern,
    IUIAutomationTextPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TreeScope_Subtree, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ClassNamePropertyId, UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId, UIA_HelpTextPropertyId,
    UIA_InvokePatternId, UIA_IsDialogPropertyId, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId,
    UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId,
    UIA_SelectionItemPatternId, UIA_TextPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
    UIA_WindowIsModalPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BSTR, Interface};

use super::input::NativeEdit;
use super::probe;
use crate::uia::{self, Patterns, SelectionFingerprint, UiaAct, UiaElement, property};
use crate::winlist;

// The pure module's ids are the SDK's: checked when this compiles for Windows.
const _: () = {
    assert!(UIA_BoundingRectanglePropertyId.0 == property::BOUNDING_RECTANGLE);
    assert!(UIA_ProcessIdPropertyId.0 == property::PROCESS_ID);
    assert!(UIA_ControlTypePropertyId.0 == property::CONTROL_TYPE);
    assert!(UIA_NamePropertyId.0 == property::NAME);
    assert!(UIA_IsEnabledPropertyId.0 == property::IS_ENABLED);
    assert!(UIA_AutomationIdPropertyId.0 == property::AUTOMATION_ID);
    assert!(UIA_HelpTextPropertyId.0 == property::HELP_TEXT);
    assert!(UIA_IsPasswordPropertyId.0 == property::IS_PASSWORD);
    assert!(UIA_ClassNamePropertyId.0 == property::CLASS_NAME);
    assert!(UIA_WindowIsModalPropertyId.0 == property::WINDOW_IS_MODAL);
    assert!(UIA_IsDialogPropertyId.0 == property::IS_DIALOG);
};

/// Bounds of one read, so a huge app cannot stall the session.
const MAX_NODES: usize = 3000;
const MAX_DEPTH: usize = 40;

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("uia: {what}: {e}")
}

/// A cached boolean property; false when it is not cached, not supported or
/// not a boolean.
unsafe fn cached_bool(e: &IUIAutomationElement, id: i32) -> bool {
    // SAFETY: a cached read on an element from this thread's UIA client.
    unsafe { e.GetCachedPropertyValue(UIA_PROPERTY_ID(id)) }
        .ok()
        .and_then(|v| bool::try_from(&v).ok())
        .unwrap_or(false)
}

enum SelectionState {
    Failed,
    Verified {
        field: SelectedField,
        target: TargetBinding,
        fingerprint: SelectionFingerprint,
    },
}

enum SelectedField {
    Uia(IUIAutomationElement),
    Native(HWND),
}

// Exact before/after pairs stay in process memory only. The private history
// is capped at eight records of at most 8 KiB each; other scopes retain the
// prior single-record behavior. Secure/read-only fields cannot be recorded.
const MAX_UNDO_BYTES: usize = 8 * 1024;
const MAX_PRIVATE_UNDO_STEPS: usize = 8;

struct UndoRecord {
    field: SelectedField,
    // In addition to native HWND validation, hold a live UIA identity for
    // native edits. If the provider cannot prove it, this edit has no undo.
    native_identity: Option<IUIAutomationElement>,
    target: TargetBinding,
    before: String,
    after: String,
}

enum TextMethod {
    Uia(IUIAutomationTextPattern, IUIAutomationValuePattern),
    Native(NativeEdit),
}

impl TextMethod {
    fn value(&self) -> Result<String, String> {
        match self {
            Self::Uia(_, value) => unsafe { value.CurrentValue() }
                .map(|v| v.to_string())
                .map_err(err("text readback")),
            Self::Native(edit) => edit.value(),
        }
    }

    fn select_all(&self, length: usize) -> Result<(), String> {
        match self {
            Self::Uia(text, _) => {
                unsafe { text.DocumentRange().and_then(|range| range.Select()) }.map_err(err("select all"))?;
                WinAx::whole_selected(text)
            }
            Self::Native(edit) => edit.select_all(length),
        }
    }

    fn verify_selection(&self, length: usize) -> Result<(), String> {
        match self {
            Self::Uia(text, _) => WinAx::whole_selected(text),
            Self::Native(edit) => edit.verify_selection(length),
        }
    }

    fn replace(&self, text: &str) -> Result<(), String> {
        match self {
            Self::Uia(_, value) => unsafe { value.SetValue(&BSTR::from(text)) }.map_err(err("replace selection")),
            Self::Native(edit) => edit.replace(text),
        }
    }

    fn native_handle(&self) -> Option<HWND> {
        match self {
            Self::Uia(_, _) => None,
            Self::Native(edit) => Some(edit.handle()),
        }
    }
}

pub struct WinAx {
    /// Background mode (#747): focus-stealing UIA actions are refused.
    background: bool,
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    /// Live elements of the last read, indexed by `UiaElement::handle`.
    store: Vec<IUIAutomationElement>,
    last: Vec<UiaElement>,
    selection: Option<SelectionState>,
    undo: VecDeque<UndoRecord>,
    private_target: Option<TargetBinding>,
}

impl WinAx {
    pub fn new(background: bool) -> Result<WinAx, String> {
        Self::for_target(background, None)
    }

    pub(super) fn for_target(background: bool, target: Option<TargetBinding>) -> Result<WinAx, String> {
        // SAFETY: COM is initialized (MTA) by win::init.
        unsafe {
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).map_err(err("CUIAutomation8"))?;
            // A stuck application provider must not monopolize the input and
            // audio pump. UIA calls which exceed the budget fail closed.
            let timeouts: IUIAutomation2 = uia.cast().map_err(err("UIA timeout interface"))?;
            timeouts.SetConnectionTimeout(500).map_err(err("UIA connection timeout"))?;
            timeouts.SetTransactionTimeout(500).map_err(err("UIA transaction timeout"))?;
            let cache = uia.CreateCacheRequest().map_err(err("cache request"))?;
            for id in property::CACHED {
                cache.AddProperty(UIA_PROPERTY_ID(id)).map_err(err("cache property"))?;
            }
            for id in property::DIALOG {
                // An older system refuses IsDialog: the others still tell a dialog.
                let _ = cache.AddProperty(UIA_PROPERTY_ID(id));
            }
            cache.SetTreeScope(TreeScope_Subtree).map_err(err("tree scope"))?;
            cache
                .SetTreeFilter(&uia.ControlViewCondition().map_err(err("control view"))?)
                .map_err(err("tree filter"))?;
            Ok(WinAx {
                background,
                uia,
                cache,
                store: Vec::new(),
                last: Vec::new(),
                selection: None,
                undo: VecDeque::new(),
                private_target: if background { target } else { None },
            })
        }
    }

    /// One cached element to the pure struct; its value read only when allowed.
    fn read(&mut self, e: &IUIAutomationElement, under_password: bool, depth: usize) -> Result<UiaElement, String> {
        // SAFETY: cached reads on an element from this thread's UIA client.
        unsafe {
            let control_type = e.CachedControlType().map(|c| c.0).unwrap_or(0); // unknown: "group", never listed as a control
            let is_password = e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true); // unknown: treat as secret
            let r = e.CachedBoundingRectangle().unwrap_or_default();
            let mut out = UiaElement {
                handle: self.store.len(),
                control_type,
                name: e.CachedName().map(|s| s.to_string()).unwrap_or_default(),
                automation_id: e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default(),
                help_text: e.CachedHelpText().map(|s| s.to_string()).unwrap_or_default(),
                is_enabled: e.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                is_password,
                process_id: e.CachedProcessId().unwrap_or(0) as u32,
                class_name: e.CachedClassName().map(|s| s.to_string()).unwrap_or_default(),
                is_dialog: cached_bool(e, property::IS_DIALOG),
                is_modal: cached_bool(e, property::WINDOW_IS_MODAL),
                // Screen rect for now; mapped to frame pixels by `tree`.
                rect: [
                    r.left as i64,
                    r.top as i64,
                    (r.right - r.left) as i64,
                    (r.bottom - r.top) as i64,
                ],
                ..Default::default()
            };
            self.store.push(e.clone());
            if uia::reads_value(control_type, is_password, under_password)
                && let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                && let Ok(v) = p.CurrentValue()
            {
                out.value = Some(uia::clip_value(&v.to_string()));
            }
            if depth < MAX_DEPTH
                && self.store.len() < MAX_NODES
                && let Ok(children) = e.GetCachedChildren()
            {
                let n = children.Length().unwrap_or(0);
                for i in 0..n {
                    if self.store.len() >= MAX_NODES {
                        break;
                    }
                    if let Ok(c) = children.GetElement(i) {
                        let child = self.read(&c, under_password || is_password, depth + 1)?;
                        out.children.push(child);
                    }
                }
            }
            Ok(out)
        }
    }

    /// Resolve the actual UIA focus on the selected process. For a covered
    /// native window, its own GUI-thread focus is accepted, but never an
    /// inferred rectangle or a different process's foreground control.
    fn focused_text(&self, target: TargetBinding) -> Result<IUIAutomationElement, String> {
        let focus = unsafe { self.uia.GetFocusedElement() }
            .ok()
            .filter(|e| unsafe { e.CurrentProcessId() }.ok() == Some(target.pid as i32));
        let live = match focus {
            Some(e) => e,
            None => {
                let target = super::input::resolve_text_target(target)?;
                if target.inferred {
                    return Err("selection_unverified: inferred native edit requires native messages".into());
                }
                unsafe { self.uia.ElementFromHandle(target.hwnd) }.map_err(err("focused control"))?
            }
        };
        Self::check_text(&live, target)?;
        Ok(live)
    }

    fn selection_target(&self, target: TargetBinding) -> Result<(TextMethod, SelectedField), String> {
        let focused = unsafe { self.uia.GetFocusedElement() }
            .ok()
            .filter(|e| unsafe { e.CurrentProcessId() }.ok() == Some(target.pid as i32));
        let live = match focused {
            Some(e) => e,
            None => {
                let resolved = super::input::resolve_text_target(target)?;
                if resolved.inferred {
                    // A no-activate classic Notepad may expose no UIA Edit
                    // child or thread focus at all. Native class, ownership,
                    // visibility, password checks and unique resolution are
                    // explicit here; never invoke UIA Select on this path.
                    if let Ok(element) = unsafe { self.uia.ElementFromHandle(resolved.hwnd) }
                        && unsafe { element.CurrentIsPassword() }.is_ok_and(|v| v.as_bool())
                    {
                        return Err("selection_unverified: inferred native edit is secure".into());
                    }
                    let edit = NativeEdit::new(resolved.hwnd, target)?;
                    return Ok((TextMethod::Native(edit), SelectedField::Native(resolved.hwnd)));
                }
                unsafe { self.uia.ElementFromHandle(resolved.hwnd) }.map_err(err("focused control"))?
            }
        };
        Self::check_text(&live, target)?;
        let method = Self::select_method(&live, target)?;
        let field = match method.native_handle() {
            Some(hwnd) => SelectedField::Native(hwnd),
            None => SelectedField::Uia(live),
        };
        Ok((method, field))
    }

    fn check_text(live: &IUIAutomationElement, target: TargetBinding) -> Result<(), String> {
        let valid = probe::start_time(target.pid) == Some(target.start_time)
            && unsafe { live.CurrentProcessId() }.ok() == Some(target.pid as i32)
            && unsafe { live.CurrentIsPassword() }.is_ok_and(|v| !v.as_bool())
            && unsafe { live.CurrentIsEnabled() }.is_ok_and(|v| v.as_bool())
            && unsafe { live.CurrentControlType() }.is_ok_and(|c| {
                c.0 == uia::control::EDIT || (c.0 == uia::control::DOCUMENT && Self::native_edit(live, target).is_ok())
            });
        if valid {
            Ok(())
        } else {
            Err("selection_unverified: focused target is not a known non-secure edit control".into())
        }
    }

    fn native_edit(live: &IUIAutomationElement, target: TargetBinding) -> Result<NativeEdit, String> {
        let hwnd = unsafe { live.CurrentNativeWindowHandle() }.map_err(err("native edit handle"))?;
        NativeEdit::new(hwnd, target)
    }

    fn select_method(live: &IUIAutomationElement, target: TargetBinding) -> Result<TextMethod, String> {
        // Some native EDIT providers expose ValuePattern but no TextPattern.
        // In that case use only the verified edit HWND's selection messages,
        // never try global keystrokes or a different control.
        let has_text = unsafe { live.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.is_ok();
        let has_value = unsafe { live.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }.is_ok();
        if has_text && has_value {
            let (text, value) = Self::text_patterns(live)?;
            Ok(TextMethod::Uia(text, value))
        } else {
            Ok(TextMethod::Native(Self::native_edit(live, target)?))
        }
    }

    fn text_patterns(
        live: &IUIAutomationElement,
    ) -> Result<(IUIAutomationTextPattern, IUIAutomationValuePattern), String> {
        let text = unsafe { live.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }
            .map_err(err("selection pattern"))?;
        let value = unsafe { live.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            .map_err(err("value pattern"))?;
        if unsafe { value.CurrentIsReadOnly() }
            .map(|b| b.as_bool())
            .unwrap_or(true)
        {
            return Err("selection_unverified: the field is read-only".into());
        }
        Ok((text, value))
    }

    fn whole_selected(text: &IUIAutomationTextPattern) -> Result<(), String> {
        let doc = unsafe { text.DocumentRange() }.map_err(err("document range"))?;
        let ranges = unsafe { text.GetSelection() }.map_err(err("text selection"))?;
        if unsafe { ranges.Length() }.map_err(err("selection length"))? != 1 {
            return Err("selection_unverified: expected one full selection".into());
        }
        let selection = unsafe { ranges.GetElement(0) }.map_err(err("selection range"))?;
        let start =
            unsafe { selection.CompareEndpoints(TextPatternRangeEndpoint_Start, &doc, TextPatternRangeEndpoint_Start) }
                .map_err(err("selection start"))?;
        let end =
            unsafe { selection.CompareEndpoints(TextPatternRangeEndpoint_End, &doc, TextPatternRangeEndpoint_End) }
                .map_err(err("selection end"))?;
        if start == 0 && end == 0 {
            Ok(())
        } else {
            Err("selection_unverified: the whole field is not selected".into())
        }
    }

    fn select_all(&mut self, target: TargetBinding) -> Result<&'static str, String> {
        // Keep a failure marker so even if the planner sends type next,
        // an unverified selection cannot turn into an append.
        self.selection = Some(SelectionState::Failed);
        let foreground = unsafe { GetForegroundWindow() };
        let (method, field) = self.selection_target(target)?;
        let before = method.value()?;
        let fingerprint = SelectionFingerprint::new(&before);
        if crate::persistent::shell_interrupt_pending() {
            return Err("input interrupted by shell stop".into());
        }
        method.select_all(before.encode_utf16().count())?;
        if let SelectedField::Uia(element) = &field {
            let current = self.focused_text(target)?;
            if !unsafe { self.uia.CompareElements(element, &current) }.is_ok_and(|v| v.as_bool()) {
                return Err("selection_unverified: UIA focus changed".into());
            }
        }
        // NativeEdit::value rechecks exact HWND, ownership, selection target
        // and secure/writable status before every field read.
        if unsafe { GetForegroundWindow() } != foreground || SelectionFingerprint::new(&method.value()?) != fingerprint
        {
            return Err("selection_unverified: target, foreground, or value changed".into());
        }
        self.selection = Some(SelectionState::Verified {
            field,
            target,
            fingerprint,
        });
        Ok("ax-select-all")
    }

    fn replace_selection(&mut self, target: TargetBinding, replacement: &str) -> Result<&'static str, String> {
        let previous = self.selection.take();
        // An ambiguous provider write must not be retried as a raw append.
        self.selection = Some(SelectionState::Failed);
        let Some(SelectionState::Verified {
            field,
            target: selected_target,
            fingerprint,
        }) = previous
        else {
            return Err("replacement_unverified: no verified whole-field selection".into());
        };
        if selected_target != target {
            return Err("stale_target".into());
        }
        let foreground = unsafe { GetForegroundWindow() };
        let method = self.selected_method(target, &field)?;
        let before = method.value()?;
        method.verify_selection(before.encode_utf16().count())?;
        if SelectionFingerprint::new(&before) != fingerprint {
            return Err("stale_target: selected text was edited".into());
        }
        if let SelectedField::Uia(element) = &field {
            Self::check_text(element, target)?;
        }
        if crate::persistent::shell_interrupt_pending() {
            return Err("input interrupted by shell stop".into());
        }
        // A provider failure after writing leaves the result uncertain. Hold
        // the history locally until both the write and readback are verified;
        // every early return after this point discards it.
        let mut previous = std::mem::take(&mut self.undo);
        method.replace(replacement)?;
        if let SelectedField::Uia(element) = &field {
            Self::check_text(element, target)?;
        }
        let after = method.value()?;
        if after != replacement || unsafe { GetForegroundWindow() } != foreground {
            return Err("replacement_unverified: field readback or foreground changed".into());
        }
        self.selection = None;
        if before != after && before.len().saturating_add(after.len()) <= MAX_UNDO_BYTES {
            let native_identity = match &field {
                SelectedField::Native(hwnd) => self.native_undo_identity(*hwnd, target).ok(),
                SelectedField::Uia(_) => None,
            };
            if !matches!(field, SelectedField::Native(_)) || native_identity.is_some() {
                let record = UndoRecord { field, native_identity, target, before, after };
                let private = self.private_target == Some(target);
                if !private || !previous.back().is_some_and(|last| self.undo_contiguous(last, &record)) {
                    previous.clear();
                }
                previous.push_back(record);
                while previous.len() > MAX_PRIVATE_UNDO_STEPS {
                    previous.pop_front();
                }
                self.undo = previous;
            }
        }
        Ok("ax-value")
    }

    fn selected_method(&self, target: TargetBinding, field: &SelectedField) -> Result<TextMethod, String> {
        match field {
            SelectedField::Native(hwnd) => Ok(TextMethod::Native(NativeEdit::new(*hwnd, target)?)),
            SelectedField::Uia(element) => {
                let current = self.focused_text(target)?;
                if !unsafe { self.uia.CompareElements(element, &current) }.is_ok_and(|v| v.as_bool()) {
                    return Err("stale_target".into());
                }
                let (text, value) = Self::text_patterns(&current)?;
                Ok(TextMethod::Uia(text, value))
            }
        }
    }

    fn native_undo_identity(&self, hwnd: HWND, target: TargetBinding) -> Result<IUIAutomationElement, String> {
        let identity = unsafe { self.uia.ElementFromHandle(hwnd) }.map_err(err("undo identity"))?;
        Self::check_text(&identity, target)?;
        if unsafe { identity.CurrentNativeWindowHandle() }.ok() != Some(hwnd) {
            return Err("undo_stale: edit handle changed".into());
        }
        Ok(identity)
    }

    fn undo_contiguous(&self, previous: &UndoRecord, next: &UndoRecord) -> bool {
        if previous.target != next.target || previous.after != next.before { return false; }
        let identities = match (&previous.field, &next.field) {
            (SelectedField::Uia(left), SelectedField::Uia(right)) => Some((left, right)),
            (SelectedField::Native(left), SelectedField::Native(right)) if left == right =>
                previous.native_identity.as_ref().zip(next.native_identity.as_ref()),
            _ => None,
        };
        identities.is_some_and(|(left, right)| {
            unsafe { self.uia.CompareElements(left, right) }.is_ok_and(|same| same.as_bool())
        })
    }

    fn undo_replacement(&mut self, target: TargetBinding) -> Result<&'static str, String> {
        self.selection = None;
        // A stale identity, value mismatch, Stop, or uncertain undo discards
        // the entire chain. Only a verified restoration exposes the next step.
        let mut previous = std::mem::take(&mut self.undo);
        let record = previous.pop_back().ok_or("undo_unavailable: no verified replacement")?;
        if record.target != target || probe::start_time(target.pid) != Some(target.start_time) {
            return Err("undo_stale: app identity changed".into());
        }
        let foreground = unsafe { GetForegroundWindow() };
        if let SelectedField::Native(hwnd) = &record.field {
            let identity = record.native_identity.as_ref().ok_or("undo_stale: native identity unavailable")?;
            Self::check_text(identity, target).map_err(|_| "undo_stale: native identity expired")?;
            let current = self.native_undo_identity(*hwnd, target).map_err(|_| "undo_stale: native edit changed")?;
            if !unsafe { self.uia.CompareElements(identity, &current) }.is_ok_and(|v| v.as_bool()) {
                return Err("undo_stale: native edit identity changed".into());
            }
        }
        let method = self.selected_method(target, &record.field).map_err(|_| "undo_stale: edit is no longer verified")?;
        let current = method.value().map_err(|_| "undo_stale: edit cannot be verified")?;
        if current != record.after {
            return Err("undo_stale: field changed since the replacement".into());
        }
        method.select_all(current.encode_utf16().count()).map_err(|_| "undo_stale: selection cannot be verified")?;
        if method.value().map_err(|_| "undo_stale: edit cannot be verified")? != record.after
            || unsafe { GetForegroundWindow() } != foreground {
            return Err("undo_stale: field or foreground changed".into());
        }
        if let SelectedField::Uia(element) = &record.field {
            Self::check_text(element, target).map_err(|_| "undo_stale: edit is no longer verified")?;
        }
        if crate::persistent::shell_interrupt_pending() {
            return Err("input interrupted by shell stop".into());
        }
        method.replace(&record.before).map_err(|_| "undo_unavailable: restoring the field failed")?;
        if let SelectedField::Uia(element) = &record.field {
            Self::check_text(element, target).map_err(|_| "undo_stale: edit is no longer verified")?;
        }
        if method.value().map_err(|_| "undo_unavailable: restored field cannot be verified")? != record.before
            || unsafe { GetForegroundWindow() } != foreground {
            return Err("undo_unavailable: restored field readback failed".into());
        }
        self.undo = previous;
        Ok("ax-undo")
    }

    fn patterns(e: &IUIAutomationElement) -> Patterns {
        // SAFETY: pattern queries on a live element; failures mean "not supported".
        unsafe {
            Patterns {
                invoke: e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .is_ok(),
                toggle: e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .is_ok(),
                selection_item: e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .is_ok(),
                expand_collapse: e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .is_ok(),
                value: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .is_ok(),
                default_action: e
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.CurrentDefaultAction())
                    .is_ok_and(|a| !a.is_empty()),
            }
        }
    }
}

fn map_rects(e: &mut UiaElement, region: [f64; 4], frame: [u32; 2]) {
    let r = e.rect;
    e.rect = uia::frame_rect([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64], region, frame);
    for c in &mut e.children {
        map_rects(c, region, frame);
    }
}

impl Accessibility for WinAx {
    fn background_text(
        &mut self,
        target: TargetBinding,
        operation: BackgroundText<'_>,
    ) -> Option<Result<&'static str, String>> {
        match operation {
            BackgroundText::SelectAll => Some(self.select_all(target)),
            BackgroundText::Undo => Some(self.undo_replacement(target)),
            BackgroundText::Type(text) if self.selection.is_some() => Some(self.replace_selection(target, text)),
            // An element command has a separate table binding. Do not
            // silently apply an unverified selection to that other field.
            BackgroundText::ElementType if self.selection.is_some() => {
                self.selection = Some(SelectionState::Failed);
                Some(Err(
                    "replacement_unverified: selected field must be replaced by the next raw type command".into(),
                ))
            }
            _ => {
                self.selection = None;
                None
            }
        }
    }

    fn forget_background_undo(&mut self) {
        self.undo.clear();
    }

    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.store.clear();
        self.last.clear();
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("uia: the target app exited".into());
        }
        // Only the target's own top-level windows: no other process is read.
        // File Explorer's desktop and taskbars are left out (winlist::ax_windows).
        let windows = probe::windows();
        let classes: Vec<(isize, String)> = winlist::paint_order(&windows, target)
            .into_iter()
            .rev()
            .map(|(hwnd, _)| (hwnd, probe::class_name(probe::hwnd(hwnd))))
            .collect();
        let classes: Vec<(isize, &str)> = classes.iter().map(|(h, c)| (*h, c.as_str())).collect();
        for hwnd in winlist::ax_windows(&classes) {
            // A Store app is read from its CoreWindow: the frame around it
            // belongs to the frame host, and to_ax drops other processes' nodes.
            let (pid, root) = probe::owner_of(probe::hwnd(hwnd));
            if pid != target.pid {
                continue; // changed owner between the list and the read
            }
            // SAFETY: a window of the target, checked just above.
            let root = match unsafe { self.uia.ElementFromHandleBuildCache(probe::hwnd(root), &self.cache) } {
                Ok(r) => r,
                Err(_) => continue, // closed between the list and the read
            };
            let mut e = self.read(&root, false, 0)?;
            map_rects(&mut e, region, frame);
            self.last.push(e);
        }
        let start = probe::memo_start_time();
        Ok(self.last.iter().map(|e| uia::to_ax(e, &start)).collect())
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let start = probe::memo_start_time();
        let found = uia::locate(&self.last, element, &start, target)
            .ok_or("stale_target")?
            .clone();
        let live = self.store.get(found.handle).ok_or("stale_target")?.clone();
        let mut e = found;
        if probe::start_time(target.pid) != Some(target.start_time)
            || unsafe { live.CurrentProcessId() }.ok() != Some(target.pid as i32)
            || unsafe { live.CurrentIsPassword() }.map(|v| v.as_bool()).unwrap_or(true)
        {
            return Err("stale_target: element ownership or secure-field status changed".into());
        }
        e.patterns = Self::patterns(&live);
        // The current text, to append to (never read for a password field:
        // plan_act refuses those before anything is read or written).
        let current = if matches!(action, AxAction::Insert(_)) && !e.is_password {
            // SAFETY: ValuePattern on a live, non-password element of the target.
            unsafe {
                let p = live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok();
                if let Some(p) = &p
                    && p.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true)
                {
                    return Err("bad_command: the field is read-only".into());
                }
                p.and_then(|p| p.CurrentValue().ok()).map(|v| v.to_string())
            }
        } else {
            None
        };
        if crate::persistent::shell_interrupt_pending() {
            return Err("input interrupted by shell stop".into());
        }
        let act = uia::plan_act(&e, action, current.as_deref(), self.background)?;
        // SAFETY: pattern calls on a live element of the bound target.
        unsafe {
            match &act {
                UiaAct::Invoke => live
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|p| p.Invoke()),
                UiaAct::Toggle => live
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.Toggle()),
                UiaAct::Select => live
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .and_then(|p| p.Select()),
                UiaAct::Expand => live
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .and_then(|p| p.Expand()),
                UiaAct::DefaultAction => live
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.DoDefaultAction()),
                UiaAct::Focus => live.SetFocus(),
                UiaAct::SetValue(v) => live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.SetValue(&BSTR::from(v.as_str()))),
            }
        }
        .map_err(err("act"))?;
        if let UiaAct::SetValue(expected) = &act {
            if probe::start_time(target.pid) != Some(target.start_time)
                || unsafe { live.CurrentProcessId() }.ok() != Some(target.pid as i32)
                || unsafe { live.CurrentIsPassword() }.map(|v| v.as_bool()).unwrap_or(true)
            {
                return Err("replacement_unverified: element ownership or secure-field status changed".into());
            }
            let actual = unsafe {
                live.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.CurrentValue())
            }
            .map_err(err("value readback"))?
            .to_string();
            if actual != *expected {
                return Err("replacement_unverified: element value did not match".into());
            }
        }
        Ok(act.via())
    }
}
