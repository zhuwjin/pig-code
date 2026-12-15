use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::process::Command;
use std::ptr;

use super::parse::normalize_macos_role;
use super::{A11yNode, PermissionDiagnostics, PlatformAdapter, Rect, WindowAction, WindowInfo};

pub(super) struct MacosAdapter;

type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFBooleanRef = *const c_void;
type CFNumberRef = *const c_void;
type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const AX_ERROR_SUCCESS: i32 = 0;
const AX_VALUE_TYPE_CGPOINT: u32 = 1;
const AX_VALUE_TYPE_CGSIZE: u32 = 2;
const CF_NUMBER_SINT64_TYPE: isize = 4;
const CF_NUMBER_FLOAT64_TYPE: isize = 6;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFBooleanTrue: CFBooleanRef;
    static kCFBooleanFalse: CFBooleanRef;

    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;

    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> CFStringRef;
    fn CFStringGetLength(the_string: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;

    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> CFTypeRef;

    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CFBooleanRef) -> u8;

    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(
        number: CFNumberRef,
        the_type: isize,
        value_ptr: *mut c_void,
    ) -> u8;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> i32;
    fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> i32;
    fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: f32,
        y: f32,
        element: *mut AXUIElementRef,
    ) -> i32;
    fn AXValueGetValue(value: AXValueRef, the_type: u32, value_ptr: *mut c_void) -> u8;
    fn AXValueCreate(the_type: u32, value_ptr: *const c_void) -> AXValueRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> u8;
}

/// Owned CoreFoundation / AXUIElement reference that releases automatically on Drop.
struct CfRef(CFTypeRef);

impl CfRef {
    fn adopt(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

    fn retain(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(unsafe { CFRetain(ptr) }))
        }
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_string(s: &str) -> Option<CfRef> {
    let ptr = unsafe {
        CFStringCreateWithBytes(
            kCFAllocatorDefault,
            s.as_ptr(),
            s.len() as isize,
            CF_STRING_ENCODING_UTF8,
            0,
        )
    };
    CfRef::adopt(ptr)
}

fn cf_to_string(val: CFTypeRef) -> Option<String> {
    if val.is_null() {
        return None;
    }
    if unsafe { CFGetTypeID(val) != CFStringGetTypeID() } {
        return None;
    }
    let len = unsafe { CFStringGetLength(val) };
    let max_size = unsafe { CFStringGetMaximumSizeForEncoding(len, CF_STRING_ENCODING_UTF8) } + 1;
    if max_size <= 0 {
        return Some(String::new());
    }
    let mut buf = vec![0u8; max_size as usize];
    let ok = unsafe {
        CFStringGetCString(
            val,
            buf.as_mut_ptr().cast::<c_char>(),
            max_size,
            CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr().cast::<c_char>()) };
    Some(cstr.to_string_lossy().into_owned())
}

fn cf_to_bool(val: CFTypeRef) -> Option<bool> {
    if val.is_null() {
        return None;
    }
    let tid = unsafe { CFGetTypeID(val) };
    if tid == unsafe { CFBooleanGetTypeID() } {
        return Some(unsafe { CFBooleanGetValue(val) } != 0);
    }
    if tid == unsafe { CFNumberGetTypeID() } {
        let mut n: i64 = 0;
        if unsafe { CFNumberGetValue(val, CF_NUMBER_SINT64_TYPE, (&mut n as *mut i64).cast()) }
            != 0
        {
            return Some(n != 0);
        }
    }
    None
}

fn cf_to_value_string(val: CFTypeRef) -> Option<String> {
    if val.is_null() {
        return None;
    }
    if let Some(s) = cf_to_string(val) {
        return Some(s);
    }
    let tid = unsafe { CFGetTypeID(val) };
    if tid == unsafe { CFNumberGetTypeID() } {
        let mut i: i64 = 0;
        if unsafe { CFNumberGetValue(val, CF_NUMBER_SINT64_TYPE, (&mut i as *mut i64).cast()) }
            != 0
        {
            return Some(i.to_string());
        }
        let mut f: f64 = 0.0;
        if unsafe { CFNumberGetValue(val, CF_NUMBER_FLOAT64_TYPE, (&mut f as *mut f64).cast()) }
            != 0
        {
            return Some(format!("{f:.2}"));
        }
    }
    None
}

fn ax_copy_attr(el: AXUIElementRef, attr: &str) -> Option<CfRef> {
    let key = cf_string(attr)?;
    let mut out: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(el, key.as_ptr(), &mut out) };
    if err == AX_ERROR_SUCCESS {
        CfRef::adopt(out)
    } else {
        None
    }
}

