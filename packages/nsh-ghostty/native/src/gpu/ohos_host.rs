//! Pure-Rust HarmonyOS `XComponent` GPU surface host built on
//! `nsh-platform-harmonyos`'s [`GpuSurfaceRenderer`] extension point.
//!
//! Registers `"nsh-ghostty.surface"` directly inside `nsh-ghostty`'s
//! `#[native_module("nsh-ghostty/native")]` entrypoint on `target_env = "ohos"`,
//! eliminating all C glue, ArkTS `BuilderNode` wrappers, `dlsym` shims, and
//! post-build project patching while preserving single-thread EGL / `wgpu-gles`
//! affinity and 120Hz `FrameRate` voting on HarmonyOS devices.

use std::ffi::c_void;
use std::sync::Once;
use std::time::Instant;

use nsh_platform_harmonyos::{
    GpuSurfaceHost, GpuSurfaceOptions, GpuSurfaceProperty, GpuSurfaceRenderer,
    register_gpu_surface_with_options,
};

use super::registry::{NATIVE_SURFACE_COMPONENT, acquire_scene, session_revision};
use super::surfaces::{PlatformSurface, PlatformSurfaceKind};

/// Register `"nsh-ghostty.surface"` as a pure-Rust HarmonyOS GPU `XComponent`
/// surface and advertise [`PlatformSurfaceKind::HarmonyOsXComponent`] in
/// [`SurfaceRegistry`](super::registry::SurfaceRegistry).
///
/// Idempotent across repeated `#[native_module]` invocations.
pub fn register_harmonyos_gpu_surface() {
    static REGISTER_ONCE: Once = Once::new();
    REGISTER_ONCE.call_once(|| {
        let options = GpuSurfaceOptions::new()
            .with_hit_test_passthrough(true)
            .with_clip(true)
            .with_preferred_frame_rate(0);
        match register_gpu_surface_with_options(
            NATIVE_SURFACE_COMPONENT,
            options,
            OhosGhosttySurface::new,
        ) {
            Ok(()) => {
                PlatformSurfaceKind::HarmonyOsXComponent.register_backend();
                log::info!(
                    "[NSH_GHOSTTY_OHOS_GPU] registered pure-Rust GPU surface '{}' ({})",
                    NATIVE_SURFACE_COMPONENT,
                    PlatformSurfaceKind::HarmonyOsXComponent.backend_name(),
                );
            }
            Err(err) => {
                log::error!(
                    "[NSH_GHOSTTY_OHOS_GPU] failed to register '{}': {err}",
                    NATIVE_SURFACE_COMPONENT,
                );
            }
        }
    });
}

struct OhosGhosttySurface {
    host: GpuSurfaceHost,
    surface: Option<PlatformSurface>,
    session_id: u64,
    last_rendered_rev: u64,
    post_process_wgsl: Option<String>,
    dirty_post_process: bool,
    force_redraw: bool,
    frames_presented: u64,
    total_gpu_ms: f64,
    max_gpu_ms: f64,
}

impl OhosGhosttySurface {
    fn new(host: GpuSurfaceHost) -> Self {
        Self {
            host,
            surface: None,
            session_id: 0,
            last_rendered_rev: 0,
            post_process_wgsl: None,
            dirty_post_process: false,
            force_redraw: true,
            frames_presented: 0,
            total_gpu_ms: 0.0,
            max_gpu_ms: 0.0,
        }
    }

    fn apply_post_process(&mut self) {
        if !self.dirty_post_process {
            return;
        }
        let Some(surf) = self.surface.as_mut() else {
            return;
        };
        self.dirty_post_process = false;
        let t0 = Instant::now();
        let wgsl = self.post_process_wgsl.as_deref();
        match surf.set_post_process_wgsl(wgsl) {
            Ok(()) => {
                self.force_redraw = true;
                log::info!(
                    "[NSH_GHOSTTY_OHOS_GPU] id={} set_post_process active={} len={} compileMs={:.2}",
                    self.host.surface_id(),
                    u8::from(wgsl.is_some()),
                    wgsl.map_or(0, str::len),
                    t0.elapsed().as_secs_f64() * 1000.0,
                );
            }
            Err(err) => {
                log::error!(
                    "[NSH_GHOSTTY_OHOS_GPU] id={} set_post_process failed: {err}",
                    self.host.surface_id(),
                );
            }
        }
    }
}

