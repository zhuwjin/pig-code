use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, ExpandCollapseState_Collapsed, ExpandCollapseState_Expanded,
    ExpandCollapseState_PartiallyExpanded, IUIAutomation, IUIAutomationElement,
    IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationScrollItemPattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
    IUIAutomationTreeWalker, IUIAutomationValuePattern, ToggleState_Indeterminate, ToggleState_Off,
    ToggleState_On, TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_ExpandCollapsePatternId, UIA_HyperlinkControlTypeId,
    UIA_InvokePatternId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuBarControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_ScrollItemPatternId, UIA_SelectionItemPatternId,
    UIA_SliderControlTypeId, UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId,
    UIA_StatusBarControlTypeId, UIA_TabControlTypeId, UIA_TabItemControlTypeId,
    UIA_TableControlTypeId, UIA_TextControlTypeId, UIA_TogglePatternId, UIA_ToolBarControlTypeId,
    UIA_TreeControlTypeId, UIA_TreeItemControlTypeId, UIA_ValuePatternId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CWP_SKIPINVISIBLE, ChildWindowFromPointEx, EnumWindows, GA_ROOT, GW_OWNER,
    GetAncestor, GetForegroundWindow, GetWindow, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow,
    IsWindowVisible, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, WM_CLOSE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WindowFromPoint,
};
use windows::core::{BSTR, Interface, PWSTR};

use super::{A11yNode, PermissionDiagnostics, PlatformAdapter, Rect, WindowAction, WindowInfo};

pub(super) struct WindowsAdapter;

struct ComGuard(bool);
impl ComGuard {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn format_hwnd(hwnd: HWND) -> String {
    format!("0x{:08X}", hwnd.0 as usize)
}

fn parse_hwnd(raw: &str) -> Result<HWND, String> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let val = usize::from_str_radix(hex, 16)
        .or_else(|_| trimmed.parse::<usize>())
        .map_err(|_| format!("Invalid Windows window_id `{raw}`"))?;
    let hwnd = HWND(val as isize);
    if !unsafe { IsWindow(hwnd) }.as_bool() {
        return Err(format!("Window `{raw}` no longer exists"));
    }
    Ok(hwnd)
}

fn process_image_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        if !ok || len == 0 {
            return String::new();
        }
        let full = OsString::from_wide(&buf[..len as usize])
            .to_string_lossy()
            .into_owned();
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&full)
            .to_string()
    }
}

fn window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return String::new();
        }
        OsString::from_wide(&buf[..copied as usize])
            .to_string_lossy()
            .into_owned()
    }
}

fn window_info_from_hwnd(hwnd: HWND, foreground: HWND) -> Option<WindowInfo> {
    if hwnd.0 == 0 || !unsafe { IsWindow(hwnd) }.as_bool() {
        return None;
    }
    let title = window_title(hwnd);
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return None;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(WindowInfo {
        id: format_hwnd(hwnd),
        title,
        app: process_image_name(pid),
        pid,
        bounds: Rect {
            x: rect.left,
            y: rect.top,
            width,
            height,
        },
        focused: hwnd == foreground,
    })
}