fn ax_attr_string(el: AXUIElementRef, attr: &str) -> Option<String> {
    let val = ax_copy_attr(el, attr)?;
    cf_to_string(val.as_ptr())
}

fn ax_attr_bool(el: AXUIElementRef, attr: &str) -> Option<bool> {
    let val = ax_copy_attr(el, attr)?;
    cf_to_bool(val.as_ptr())
}

fn ax_attr_bounds(el: AXUIElementRef) -> Rect {
    let mut pos = CGPoint::default();
    let mut size = CGSize::default();
    if let Some(p) = ax_copy_attr(el, "AXPosition") {
        unsafe {
            AXValueGetValue(
                p.as_ptr(),
                AX_VALUE_TYPE_CGPOINT,
                (&mut pos as *mut CGPoint).cast(),
            );
        }
    }
    if let Some(s) = ax_copy_attr(el, "AXSize") {
        unsafe {
            AXValueGetValue(
                s.as_ptr(),
                AX_VALUE_TYPE_CGSIZE,
                (&mut size as *mut CGSize).cast(),
            );
        }
    }
    Rect {
        x: pos.x.round() as i32,
        y: pos.y.round() as i32,
        width: size.width.round().max(0.0) as i32,
        height: size.height.round().max(0.0) as i32,
    }
}

fn ax_children(el: AXUIElementRef) -> Vec<CfRef> {
    let arr = ax_copy_attr(el, "AXChildren").or_else(|| ax_copy_attr(el, "AXVisibleChildren"));
    let Some(arr) = arr else {
        return Vec::new();
    };
    if unsafe { CFGetTypeID(arr.as_ptr()) != CFArrayGetTypeID() } {
        return Vec::new();
    }
    let count = unsafe { CFArrayGetCount(arr.as_ptr()) }.clamp(0, 512);
    let ax_tid = unsafe { AXUIElementGetTypeID() };
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let ptr = unsafe { CFArrayGetValueAtIndex(arr.as_ptr(), i) };
        if !ptr.is_null() && unsafe { CFGetTypeID(ptr) == ax_tid } {
            if let Some(retained) = CfRef::retain(ptr) {
                out.push(retained);
            }
        }
    }
    out
}

fn ax_perform(el: AXUIElementRef, action: &str) -> bool {
    let Some(key) = cf_string(action) else {
        return false;
    };
    unsafe { AXUIElementPerformAction(el, key.as_ptr()) == AX_ERROR_SUCCESS }
}

fn ax_set_bool(el: AXUIElementRef, attr: &str, value: bool) -> bool {
    let Some(key) = cf_string(attr) else {
        return false;
    };
    let cf_val = unsafe { if value { kCFBooleanTrue } else { kCFBooleanFalse } };
    unsafe { AXUIElementSetAttributeValue(el, key.as_ptr(), cf_val) == AX_ERROR_SUCCESS }
}

fn ax_set_string(el: AXUIElementRef, attr: &str, value: &str) -> bool {
    let Some(key) = cf_string(attr) else {
        return false;
    };
    let Some(val) = cf_string(value) else {
        return false;
    };
    unsafe { AXUIElementSetAttributeValue(el, key.as_ptr(), val.as_ptr()) == AX_ERROR_SUCCESS }
}

