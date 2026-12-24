//! Unified native GPU window surface adapters for all 6 native platforms:
//! - **macOS** (`AppKit` `NSView*` -> Metal)
//! - **iOS** (`UIKit` `UIView*` -> Metal)
//! - **Windows** (`Win32` `HWND` -> Direct3D 12 / Vulkan)
//! - **Linux** (`Wayland` `wl_surface*` + `wl_display*`, or `Xlib` `Window` + `Display*` -> Vulkan / GLES)
//! - **Android** (`ANativeWindow*` -> Vulkan / OpenGL ES)
//! - **HarmonyOS / OpenHarmony** (`XComponent` `OHNativeWindow*` -> Vulkan / OpenGL ES)
//!
//! Zero platform-SDK build dependencies are required: every constructor accepts the raw native
//! handle via `raw-window-handle 0.6` and mounts directly onto [`WgpuTerminalRenderer`].

use std::ffi::{c_int, c_ulong, c_void};

use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use super::registry::{acquire_scene, register_surface_backend, session_revision};
use super::scene::GpuScene;
use super::wgpu_renderer::WgpuTerminalRenderer;

/// Target native windowing platform for [`PlatformSurface`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlatformSurfaceKind {
    /// macOS AppKit `NSView` (`wgpu-metal`).
    MacOsAppKit,
    /// iOS UIKit `UIView` (`wgpu-metal`).
    IosUiKit,
    /// Windows Win32 `HWND` (`wgpu-dx12` / `wgpu-vulkan`).
    WindowsWin32,
    /// Linux Wayland `wl_surface` (`wgpu-vulkan` / `wgpu-gles`).
    LinuxWayland,
    /// Linux X11 Xlib `Window` (`wgpu-vulkan` / `wgpu-gles`).
    LinuxXlib,
    /// Android NDK `ANativeWindow` (`wgpu-vulkan` / `wgpu-gles`).
    AndroidNdk,
    /// HarmonyOS / OpenHarmony `XComponent` `OHNativeWindow` (`wgpu-vulkan` / `wgpu-gles`).
    HarmonyOsXComponent,
}

impl PlatformSurfaceKind {
    /// Canonical backend identifier registered in [`SurfaceRegistry`](super::registry::SurfaceRegistry).
    pub const fn backend_name(self) -> &'static str {
        match self {
            Self::MacOsAppKit => "wgpu-metal-nsview",
            Self::IosUiKit => "wgpu-metal-uiview",
            Self::WindowsWin32 => "wgpu-dx12-hwnd",
            Self::LinuxWayland => "wgpu-vulkan-wayland",
            Self::LinuxXlib => "wgpu-vulkan-xlib",
            Self::AndroidNdk => "wgpu-android-native-window",
            Self::HarmonyOsXComponent => "harmony-xcomponent-wgpu",
        }
    }

    /// Register this platform's backend identifier in the global [`SurfaceRegistry`](super::registry::SurfaceRegistry)
    /// so `<GhosttyTerminal renderer="auto">` automatically activates native GPU mode.
    pub fn register_backend(self) {
        register_surface_backend(self.backend_name());
    }
}

/// Unified hardware-accelerated native terminal surface wrapping [`WgpuTerminalRenderer`] across
/// macOS, iOS, Windows, Linux (Wayland/X11), Android, and HarmonyOS.
pub struct PlatformSurface {
    kind: PlatformSurfaceKind,
    renderer: WgpuTerminalRenderer,
    scale: f32,
    last_revision: u64,
}