fn control_type_role(control_type: i32) -> (&'static str, bool) {
    match control_type {
        x if x == UIA_ButtonControlTypeId.0 => ("button", true),
        x if x == UIA_EditControlTypeId.0 => ("edit", true),
        x if x == UIA_ComboBoxControlTypeId.0 => ("combobox", true),
        x if x == UIA_CheckBoxControlTypeId.0 => ("checkbox", true),
        x if x == UIA_RadioButtonControlTypeId.0 => ("radio_button", true),
        x if x == UIA_HyperlinkControlTypeId.0 => ("hyperlink", true),
        x if x == UIA_MenuItemControlTypeId.0 => ("menu_item", true),
        x if x == UIA_TabItemControlTypeId.0 => ("tab_item", true),
        x if x == UIA_ListItemControlTypeId.0 => ("list_item", true),
        x if x == UIA_TreeItemControlTypeId.0 => ("tree_item", true),
        x if x == UIA_SliderControlTypeId.0 => ("slider", true),
        x if x == UIA_SplitButtonControlTypeId.0 => ("split_button", true),
        x if x == UIA_SpinnerControlTypeId.0 => ("spinner", true),
        x if x == UIA_DataItemControlTypeId.0 => ("data_item", true),
        x if x == UIA_WindowControlTypeId.0 => ("window", false),
        x if x == UIA_DocumentControlTypeId.0 => ("document", false),
        x if x == UIA_MenuControlTypeId.0 => ("menu", false),
        x if x == UIA_MenuBarControlTypeId.0 => ("menu_bar", false),
        x if x == UIA_ToolBarControlTypeId.0 => ("toolbar", false),
        x if x == UIA_TabControlTypeId.0 => ("tab", false),
        x if x == UIA_ListControlTypeId.0 => ("list", false),
        x if x == UIA_TreeControlTypeId.0 => ("tree", false),
        x if x == UIA_TableControlTypeId.0 => ("table", false),
        x if x == UIA_TextControlTypeId.0 => ("text", false),
        x if x == UIA_StatusBarControlTypeId.0 => ("status_bar", false),
        _ => ("group", false),
    }
}

fn read_runtime_id(el: &IUIAutomationElement) -> Vec<i32> {
    unsafe {
        let Ok(sa_ptr) = el.GetRuntimeId() else {
            return Vec::new();
        };
        if sa_ptr.is_null() {
            return Vec::new();
        }
        let result = read_i32_safearray(sa_ptr);
        let _ = SafeArrayDestroy(sa_ptr);
        result
    }
}

unsafe fn read_i32_safearray(sa: *const SAFEARRAY) -> Vec<i32> {
    let Ok(lbound) = (unsafe { SafeArrayGetLBound(sa, 1) }) else {
        return Vec::new();
    };
    let Ok(ubound) = (unsafe { SafeArrayGetUBound(sa, 1) }) else {
        return Vec::new();
    };
    if ubound < lbound || ubound - lbound > 64 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((ubound - lbound + 1) as usize);
    for i in lbound..=ubound {
        let mut val: i32 = 0;
        if unsafe { SafeArrayGetElement(sa, &i, (&mut val as *mut i32).cast()) }.is_ok() {
            out.push(val);
        }
    }
    out
}