impl GpuSurfaceRenderer for OhosGhosttySurface {
    fn on_surface_created(
        &mut self,
        native_window: *mut c_void,
        width_px: u32,
        height_px: u32,
        scale: f32,
    ) {
        self.surface = None;
        let w = width_px.max(1);
        let h = height_px.max(1);
        let t0 = Instant::now();
        // SAFETY: `nsh-platform-harmonyos` retains a valid non-null `OHNativeWindow*`
        // for the entire duration until `on_surface_destroyed` returns on this thread.
        match unsafe { PlatformSurface::attach_harmonyos_native_window(native_window, w, h, scale) }
        {
            Ok(surf) => {
                log::info!(
                    "[NSH_GHOSTTY_OHOS_GPU] id={} created {} ({}) size={}x{} scale={:.2} initMs={:.2}",
                    self.host.surface_id(),
                    surf.backend_name(),
                    surf.adapter_name(),
                    w,
                    h,
                    scale,
                    t0.elapsed().as_secs_f64() * 1000.0,
                );
                self.surface = Some(surf);
                self.last_rendered_rev = 0;
                self.force_redraw = true;
                self.frames_presented = 0;
                self.total_gpu_ms = 0.0;
                self.max_gpu_ms = 0.0;
                if self.post_process_wgsl.is_some() {
                    self.dirty_post_process = true;
                    self.apply_post_process();
                }
            }
            Err(err) => {
                log::error!(
                    "[NSH_GHOSTTY_OHOS_GPU] id={} attach_harmonyos_native_window failed ({}x{}, scale={:.2}): {err}",
                    self.host.surface_id(),
                    w,
                    h,
                    scale,
                );
            }
        }
    }

    fn on_surface_resized(&mut self, width_px: u32, height_px: u32, scale: f32) {
        if let Some(surf) = self.surface.as_mut() {
            surf.resize(width_px.max(1), height_px.max(1), scale);
            self.last_rendered_rev = 0;
            self.force_redraw = true;
        }
    }

    fn on_props(&mut self, props: &[GpuSurfaceProperty]) {
        for prop in props {
            match prop.name.as_ref() {
                "sessionId" => {
                    let next_sid = prop.as_u64().unwrap_or(0);
                    if self.session_id != next_sid {
                        self.session_id = next_sid;
                        self.last_rendered_rev = 0;
                        self.force_redraw = true;
                    }
                }
                "postProcessShader" => {
                    let next_shader = prop
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
                        .map(ToOwned::to_owned);
                    if self.post_process_wgsl != next_shader {
                        self.post_process_wgsl = next_shader;
                        self.dirty_post_process = true;
                        self.force_redraw = true;
                    }
                }
                _ => {}
            }
        }
    }

    fn on_frame(&mut self, _timestamp_ns: u64) -> bool {
        self.apply_post_process();

        if self.surface.is_none() || self.session_id == 0 {
            return false;
        }
        let live_rev = session_revision(self.session_id);
        if live_rev == 0 {
            return false;
        }
        if !self.force_redraw && live_rev == self.last_rendered_rev {
            return false;
        }
        let Some(scene) = acquire_scene(self.session_id) else {
            return false;
        };

        let t0 = Instant::now();
        let result = self
            .surface
            .as_mut()
            .expect("surface checked non-none")
            .render_scene(&scene);
        let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;

        match result {
            Ok(draws) => {
                self.last_rendered_rev = live_rev;
                self.force_redraw = false;
                self.frames_presented += 1;
                self.total_gpu_ms += dt_ms;
                if dt_ms > self.max_gpu_ms {
                    self.max_gpu_ms = dt_ms;
                }
                if self.frames_presented == 1 || self.frames_presented.is_multiple_of(60) {
                    let avg_ms = self.total_gpu_ms / (self.frames_presented as f64);
                    log::info!(
                        "[NSH_GHOSTTY_OHOS_GPU] id={} frame={} draws={} gpuMs={:.3} avgMs={:.3} maxMs={:.3}",
                        self.host.surface_id(),
                        self.frames_presented,
                        draws,
                        dt_ms,
                        avg_ms,
                        self.max_gpu_ms,
                    );
                }
            }
            Err(err) => {
                self.force_redraw = false;
                log::error!(
                    "[NSH_GHOSTTY_OHOS_GPU] id={} render_scene failed sid={} rev={}: {err}",
                    self.host.surface_id(),
                    self.session_id,
                    live_rev,
                );
            }
        }

        // Event-driven: return `false` so idle terminals consume zero GPU/CPU
        // while `nsh-platform-harmonyos`'s StreamBurst automatically holds 120Hz
        // during continuous streaming / scrolling.
        false
    }

    fn on_surface_destroyed(&mut self) {
        if self.surface.take().is_some() {
            log::info!(
                "[NSH_GHOSTTY_OHOS_GPU] id={} destroyed cleanly after {} frames",
                self.host.surface_id(),
                self.frames_presented,
            );
        }
        self.last_rendered_rev = 0;
        self.force_redraw = true;
        self.dirty_post_process = self.post_process_wgsl.is_some();
    }
}