impl PlatformSurface {
    /// Attach to a layer-backed macOS AppKit `NSView*`.
    ///
    /// # Safety
    /// `ns_view` must be a valid, non-null, layer-backed `NSView*` that outlives the returned surface.
    pub unsafe fn attach_macos_ns_view(
        ns_view: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer =
            unsafe { WgpuTerminalRenderer::from_macos_ns_view(ns_view, width_px, height_px)? };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::MacOsAppKit,
            renderer,
            scale,
        ))
    }

    /// Attach to an iOS UIKit `UIView*` backed by `CAMetalLayer`.
    ///
    /// # Safety
    /// `ui_view` must be a valid, non-null `UIView*` that outlives the returned surface.
    pub unsafe fn attach_ios_ui_view(
        ui_view: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer =
            unsafe { WgpuTerminalRenderer::from_ios_ui_view(ui_view, width_px, height_px)? };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::IosUiKit,
            renderer,
            scale,
        ))
    }

    /// Attach to a Windows Win32 `HWND` (with optional `HINSTANCE`).
    ///
    /// # Safety
    /// `hwnd` must be a valid non-zero Win32 `HWND` that outlives the returned surface.
    pub unsafe fn attach_windows_hwnd(
        hwnd: isize,
        hinstance: Option<isize>,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer = unsafe {
            WgpuTerminalRenderer::from_windows_hwnd(hwnd, hinstance, width_px, height_px)?
        };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::WindowsWin32,
            renderer,
            scale,
        ))
    }

    /// Attach to a Linux Wayland `wl_surface*` and `wl_display*`.
    ///
    /// # Safety
    /// Both `wl_surface` and `wl_display` must be valid, non-null Wayland pointers outliving the surface.
    pub unsafe fn attach_linux_wayland(
        wl_surface: *mut c_void,
        wl_display: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer = unsafe {
            WgpuTerminalRenderer::from_linux_wayland(wl_surface, wl_display, width_px, height_px)?
        };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::LinuxWayland,
            renderer,
            scale,
        ))
    }

    /// Attach to a Linux X11 Xlib `Window` and `Display*`.
    ///
    /// # Safety
    /// `window` must be a valid non-zero X11 `Window` ID on `display` outliving the surface.
    pub unsafe fn attach_linux_xlib(
        window: c_ulong,
        display: *mut c_void,
        screen: c_int,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer = unsafe {
            WgpuTerminalRenderer::from_linux_xlib(window, display, screen, width_px, height_px)?
        };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::LinuxXlib,
            renderer,
            scale,
        ))
    }

    /// Attach to an Android NDK `ANativeWindow*`.
    ///
    /// # Safety
    /// `a_native_window` must be a valid, non-null `ANativeWindow*` retained for the surface lifetime.
    pub unsafe fn attach_android_native_window(
        a_native_window: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer = unsafe {
            WgpuTerminalRenderer::from_android_native_window(a_native_window, width_px, height_px)?
        };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::AndroidNdk,
            renderer,
            scale,
        ))
    }

    /// Attach to a HarmonyOS / OpenHarmony `XComponent` `OHNativeWindow*`.
    ///
    /// # Safety
    /// `native_window` must be a valid, non-null `OHNativeWindow*` retained for the surface lifetime.
    pub unsafe fn attach_harmonyos_native_window(
        native_window: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer =
            unsafe { WgpuTerminalRenderer::from_ohos_window(native_window, width_px, height_px)? };
        Ok(Self::from_renderer(
            PlatformSurfaceKind::HarmonyOsXComponent,
            renderer,
            scale,
        ))
    }

    /// Attach using raw `raw-window-handle` handles directly.
    ///
    /// # Safety
    /// `window` and `display` must refer to valid live native handles outliving this surface.
    pub unsafe fn attach_raw_handles(
        kind: PlatformSurfaceKind,
        window: RawWindowHandle,
        display: RawDisplayHandle,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) -> Result<Self, String> {
        let renderer = unsafe {
            WgpuTerminalRenderer::from_raw_window_handle(
                window,
                display,
                width_px.max(1),
                height_px.max(1),
            )?
        };
        Ok(Self::from_renderer(kind, renderer, scale))
    }

    fn from_renderer(
        kind: PlatformSurfaceKind,
        renderer: WgpuTerminalRenderer,
        scale: f32,
    ) -> Self {
        Self {
            kind,
            renderer,
            scale: scale.clamp(0.5, 4.0),
            last_revision: 0,
        }
    }

    /// Platform surface kind attached to this instance.
    #[inline]
    pub fn kind(&self) -> PlatformSurfaceKind {
        self.kind
    }

    /// Active GPU adapter name (e.g. `"Apple M4"`, `"Maleoon 916"`, `"NVIDIA RTX 4090"`).
    #[inline]
    pub fn adapter_name(&self) -> &str {
        self.renderer.adapter_name()
    }

    /// Active `wgpu` backend identifier (e.g. `"wgpu-metal"`, `"wgpu-vulkan"`, `"wgpu-dx12"`, `"wgpu-gles"`).
    #[inline]
    pub fn backend_name(&self) -> &str {
        self.renderer.backend_name()
    }

    /// Resize the swapchain surface and update the display scale factor.
    pub fn resize(&mut self, width_px: u32, height_px: u32, scale: f32) {
        self.scale = scale.clamp(0.5, 4.0);
        self.renderer
            .resize_surface(width_px.max(1), height_px.max(1));
        self.last_revision = 0;
    }

    /// Install or clear a custom WGSL post-processing shader (accepts `"crt"`, `"none"`, or a WGSL
    /// `fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32>` snippet).
    pub fn set_post_process_wgsl(&mut self, wgsl: Option<&str>) -> Result<(), String> {
        self.renderer.set_post_process_wgsl(wgsl)?;
        self.last_revision = 0;
        Ok(())
    }

    /// Returns `true` when a custom WGSL post-process pass is currently active.
    #[inline]
    pub fn has_post_process(&self) -> bool {
        self.renderer.has_post_process()
    }

    /// Render the latest [`GpuScene`] published for `session_id` if its revision has advanced.
    pub fn render_session(&mut self, session_id: u64) -> Result<bool, String> {
        let rev = session_revision(session_id);
        if rev == 0 || rev == self.last_revision {
            return Ok(false);
        }
        let Some(scene) = acquire_scene(session_id) else {
            return Ok(false);
        };
        self.renderer.render_to_surface(&scene, self.scale)?;
        self.last_revision = rev;
        Ok(true)
    }

    /// Render an explicit [`GpuScene`] onto this surface, returning GPU draw call count.
    pub fn render_scene(&mut self, scene: &GpuScene) -> Result<u32, String> {
        let draws = self.renderer.render_to_surface(scene, self.scale)?;
        self.last_revision = scene.revision;
        Ok(draws)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_platform_kinds_have_distinct_backend_names() {
        let kinds = [
            PlatformSurfaceKind::MacOsAppKit,
            PlatformSurfaceKind::IosUiKit,
            PlatformSurfaceKind::WindowsWin32,
            PlatformSurfaceKind::LinuxWayland,
            PlatformSurfaceKind::LinuxXlib,
            PlatformSurfaceKind::AndroidNdk,
            PlatformSurfaceKind::HarmonyOsXComponent,
        ];
        let mut names = std::collections::HashSet::new();
        for kind in kinds {
            let name = kind.backend_name();
            assert!(!name.is_empty());
            assert!(names.insert(name), "duplicate backend name {name}");
        }
    }

    #[test]
    fn null_and_zero_window_handles_rejected_safely_on_all_platforms() {
        assert!(
            unsafe { PlatformSurface::attach_macos_ns_view(std::ptr::null_mut(), 800, 600, 2.0) }
                .is_err()
        );
        assert!(
            unsafe { PlatformSurface::attach_ios_ui_view(std::ptr::null_mut(), 800, 600, 2.0) }
                .is_err()
        );
        assert!(unsafe { PlatformSurface::attach_windows_hwnd(0, None, 800, 600, 1.0) }.is_err());
        assert!(
            unsafe {
                PlatformSurface::attach_linux_wayland(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    800,
                    600,
                    1.0,
                )
            }
            .is_err()
        );
        assert!(
            unsafe {
                PlatformSurface::attach_linux_xlib(0, std::ptr::null_mut(), 0, 800, 600, 1.0)
            }
            .is_err()
        );
        assert!(
            unsafe {
                PlatformSurface::attach_android_native_window(std::ptr::null_mut(), 800, 600, 2.0)
            }
            .is_err()
        );
        assert!(
            unsafe {
                PlatformSurface::attach_harmonyos_native_window(std::ptr::null_mut(), 800, 600, 2.0)
            }
            .is_err()
        );
    }
}