fn read_node(
    el: &IUIAutomationElement,
    walker: &IUIAutomationTreeWalker,
    depth: usize,
    max_depth: usize,
    remaining_nodes: &mut usize,
) -> Option<A11yNode> {
    if *remaining_nodes == 0 {
        return None;
    }
    *remaining_nodes -= 1;

    let control_type = unsafe { el.CurrentControlType() }.map(|c| c.0).unwrap_or(0);
    let (role, interactive) = control_type_role(control_type);
    let name = unsafe { el.CurrentName() }
        .map(|b| b.to_string())
        .unwrap_or_default();
    let automation_id = unsafe { el.CurrentAutomationId() }
        .ok()
        .map(|b| b.to_string())
        .filter(|s| !s.is_empty());
    let enabled = unsafe { el.CurrentIsEnabled() }
        .map(|b| b.as_bool())
        .unwrap_or(true);
    let offscreen = unsafe { el.CurrentIsOffscreen() }
        .map(|b| b.as_bool())
        .unwrap_or(false);
    let bounds = unsafe { el.CurrentBoundingRectangle() }
        .map(|r| Rect {
            x: r.left,
            y: r.top,
            width: (r.right - r.left).max(0),
            height: (r.bottom - r.top).max(0),
        })
        .unwrap_or_default();
    let runtime_id = read_runtime_id(el);

    let value = if matches!(role, "edit" | "combobox" | "slider" | "spinner" | "document") {
        unsafe { el.GetCurrentPattern(UIA_ValuePatternId) }
            .ok()
            .and_then(|pat| pat.cast::<IUIAutomationValuePattern>().ok())
            .and_then(|vp| unsafe { vp.CurrentValue() }.ok())
            .map(|b| b.to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let toggle_state = if matches!(role, "checkbox" | "button" | "toggle_button") {
        unsafe { el.GetCurrentPattern(UIA_TogglePatternId) }
            .ok()
            .and_then(|pat| pat.cast::<IUIAutomationTogglePattern>().ok())
            .and_then(|tp| unsafe { tp.CurrentToggleState() }.ok())
            .map(|state| {
                if state == ToggleState_On {
                    "checked".to_string()
                } else if state == ToggleState_Off {
                    "unchecked".to_string()
                } else if state == ToggleState_Indeterminate {
                    "indeterminate".to_string()
                } else {
                    "unknown".to_string()
                }
            })
    } else {
        None
    };

    let expanded = if matches!(
        role,
        "combobox" | "tree_item" | "menu_item" | "split_button" | "button"
    ) {
        unsafe { el.GetCurrentPattern(UIA_ExpandCollapsePatternId) }
            .ok()
            .and_then(|pat| pat.cast::<IUIAutomationExpandCollapsePattern>().ok())
            .and_then(|ec| unsafe { ec.CurrentExpandCollapseState() }.ok())
            .and_then(|st| {
                if st == ExpandCollapseState_Expanded || st == ExpandCollapseState_PartiallyExpanded {
                    Some(true)
                } else if st == ExpandCollapseState_Collapsed {
                    Some(false)
                } else {
                    None
                }
            })
    } else {
        None
    };

    let selected = if matches!(
        role,
        "tab_item" | "list_item" | "tree_item" | "radio_button" | "data_item"
    ) {
        unsafe { el.GetCurrentPattern(UIA_SelectionItemPatternId) }
            .ok()
            .and_then(|pat| pat.cast::<IUIAutomationSelectionItemPattern>().ok())
            .and_then(|sp| unsafe { sp.CurrentIsSelected() }.ok())
            .map(|b| b.as_bool())
    } else {
        None
    };

    let mut children = Vec::new();
    if depth < max_depth && *remaining_nodes > 0 {
        if let Ok(mut child) = unsafe { walker.GetFirstChildElement(el) } {
            loop {
                if *remaining_nodes == 0 {
                    break;
                }
                if let Some(child_node) =
                    read_node(&child, walker, depth + 1, max_depth, remaining_nodes)
                {
                    children.push(child_node);
                }
                match unsafe { walker.GetNextSiblingElement(&child) } {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }
    }

    Some(A11yNode {
        role: role.to_string(),
        name,
        automation_id,
        value,
        toggle_state,
        expanded,
        selected,
        bounds,
        enabled,
        offscreen,
        interactive,
        runtime_id,
        children,
    })
}

fn find_element_by_runtime_id(
    uia: &IUIAutomation,
    hwnd: HWND,
    target_runtime_id: &[i32],
) -> Result<Option<IUIAutomationElement>, String> {
    if target_runtime_id.is_empty() {
        return Ok(None);
    }
    let root = unsafe { uia.ElementFromHandle(hwnd) }
        .map_err(|e| format!("UIA ElementFromHandle failed: {e}"))?;
    if read_runtime_id(&root) == target_runtime_id {
        return Ok(Some(root));
    }
    let true_cond = unsafe { uia.CreateTrueCondition() }
        .map_err(|e| format!("UIA CreateTrueCondition failed: {e}"))?;
    let all = unsafe { root.FindAll(TreeScope_Descendants, &true_cond) }
        .map_err(|e| format!("UIA FindAll failed: {e}"))?;
    let len = unsafe { all.Length() }.unwrap_or(0).min(1500);
    for i in 0..len {
        if let Ok(el) = unsafe { all.GetElement(i) } {
            if read_runtime_id(&el) == target_runtime_id {
                return Ok(Some(el));
            }
        }
    }
    Ok(None)
}

impl PlatformAdapter for WindowsAdapter {
    fn check_permissions(&self) -> PermissionDiagnostics {
        PermissionDiagnostics {
            os: "windows".to_string(),
            visual_capture: true,
            input_injection: true,
            accessibility_tree: true,
            notes: vec![
                "Windows UI Automation (UIA), Win32 window control, and screen capture are available.".to_string(),
                "Elevated (Administrator) windows cannot be automated by a non-elevated Pig Code daemon due to Windows UIPI.".to_string(),
            ],
        }
    }

    fn list_windows(
        &self,
        app_filter: Option<&str>,
        title_filter: Option<&str>,
    ) -> Result<Vec<WindowInfo>, String> {
        struct Collector {
            foreground: HWND,
            windows: Vec<WindowInfo>,
        }
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = unsafe { &mut *(lparam.0 as *mut Collector) };
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
            if owner.0 != 0 {
                return BOOL(1);
            }
            if let Some(info) = window_info_from_hwnd(hwnd, state.foreground) {
                if !info.title.trim().is_empty() && info.bounds.width >= 32 && info.bounds.height >= 24 {
                    state.windows.push(info);
                }
            }
            BOOL(1)
        }

        let mut collector = Collector {
            foreground: unsafe { GetForegroundWindow() },
            windows: Vec::new(),
        };
        let _ = unsafe {
            EnumWindows(
                Some(enum_cb),
                LPARAM(&mut collector as *mut Collector as isize),
            )
        };

        let app_q = app_filter.map(|s| s.trim().to_ascii_lowercase());
        let title_q = title_filter.map(|s| s.trim().to_ascii_lowercase());
        collector.windows.retain(|w| {
            let app_ok = app_q
                .as_deref()
                .filter(|q| !q.is_empty())
                .is_none_or(|q| w.app.to_ascii_lowercase().contains(q));
            let title_ok = title_q
                .as_deref()
                .filter(|q| !q.is_empty())
                .is_none_or(|q| w.title.to_ascii_lowercase().contains(q));
            app_ok && title_ok
        });
        Ok(collector.windows)
    }

    fn foreground_window(&self) -> Result<Option<WindowInfo>, String> {
        let fg = unsafe { GetForegroundWindow() };
        Ok(window_info_from_hwnd(fg, fg))
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<WindowInfo>, String> {
        let raw = unsafe { WindowFromPoint(POINT { x, y }) };
        if raw.0 == 0 {
            return Ok(None);
        }
        let root = unsafe { GetAncestor(raw, GA_ROOT) };
        let target = if root.0 == 0 { raw } else { root };
        let fg = unsafe { GetForegroundWindow() };
        Ok(window_info_from_hwnd(target, fg))
    }

    fn focus_window(&self, window_id: &str) -> Result<WindowInfo, String> {
        let hwnd = parse_hwnd(window_id)?;
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }

            // Windows blocks background processes from calling SetForegroundWindow directly
            // (foreground lock). Temporarily attach input queues to the current foreground
            // thread and target thread, plus perform a transient TOPMOST -> NOTOPMOST Z-order
            // lift so the target window reliably rises above Pig Code without staying pinned.
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if fg.0 != 0 {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let target_tid = GetWindowThreadProcessId(hwnd, None);

            let attached_fg = fg_tid != 0
                && fg_tid != cur_tid
                && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let attached_target = target_tid != 0
                && target_tid != cur_tid
                && target_tid != fg_tid
                && AttachThreadInput(cur_tid, target_tid, true).as_bool();

            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = SetWindowPos(
                hwnd,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);

            if attached_target {
                let _ = AttachThreadInput(cur_tid, target_tid, false);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let fg = unsafe { GetForegroundWindow() };
        window_info_from_hwnd(hwnd, fg)
            .ok_or_else(|| format!("Failed to inspect focused window `{window_id}`"))
    }

    fn launch_app(&self, app: &str, args: &[String]) -> Result<Option<u32>, String> {
        let trimmed = app.trim();
        if trimmed.is_empty() {
            return Err("`app` cannot be empty".to_string());
        }
        // Try direct process spawn first so we get an exact PID whenever `app` is on PATH
        // or a direct executable path.
        if let Ok(child) = std::process::Command::new(trimmed).args(args).spawn() {
            return Ok(Some(child.id()));
        }
        // Fall back to Windows shell launch (`cmd /C start "" <app> <args...>`) for registered
        // App Paths, URI schemes, or `.lnk` / `.exe` aliases.
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", "", trimmed]).args(args);
        cmd.spawn()
            .map_err(|e| format!("Failed to launch Windows app `{trimmed}`: {e}"))?;
        Ok(None)
    }

    fn window_action(&self, window_id: &str, action: WindowAction) -> Result<String, String> {
        let hwnd = parse_hwnd(window_id)?;
        match action {
            WindowAction::Minimize => {
                let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                Ok(format!("Minimized window {window_id}"))
            }
            WindowAction::Maximize => {
                let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
                Ok(format!("Maximized window {window_id}"))
            }
            WindowAction::Restore => {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
                Ok(format!("Restored window {window_id}"))
            }
            WindowAction::Close => {
                unsafe { PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)) }
                    .map_err(|e| format!("Failed to close window {window_id}: {e}"))?;
                Ok(format!("Requested close on window {window_id}"))
            }
            WindowAction::Move { x, y } => {
                unsafe {
                    SetWindowPos(
                        hwnd,
                        HWND(0),
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                }
                .map_err(|e| format!("Failed to move window {window_id}: {e}"))?;
                Ok(format!("Moved window {window_id} to ({x}, {y})"))
            }
            WindowAction::Resize { width, height } => {
                if width <= 0 || height <= 0 {
                    return Err("Window width and height must be positive".to_string());
                }
                unsafe {
                    SetWindowPos(
                        hwnd,
                        HWND(0),
                        0,
                        0,
                        width,
                        height,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                }
                .map_err(|e| format!("Failed to resize window {window_id}: {e}"))?;
                Ok(format!("Resized window {window_id} to {width}x{height}"))
            }
        }
    }

    fn snapshot_window(
        &self,
        window_id: Option<&str>,
        root_runtime_id: Option<&[i32]>,
        max_depth: usize,
        max_nodes: usize,
    ) -> Result<(WindowInfo, A11yNode), String> {
        let _com = ComGuard::init();
        let fg = unsafe { GetForegroundWindow() };
        let hwnd = match window_id {
            Some(id) => parse_hwnd(id)?,
            None => {
                if fg.0 == 0 {
                    return Err("No active foreground window found".to_string());
                }
                fg
            }
        };
        let info = window_info_from_hwnd(hwnd, fg)
            .ok_or_else(|| "Target window is not visible or has zero bounds".to_string())?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("Failed to initialize Windows UI Automation: {e}"))?;
        let root_el = if let Some(rid) = root_runtime_id.filter(|r| !r.is_empty()) {
            find_element_by_runtime_id(&uia, hwnd, rid)?
                .ok_or_else(|| "Requested subtree root_ref no longer exists in window".to_string())?
        } else {
            unsafe { uia.ElementFromHandle(hwnd) }
                .map_err(|e| format!("UIA ElementFromHandle failed: {e}"))?
        };
        let walker = unsafe { uia.ControlViewWalker() }
            .map_err(|e| format!("UIA ControlViewWalker failed: {e}"))?;
        let mut remaining = max_nodes.max(1);
        let root_node = read_node(&root_el, &walker, 0, max_depth, &mut remaining)
            .ok_or_else(|| "Failed to read root accessibility element".to_string())?;
        Ok((info, root_node))
    }

    fn invoke_element(&self, window_id: &str, runtime_id: &[i32]) -> Result<bool, String> {
        let _com = ComGuard::init();
        let hwnd = parse_hwnd(window_id)?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("UIA init failed: {e}"))?;
        let Some(el) = find_element_by_runtime_id(&uia, hwnd, runtime_id)? else {
            return Ok(false);
        };
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_InvokePatternId) } {
            if let Ok(invoke) = pat.cast::<IUIAutomationInvokePattern>() {
                if unsafe { invoke.Invoke() }.is_ok() {
                    return Ok(true);
                }
            }
        }
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_TogglePatternId) } {
            if let Ok(toggle) = pat.cast::<IUIAutomationTogglePattern>() {
                if unsafe { toggle.Toggle() }.is_ok() {
                    return Ok(true);
                }
            }
        }
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_SelectionItemPatternId) } {
            if let Ok(select) = pat.cast::<IUIAutomationSelectionItemPattern>() {
                if unsafe { select.Select() }.is_ok() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn set_element_value(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        text: &str,
    ) -> Result<bool, String> {
        let _com = ComGuard::init();
        let hwnd = parse_hwnd(window_id)?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("UIA init failed: {e}"))?;
        let Some(el) = find_element_by_runtime_id(&uia, hwnd, runtime_id)? else {
            return Ok(false);
        };
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_ValuePatternId) } {
            if let Ok(vp) = pat.cast::<IUIAutomationValuePattern>() {
                let readonly = unsafe { vp.CurrentIsReadOnly() }
                    .map(|b| b.as_bool())
                    .unwrap_or(false);
                if !readonly {
                    let bstr = BSTR::from(text);
                    if unsafe { vp.SetValue(&bstr) }.is_ok() {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn set_element_checked(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        checked: bool,
    ) -> Result<bool, String> {
        let _com = ComGuard::init();
        let hwnd = parse_hwnd(window_id)?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("UIA init failed: {e}"))?;
        let Some(el) = find_element_by_runtime_id(&uia, hwnd, runtime_id)? else {
            return Ok(false);
        };
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_TogglePatternId) } {
            if let Ok(tp) = pat.cast::<IUIAutomationTogglePattern>() {
                let cur = unsafe { tp.CurrentToggleState() }.unwrap_or(ToggleState_Off);
                let is_on = cur == ToggleState_On;
                if is_on != checked {
                    unsafe { tp.Toggle() }
                        .map_err(|e| format!("UIA Toggle failed: {e}"))?;
                }
                return Ok(true);
            }
        }
        if checked {
            if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_SelectionItemPatternId) } {
                if let Ok(sp) = pat.cast::<IUIAutomationSelectionItemPattern>() {
                    if unsafe { sp.Select() }.is_ok() {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn set_element_expanded(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        expanded: bool,
    ) -> Result<bool, String> {
        let _com = ComGuard::init();
        let hwnd = parse_hwnd(window_id)?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("UIA init failed: {e}"))?;
        let Some(el) = find_element_by_runtime_id(&uia, hwnd, runtime_id)? else {
            return Ok(false);
        };
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_ExpandCollapsePatternId) } {
            if let Ok(ec) = pat.cast::<IUIAutomationExpandCollapsePattern>() {
                let res = if expanded {
                    unsafe { ec.Expand() }
                } else {
                    unsafe { ec.Collapse() }
                };
                if res.is_ok() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn select_element_option(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        option: Option<&str>,
    ) -> Result<bool, String> {
        let _com = ComGuard::init();
        let hwnd = parse_hwnd(window_id)?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("UIA init failed: {e}"))?;
        let Some(el) = find_element_by_runtime_id(&uia, hwnd, runtime_id)? else {
            return Ok(false);
        };
        let Some(opt_label) = option.map(str::trim).filter(|s| !s.is_empty()) else {
            if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_SelectionItemPatternId) } {
                if let Ok(sp) = pat.cast::<IUIAutomationSelectionItemPattern>() {
                    if unsafe { sp.Select() }.is_ok() {
                        return Ok(true);
                    }
                }
            }
            return Ok(false);
        };

        // Expand combobox/list if supported so its option items populate in UIA.
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_ExpandCollapsePatternId) } {
            if let Ok(ec) = pat.cast::<IUIAutomationExpandCollapsePattern>() {
                let _ = unsafe { ec.Expand() };
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        }

        let needle = opt_label.to_ascii_lowercase();
        let true_cond = unsafe { uia.CreateTrueCondition() }
            .map_err(|e| format!("UIA CreateTrueCondition failed: {e}"))?;
        // Search descendants of the control first, then fall back to the window (some Win32/Electron
        // combobox popups render as top-level children of the window rather than of the combobox).
        let scopes: Vec<IUIAutomationElement> = {
            let mut v = vec![el];
            if let Ok(win_root) = unsafe { uia.ElementFromHandle(hwnd) } {
                v.push(win_root);
            }
            v
        };
        for scope in scopes {
            let Ok(all) = (unsafe { scope.FindAll(TreeScope_Descendants, &true_cond) }) else {
                continue;
            };
            let len = unsafe { all.Length() }.unwrap_or(0).min(800);
            for i in 0..len {
                let Ok(cand) = (unsafe { all.GetElement(i) }) else {
                    continue;
                };
                let name = unsafe { cand.CurrentName() }
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let low = name.trim().to_ascii_lowercase();
                if low != needle && !low.contains(&needle) {
                    continue;
                }
                if let Ok(pat) = unsafe { cand.GetCurrentPattern(UIA_SelectionItemPatternId) } {
                    if let Ok(sp) = pat.cast::<IUIAutomationSelectionItemPattern>() {
                        if unsafe { sp.Select() }.is_ok() {
                            return Ok(true);
                        }
                    }
                }
                if let Ok(pat) = unsafe { cand.GetCurrentPattern(UIA_InvokePatternId) } {
                    if let Ok(inv) = pat.cast::<IUIAutomationInvokePattern>() {
                        if unsafe { inv.Invoke() }.is_ok() {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        Ok(false)
    }

    fn scroll_element_into_view(
        &self,
        window_id: &str,
        runtime_id: &[i32],
    ) -> Result<bool, String> {
        let _com = ComGuard::init();
        let hwnd = parse_hwnd(window_id)?;
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }
            .map_err(|e| format!("UIA init failed: {e}"))?;
        let Some(el) = find_element_by_runtime_id(&uia, hwnd, runtime_id)? else {
            return Ok(false);
        };
        if let Ok(pat) = unsafe { el.GetCurrentPattern(UIA_ScrollItemPatternId) } {
            if let Ok(sip) = pat.cast::<IUIAutomationScrollItemPattern>() {
                if unsafe { sip.ScrollIntoView() }.is_ok() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn background_click(
        &self,
        window_id: &str,
        screen_x: i32,
        screen_y: i32,
        button: crate::input::MouseButton,
        count: u8,
    ) -> Result<bool, String> {
        let root_hwnd = parse_hwnd(window_id)?;
        // Descend into any visible child HWND at the target point so child Win32 controls
        // receive the click at their own client coordinates.
        let mut target_hwnd = root_hwnd;
        let mut client_pt = POINT {
            x: screen_x,
            y: screen_y,
        };
        if !unsafe { ScreenToClient(target_hwnd, &mut client_pt) }.as_bool() {
            return Ok(false);
        }
        for _ in 0..8 {
            let child = unsafe { ChildWindowFromPointEx(target_hwnd, client_pt, CWP_SKIPINVISIBLE) };
            if child.0 == 0 || child == target_hwnd {
                break;
            }
            let mut next_pt = POINT {
                x: screen_x,
                y: screen_y,
            };
            if !unsafe { ScreenToClient(child, &mut next_pt) }.as_bool() {
                break;
            }
            target_hwnd = child;
            client_pt = next_pt;
        }

        let packed = (((client_pt.y as i16 as u16) as usize) << 16)
            | ((client_pt.x as i16 as u16) as usize);
        let lparam = LPARAM(packed as isize);
        let (down_msg, up_msg, dbl_msg, btn_flag) = match button {
            crate::input::MouseButton::Left => {
                (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, 0x0001usize)
            }
            crate::input::MouseButton::Right => {
                (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDBLCLK, 0x0002usize)
            }
            crate::input::MouseButton::Middle => (
                WM_MBUTTONDOWN,
                WM_MBUTTONUP,
                WM_MBUTTONDBLCLK,
                0x0010usize,
            ),
        };

        let clicks = count.clamp(1, 3);
        unsafe {
            let _ = PostMessageW(target_hwnd, WM_MOUSEMOVE, WPARAM(0), lparam);
            for i in 0..clicks {
                let msg = if i == 1 { dbl_msg } else { down_msg };
                PostMessageW(target_hwnd, msg, WPARAM(btn_flag), lparam)
                    .map_err(|e| format!("PostMessageW mouse down failed: {e}"))?;
                std::thread::sleep(std::time::Duration::from_millis(20));
                PostMessageW(target_hwnd, up_msg, WPARAM(0), lparam)
                    .map_err(|e| format!("PostMessageW mouse up failed: {e}"))?;
                if i + 1 < clicks {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        Ok(true)
    }
}