fn resolve_ax_window(target: &WindowInfo) -> Result<CfRef, String> {
    if unsafe { AXIsProcessTrusted() } == 0 {
        return Err(
            "macOS Accessibility permission is required. Grant access in System Settings > Privacy & Security > Accessibility."
                .to_string(),
        );
    }
    let app_el = CfRef::adopt(unsafe { AXUIElementCreateApplication(target.pid as i32) })
        .ok_or_else(|| format!("Failed to create AXUIElement for pid {}", target.pid))?;
    let Some(wins_ref) = ax_copy_attr(app_el.as_ptr(), "AXWindows") else {
        return Err(format!(
            "Could not read AXWindows for `{}` (pid {})",
            target.app, target.pid
        ));
    };
    if unsafe { CFGetTypeID(wins_ref.as_ptr()) != CFArrayGetTypeID() } {
        return Err("AXWindows attribute is not an array".to_string());
    }
    let count = unsafe { CFArrayGetCount(wins_ref.as_ptr()) }.clamp(0, 128);
    let mut best: Option<(i64, CfRef)> = None;
    for i in 0..count {
        let ptr = unsafe { CFArrayGetValueAtIndex(wins_ref.as_ptr(), i) };
        let Some(win) = CfRef::retain(ptr) else {
            continue;
        };
        let title = ax_attr_string(win.as_ptr(), "AXTitle").unwrap_or_default();
        let bounds = ax_attr_bounds(win.as_ptr());
        let mut score: i64 = 0;
        if !target.title.is_empty() && title == target.title {
            score += 10_000;
        } else if !target.title.is_empty() && title.contains(&target.title) {
            score += 3_000;
        }
        let dist = (bounds.x - target.bounds.x).abs() as i64
            + (bounds.y - target.bounds.y).abs() as i64
            + (bounds.width - target.bounds.width).abs() as i64
            + (bounds.height - target.bounds.height).abs() as i64;
        score -= dist;
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, win));
        }
    }
    best.map(|(_, w)| w)
        .ok_or_else(|| format!("No AXWindow found for `{}` ({})", target.title, target.id))
}

fn descend_runtime_path(root: &CfRef, path: &[i32]) -> Option<CfRef> {
    let mut cur = CfRef::retain(root.as_ptr())?;
    for &idx in path {
        if idx < 0 {
            return None;
        }
        let children = ax_children(cur.as_ptr());
        cur = children.into_iter().nth(idx as usize)?;
    }
    Some(cur)
}

fn read_ax_node(
    el: AXUIElementRef,
    path: &mut Vec<i32>,
    depth: usize,
    max_depth: usize,
    remaining: &mut usize,
) -> Option<A11yNode> {
    if *remaining == 0 {
        return None;
    }
    *remaining -= 1;

    let raw_role = ax_attr_string(el, "AXRole").unwrap_or_default();
    let subrole = ax_attr_string(el, "AXSubrole");
    let (role, interactive) = normalize_macos_role(&raw_role, subrole.as_deref());

    let name = ax_attr_string(el, "AXTitle")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| ax_attr_string(el, "AXDescription").filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            if role == "text" || role == "heading" {
                ax_copy_attr(el, "AXValue").and_then(|v| cf_to_value_string(v.as_ptr()))
            } else {
                None
            }
        })
        .or_else(|| ax_attr_string(el, "AXHelp").filter(|s| !s.trim().is_empty()))
        .unwrap_or_default();

    let automation_id = ax_attr_string(el, "AXIdentifier").filter(|s| !s.is_empty());
    let enabled = ax_attr_bool(el, "AXEnabled").unwrap_or(true);
    let expanded = ax_attr_bool(el, "AXExpanded");
    let selected = ax_attr_bool(el, "AXSelected");
    let bounds = ax_attr_bounds(el);

    let (value, toggle_state) = if matches!(role, "checkbox" | "toggle_button" | "radio_button") {
        let checked = ax_copy_attr(el, "AXValue").and_then(|v| cf_to_bool(v.as_ptr()));
        let state = checked.map(|c| if c { "checked" } else { "unchecked" }.to_string());
        (None, state)
    } else if matches!(role, "edit" | "combobox" | "slider" | "spinner") {
        let val = ax_copy_attr(el, "AXValue")
            .and_then(|v| cf_to_value_string(v.as_ptr()))
            .filter(|s| !s.is_empty());
        (val, None)
    } else {
        (None, None)
    };

    let runtime_id = path.clone();
    let mut children = Vec::new();
    if depth < max_depth && *remaining > 0 {
        let kids = ax_children(el);
        for (idx, child) in kids.into_iter().enumerate() {
            if *remaining == 0 {
                break;
            }
            path.push(idx as i32);
            if let Some(child_node) =
                read_ax_node(child.as_ptr(), path, depth + 1, max_depth, remaining)
            {
                children.push(child_node);
            }
            path.pop();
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
        offscreen: bounds.width == 0 || bounds.height == 0,
        interactive,
        runtime_id,
        children,
    })
}

fn find_and_press_option(root: AXUIElementRef, needle: &str, depth: usize, budget: &mut usize) -> bool {
    if *budget == 0 || depth > 8 {
        return false;
    }
    *budget -= 1;

    let title = ax_attr_string(root, "AXTitle")
        .or_else(|| ax_attr_string(root, "AXDescription"))
        .or_else(|| ax_copy_attr(root, "AXValue").and_then(|v| cf_to_value_string(v.as_ptr())))
        .unwrap_or_default();
    let low = title.trim().to_ascii_lowercase();
    let raw_role = ax_attr_string(root, "AXRole").unwrap_or_default();
    if !low.is_empty()
        && (low == needle || low.contains(needle))
        && matches!(
            raw_role.as_str(),
            "AXMenuItem" | "AXRow" | "AXCell" | "AXTabButton" | "AXRadioButton" | "AXButton"
        )
    {
        if ax_perform(root, "AXPress") || ax_set_bool(root, "AXSelected", true) {
            return true;
        }
    }
    for child in ax_children(root) {
        if find_and_press_option(child.as_ptr(), needle, depth + 1, budget) {
            return true;
        }
    }
    false
}

impl MacosAdapter {
    fn find_window_info(&self, window_id: &str) -> Result<WindowInfo, String> {
        self.list_windows(None, None)?
            .into_iter()
            .find(|w| w.id == window_id)
            .ok_or_else(|| format!("Window `{window_id}` not found"))
    }
}

impl PlatformAdapter for MacosAdapter {
    fn check_permissions(&self) -> PermissionDiagnostics {
        let ax_trusted = unsafe { AXIsProcessTrusted() } != 0;
        let screen_ok = unsafe { CGPreflightScreenCaptureAccess() } != 0;
        let mut notes = Vec::new();
        if !ax_trusted {
            notes.push(
                "Accessibility permission not granted: enable Pig Code in System Settings > Privacy & Security > Accessibility for AXUIElement snapshots and input injection."
                    .to_string(),
            );
        }
        if !screen_ok {
            notes.push(
                "Screen Recording permission not granted: enable Pig Code in System Settings > Privacy & Security > Screen Recording for desktop screenshots."
                    .to_string(),
            );
        }
        if notes.is_empty() {
            notes.push(
                "macOS AXUIElement accessibility tree, Screen Recording, and input injection permissions are granted."
                    .to_string(),
            );
        }
        PermissionDiagnostics {
            os: "macos".to_string(),
            visual_capture: screen_ok,
            input_injection: ax_trusted,
            accessibility_tree: ax_trusted,
            notes,
        }
    }

    fn list_windows(
        &self,
        app_filter: Option<&str>,
        title_filter: Option<&str>,
    ) -> Result<Vec<WindowInfo>, String> {
        let raw = xcap::Window::all().map_err(|e| format!("Failed to list macOS windows: {e}"))?;
        let app_q = app_filter.map(|s| s.trim().to_ascii_lowercase());
        let title_q = title_filter.map(|s| s.trim().to_ascii_lowercase());
        let mut out = Vec::new();
        for win in raw {
            if win.is_minimized().unwrap_or(false) {
                continue;
            }
            let title = win.title().unwrap_or_default();
            let app = win.app_name().unwrap_or_default();
            let width = win.width().unwrap_or(0) as i32;
            let height = win.height().unwrap_or(0) as i32;
            if width < 32 || height < 24 || (title.trim().is_empty() && app.trim().is_empty()) {
                continue;
            }
            if let Some(q) = app_q.as_deref().filter(|s| !s.is_empty()) {
                if !app.to_ascii_lowercase().contains(q) {
                    continue;
                }
            }
            if let Some(q) = title_q.as_deref().filter(|s| !s.is_empty()) {
                if !title.to_ascii_lowercase().contains(q) {
                    continue;
                }
            }
            out.push(WindowInfo {
                id: win.id().unwrap_or(0).to_string(),
                title,
                app,
                pid: win.pid().unwrap_or(0),
                bounds: Rect {
                    x: win.x().unwrap_or(0),
                    y: win.y().unwrap_or(0),
                    width,
                    height,
                },
                focused: win.is_focused().unwrap_or(false),
            });
        }
        Ok(out)
    }

    fn foreground_window(&self) -> Result<Option<WindowInfo>, String> {
        Ok(self.list_windows(None, None)?.into_iter().find(|w| w.focused))
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<WindowInfo>, String> {
        Ok(self.list_windows(None, None)?.into_iter().find(|w| {
            x >= w.bounds.x
                && y >= w.bounds.y
                && x < w.bounds.x + w.bounds.width
                && y < w.bounds.y + w.bounds.height
        }))
    }

    fn focus_window(&self, window_id: &str) -> Result<WindowInfo, String> {
        let target = self.find_window_info(window_id)?;
        if !target.app.is_empty() {
            let _ = Command::new("osascript")
                .args([
                    "-e",
                    &format!(
                        "tell application \"{}\" to activate",
                        target.app.replace('"', "\\\"")
                    ),
                ])
                .status();
        }
        if let Ok(ax_win) = resolve_ax_window(&target) {
            let _ = ax_set_bool(ax_win.as_ptr(), "AXMinimized", false);
            let _ = ax_set_bool(ax_win.as_ptr(), "AXMain", true);
            let _ = ax_perform(ax_win.as_ptr(), "AXRaise");
        }
        Ok(target)
    }

    fn launch_app(&self, app: &str, args: &[String]) -> Result<Option<u32>, String> {
        let trimmed = app.trim();
        if trimmed.is_empty() {
            return Err("`app` cannot be empty".to_string());
        }
        if Path::new(trimmed).is_file() {
            let child = Command::new(trimmed)
                .args(args)
                .spawn()
                .map_err(|e| format!("Failed to spawn `{trimmed}`: {e}"))?;
            return Ok(Some(child.id()));
        }
        let mut cmd = Command::new("open");
        cmd.arg("-a").arg(trimmed);
        if !args.is_empty() {
            cmd.arg("--args").args(args);
        }
        let status = cmd
            .status()
            .map_err(|e| format!("Failed to run `open -a {trimmed}`: {e}"))?;
        if !status.success() {
            return Err(format!("`open -a {trimmed}` exited with {status}"));
        }
        Ok(None)
    }

    fn window_action(&self, window_id: &str, action: WindowAction) -> Result<String, String> {
        let target = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&target)?;
        match action {
            WindowAction::Minimize => {
                if ax_set_bool(ax_win.as_ptr(), "AXMinimized", true) {
                    Ok(format!("Minimized window {window_id}"))
                } else {
                    Err(format!("Failed to minimize macOS window {window_id}"))
                }
            }
            WindowAction::Restore => {
                let _ = ax_set_bool(ax_win.as_ptr(), "AXMinimized", false);
                let _ = ax_set_bool(ax_win.as_ptr(), "AXFullScreen", false);
                let _ = ax_perform(ax_win.as_ptr(), "AXRaise");
                Ok(format!("Restored window {window_id}"))
            }
            WindowAction::Maximize => {
                if let Some(zoom_btn) = ax_copy_attr(ax_win.as_ptr(), "AXZoomButton") {
                    if ax_perform(zoom_btn.as_ptr(), "AXPress") {
                        return Ok(format!("Maximized window {window_id}"));
                    }
                }
                if ax_set_bool(ax_win.as_ptr(), "AXFullScreen", true) {
                    return Ok(format!("Entered full screen on window {window_id}"));
                }
                Err(format!("Failed to maximize macOS window {window_id}"))
            }
            WindowAction::Close => {
                if let Some(close_btn) = ax_copy_attr(ax_win.as_ptr(), "AXCloseButton") {
                    if ax_perform(close_btn.as_ptr(), "AXPress") {
                        return Ok(format!("Closed window {window_id}"));
                    }
                }
                Err(format!("Failed to close macOS window {window_id}"))
            }
            WindowAction::Move { x, y } => {
                let pt = CGPoint {
                    x: x as f64,
                    y: y as f64,
                };
                let val = CfRef::adopt(unsafe {
                    AXValueCreate(AX_VALUE_TYPE_CGPOINT, (&pt as *const CGPoint).cast())
                })
                .ok_or_else(|| "Failed to allocate AXValue CGPoint".to_string())?;
                let key = cf_string("AXPosition").ok_or("CFString error")?;
                let err =
                    unsafe { AXUIElementSetAttributeValue(ax_win.as_ptr(), key.as_ptr(), val.as_ptr()) };
                if err == AX_ERROR_SUCCESS {
                    Ok(format!("Moved window {window_id} to ({x}, {y})"))
                } else {
                    Err(format!("Failed to move macOS window {window_id} (AXError {err})"))
                }
            }
            WindowAction::Resize { width, height } => {
                if width <= 0 || height <= 0 {
                    return Err("Window width and height must be positive".to_string());
                }
                let sz = CGSize {
                    width: width as f64,
                    height: height as f64,
                };
                let val = CfRef::adopt(unsafe {
                    AXValueCreate(AX_VALUE_TYPE_CGSIZE, (&sz as *const CGSize).cast())
                })
                .ok_or_else(|| "Failed to allocate AXValue CGSize".to_string())?;
                let key = cf_string("AXSize").ok_or("CFString error")?;
                let err =
                    unsafe { AXUIElementSetAttributeValue(ax_win.as_ptr(), key.as_ptr(), val.as_ptr()) };
                if err == AX_ERROR_SUCCESS {
                    Ok(format!("Resized window {window_id} to {width}x{height}"))
                } else {
                    Err(format!("Failed to resize macOS window {window_id} (AXError {err})"))
                }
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
        let info = match window_id {
            Some(id) => self.find_window_info(id)?,
            None => self
                .foreground_window()?
                .ok_or_else(|| "No active foreground window found".to_string())?,
        };
        let ax_win = resolve_ax_window(&info)?;
        let (root_el, mut start_path) = if let Some(rid) = root_runtime_id.filter(|r| !r.is_empty())
        {
            let sub = descend_runtime_path(&ax_win, rid)
                .ok_or_else(|| "Requested subtree root_ref no longer exists in window".to_string())?;
            (sub, rid.to_vec())
        } else {
            (ax_win, Vec::new())
        };
        let mut remaining = max_nodes.max(1);
        let node = read_ax_node(
            root_el.as_ptr(),
            &mut start_path,
            0,
            max_depth,
            &mut remaining,
        )
        .ok_or_else(|| "Failed to read macOS AXUIElement root".to_string())?;
        Ok((info, node))
    }

    fn invoke_element(&self, window_id: &str, runtime_id: &[i32]) -> Result<bool, String> {
        let info = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&info)?;
        let Some(el) = descend_runtime_path(&ax_win, runtime_id) else {
            return Ok(false);
        };
        for act in ["AXPress", "AXConfirm", "AXPick", "AXShowMenu"] {
            if ax_perform(el.as_ptr(), act) {
                return Ok(true);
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
        let info = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&info)?;
        let Some(el) = descend_runtime_path(&ax_win, runtime_id) else {
            return Ok(false);
        };
        Ok(ax_set_string(el.as_ptr(), "AXValue", text))
    }

    fn set_element_checked(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        checked: bool,
    ) -> Result<bool, String> {
        let info = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&info)?;
        let Some(el) = descend_runtime_path(&ax_win, runtime_id) else {
            return Ok(false);
        };
        let current = ax_copy_attr(el.as_ptr(), "AXValue").and_then(|v| cf_to_bool(v.as_ptr()));
        if current == Some(checked) {
            return Ok(true);
        }
        Ok(ax_perform(el.as_ptr(), "AXPress"))
    }

    fn set_element_expanded(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        expanded: bool,
    ) -> Result<bool, String> {
        let info = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&info)?;
        let Some(el) = descend_runtime_path(&ax_win, runtime_id) else {
            return Ok(false);
        };
        if ax_set_bool(el.as_ptr(), "AXExpanded", expanded) {
            return Ok(true);
        }
        if ax_attr_bool(el.as_ptr(), "AXExpanded") == Some(expanded) {
            return Ok(true);
        }
        Ok(ax_perform(el.as_ptr(), "AXPress"))
    }

    fn select_element_option(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        option: Option<&str>,
    ) -> Result<bool, String> {
        let info = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&info)?;
        let Some(el) = descend_runtime_path(&ax_win, runtime_id) else {
            return Ok(false);
        };
        let Some(opt_label) = option.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(
                ax_set_bool(el.as_ptr(), "AXSelected", true) || ax_perform(el.as_ptr(), "AXPress")
            );
        };
        let _ = ax_perform(el.as_ptr(), "AXPress") || ax_perform(el.as_ptr(), "AXShowMenu");
        std::thread::sleep(std::time::Duration::from_millis(80));
        let needle = opt_label.to_ascii_lowercase();
        let mut budget = 600;
        if find_and_press_option(el.as_ptr(), &needle, 0, &mut budget) {
            return Ok(true);
        }
        let mut win_budget = 800;
        Ok(find_and_press_option(
            ax_win.as_ptr(),
            &needle,
            0,
            &mut win_budget,
        ))
    }

    fn scroll_element_into_view(
        &self,
        window_id: &str,
        runtime_id: &[i32],
    ) -> Result<bool, String> {
        let info = self.find_window_info(window_id)?;
        let ax_win = resolve_ax_window(&info)?;
        let Some(el) = descend_runtime_path(&ax_win, runtime_id) else {
            return Ok(false);
        };
        Ok(ax_perform(el.as_ptr(), "AXScrollToVisible"))
    }

    fn background_click(
        &self,
        window_id: &str,
        screen_x: i32,
        screen_y: i32,
        button: crate::input::MouseButton,
        _count: u8,
    ) -> Result<bool, String> {
        if unsafe { AXIsProcessTrusted() } == 0 {
            return Ok(false);
        }
        let info = self.find_window_info(window_id)?;
        let Some(app_el) = CfRef::adopt(unsafe { AXUIElementCreateApplication(info.pid as i32) })
        else {
            return Ok(false);
        };
        let mut hit: AXUIElementRef = ptr::null();
        let err = unsafe {
            AXUIElementCopyElementAtPosition(
                app_el.as_ptr(),
                screen_x as f32,
                screen_y as f32,
                &mut hit,
            )
        };
        if err != AX_ERROR_SUCCESS {
            return Ok(false);
        }
        let Some(el) = CfRef::adopt(hit) else {
            return Ok(false);
        };
        let actions: &[&str] = match button {
            crate::input::MouseButton::Right => &["AXShowMenu", "AXPress"],
            _ => &["AXPress", "AXConfirm", "AXPick"],
        };
        for act in actions {
            if ax_perform(el.as_ptr(), act) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
