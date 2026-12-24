//! Real `wgpu` GPU terminal renderer (Metal, Vulkan, Direct3D 12, OpenGL ES).
//!
//! Renders an entire [`GpuScene`] through a minimal multi-pass hardware GPU pipeline:
//! 1. **Pass 3a (`IMAGE_WGSL`)**: Kitty Graphics inline images in `BelowBackground` Z-layer.
//! 2. **Pass 1 (`QUAD_WGSL`)**: cell backgrounds, search & selection highlights, OSC 133 prompt
//!    gutter markers, all 5 underline styles (including analytic anti-aliased curly sine waves),
//!    overline/strikethrough, cursor, IME preedit box, and rounded scrollbar thumb pill.
//! 3. **Pass 3b (`IMAGE_WGSL`)**: Kitty Graphics inline images in `BelowText` Z-layer.
//! 4. **Pass 2 (`GLYPH_WGSL`)**: OpenType-shaped instanced glyphs sampled from the dual-channel
//!    [`GlyphAtlas`] (`R8Unorm` monochrome alpha + `Rgba8Unorm` full-color Color Emoji).
//! 5. **Pass 3c (`IMAGE_WGSL`)**: Kitty Graphics inline images in `AboveText` Z-layer.
//! 6. **Pass 4 (optional custom WGSL)**: fullscreen-triangle user post-processing shader (e.g.
//!    [`POST_PROCESS_CRT_WGSL`]), with zero overhead when disabled.
//!
//! Supports both headless offscreen RGBA rendering ([`WgpuTerminalRenderer::render_to_rgba`]) and
//! live windowed surfaces across all 6 native platforms: macOS (`NSView`), iOS (`UIView`),
//! Windows (`HWND`), Linux (`Wayland` / `Xlib`), Android (`ANativeWindow`), and HarmonyOS
//! (`OHNativeWindow`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{c_int, c_ulong, c_void};
use std::num::NonZeroIsize;
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, AppKitDisplayHandle, AppKitWindowHandle,
    DisplayHandle, OhosDisplayHandle, OhosNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
    UiKitDisplayHandle, UiKitWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
    Win32WindowHandle, WindowHandle, WindowsDisplayHandle, XlibDisplayHandle, XlibWindowHandle,
};

use super::atlas::{GlyphAtlas, GlyphKey};
use super::scene::{
    GLYPH_FLAG_BOLD, GLYPH_FLAG_FAINT, GLYPH_FLAG_ITALIC, GpuImageLayer, GpuScene, QuadInstance,
};
use super::shaders::{
    GLYPH_WGSL, IMAGE_WGSL, POST_PROCESS_CRT_WGSL, QUAD_WGSL, build_post_process_wgsl,
};
use super::shaper::TextShaper;

/// Bit 0 in [`GlyphInstance::flags`]: sample `t_color_atlas` untinted RGBA Color Emoji.
const GLYPH_INSTANCE_FLAG_COLOR: u32 = 1 << 0;

/// Maximum GPU Kitty Graphics textures retained in the LRU cache.
const MAX_CACHED_GPU_IMAGES: usize = 128;

/// Uniform block uploaded once per frame to the quad, glyph, and image pipelines.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ViewportUniform {
    /// `[logical_width, logical_height, scale, srgb_linearize_flag]`
    viewport: [f32; 4],
}

/// Uniform block uploaded to the optional Pass 4 post-process pipeline.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct PostUniform {
    /// `[phys_width, phys_height, elapsed_secs, target_is_srgb]`
    params: [f32; 4],
}

/// Packed 64-byte per-glyph GPU instance fed to Pass 2 (`GLYPH_WGSL`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct GlyphInstance {
    /// Destination logical bounds `[x, y, width, height]`.
    rect: [f32; 4],
    /// Atlas UV coordinates `[u0, v0, u1, v1]`.
    uv_rect: [f32; 4],
    /// Straight sRGB RGBA color `[r, g, b, a]`.
    color: [f32; 4],
    /// Bit 0 = color emoji (`Rgba8Unorm` untinted).
    flags: u32,
    /// Padding for 16-byte GPU vertex stride alignment.
    _pad: [u32; 3],
}

/// Packed 32-byte per-placement GPU instance fed to Pass 3 (`IMAGE_WGSL`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct ImageInstance {
    /// Destination logical bounds `[x, y, width, height]`.
    rect: [f32; 4],
    /// Normalized source crop UVs `[u0, v0, u1, v1]`.
    uv_rect: [f32; 4],
}

/// Telemetry returned by [`WgpuTerminalRenderer::render_to_offscreen`] (pure GPU render +
/// hardware sync with zero CPU readback overhead — matches real 120Hz swapchain cost).
#[derive(Clone, Debug)]
pub struct GpuRenderStats {
    /// Physical pixel width.
    pub width: u32,
    /// Physical pixel height.
    pub height: u32,
    /// Name of the active GPU adapter (e.g. `"Apple M2 Max"` or `"Maleoon 916"`).
    pub adapter_name: String,
    /// Active `wgpu` backend identifier (e.g. `"wgpu-metal"`, `"wgpu-vulkan"`, `"wgpu-gles"`).
    pub backend_name: String,
    /// Number of quad instances submitted in Pass 1.
    pub quad_count: usize,
    /// Number of glyph instances submitted in Pass 2.
    pub glyph_count: usize,
    /// Number of Kitty Graphics image placements submitted in Pass 3.
    pub image_count: usize,
    /// Total GPU draw calls issued for this frame (`<= 2` for text-only frames without post-process).
    pub draw_calls: u32,
    /// Wall-clock microseconds elapsed from scene prep through GPU fence completion.
    pub gpu_time_us: u64,
    /// `true` when instance buffers were re-uploaded, `false` when the scene cache was reused.
    pub uploaded_scene: bool,
}

/// Summary statistics returned by [`WgpuTerminalRenderer::benchmark_scenes`].
#[derive(Clone, Debug)]
pub struct GpuBenchmarkStats {
    /// Active GPU adapter name.
    pub adapter_name: String,
    /// Active `wgpu` backend identifier.
    pub backend_name: String,
    /// Number of measured GPU frames.
    pub frames: usize,
    /// Total wall-clock milliseconds for all measured frames.
    pub total_ms: f64,
    /// Effective sustained GPU frame rate (`frames / (total_ms / 1000)`).
    pub fps: f64,
    /// Mean GPU frame time in milliseconds.
    pub avg_ms: f64,
    /// Median (p50) GPU frame time in milliseconds.
    pub p50_ms: f64,
    /// 95th percentile (p95) GPU frame time in milliseconds.
    pub p95_ms: f64,
    /// Worst-case frame time in milliseconds.
    pub max_ms: f64,
    /// Draw calls issued per rendered frame (`<= 2` for text-only frames).
    pub draw_calls_per_frame: u32,
}

/// Output produced by [`WgpuTerminalRenderer::render_to_rgba`], including tightly-packed RGBA
/// readback pixels and GPU telemetry.
#[derive(Clone, Debug)]
pub struct RenderedGpuFrame {
    /// Physical pixel width.
    pub width: u32,
    /// Physical pixel height.
    pub height: u32,
    /// Tightly-packed `width * height * 4` RGBA8 pixel bytes (top-left origin).
    pub rgba: Vec<u8>,
    /// Name of the active GPU adapter (e.g. `"Apple M4 Max"`).
    pub adapter_name: String,
    /// Active `wgpu` backend identifier (e.g. `"wgpu-metal"`).
    pub backend_name: String,
    /// Number of quad instances submitted in Pass 1.
    pub quad_count: usize,
    /// Number of glyph instances submitted in Pass 2.
    pub glyph_count: usize,
    /// Number of Kitty Graphics image placements submitted in Pass 3.
    pub image_count: usize,
    /// Total GPU draw calls issued for this frame.
    pub draw_calls: u32,
    /// Wall-clock microseconds elapsed from scene upload through GPU readback completion.
    pub gpu_time_us: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UploadCacheKey {
    revision: u64,
    width_bits: u32,
    height_bits: u32,
    scale_bits: u32,
    linearize_srgb: bool,
    ligatures: bool,
    clear_color_bits: [u32; 4],
    color_hash: u64,
    quad_count: usize,
    run_count: usize,
    text_bytes: usize,
    image_count: usize,
    image_hash: u64,
}

struct OffscreenTarget {
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
}

struct IntermediateTarget {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

struct CachedGpuImage {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    last_used_frame: u64,
}

#[derive(Clone, Copy, Debug)]
struct PreparedImageDraw {
    layer: GpuImageLayer,
    key: (u32, u64),
    instance_index: u32,
}

struct CompiledPostProcess {
    shader: wgpu::ShaderModule,
    pipeline: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
}

struct Pipelines {
    format: wgpu::TextureFormat,
    quad: wgpu::RenderPipeline,
    glyph: wgpu::RenderPipeline,
    image: wgpu::RenderPipeline,
}

/// Hardware-accelerated `wgpu` terminal renderer with an integrated dual-channel [`GlyphAtlas`],
/// OpenType [`TextShaper`], Kitty Graphics texture cache, and optional custom WGSL post-processing.
pub struct WgpuTerminalRenderer {
    _instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_name: String,
    backend_name: String,

    surface: Option<wgpu::Surface<'static>>,
    surface_config: Option<wgpu::SurfaceConfiguration>,

    uniform_buf: wgpu::Buffer,
    quad_bgl: wgpu::BindGroupLayout,
    quad_bg: wgpu::BindGroup,
    glyph_bgl: wgpu::BindGroupLayout,
    glyph_bg: wgpu::BindGroup,
    image_bgl: wgpu::BindGroupLayout,
    atlas_sampler: wgpu::Sampler,
    atlas_texture: wgpu::Texture,
    atlas_generation: u64,
    color_atlas_texture: wgpu::Texture,
    color_atlas_generation: u64,

    quad_shader: wgpu::ShaderModule,
    glyph_shader: wgpu::ShaderModule,
    image_shader: wgpu::ShaderModule,
    pipelines: Pipelines,

    quad_buf: wgpu::Buffer,
    quad_cap: usize,
    glyph_buf: wgpu::Buffer,
    glyph_cap: usize,
    glyph_scratch: Vec<GlyphInstance>,

    image_buf: wgpu::Buffer,
    image_cap: usize,
    image_scratch: Vec<ImageInstance>,
    image_draws: Vec<PreparedImageDraw>,
    image_cache: HashMap<(u32, u64), CachedGpuImage>,
    frame_counter: u64,

    post_bgl: wgpu::BindGroupLayout,
    post_uniform_buf: wgpu::Buffer,
    post_process: Option<CompiledPostProcess>,
    last_scene_post_process: Option<String>,
    intermediate: Option<IntermediateTarget>,
    start_time: Instant,

    last_upload_key: Option<UploadCacheKey>,
    last_quad_count: usize,
    last_glyph_count: usize,
    last_image_count: usize,

    offscreen: Option<OffscreenTarget>,
    atlas: GlyphAtlas,
    shaper: TextShaper,
}

impl WgpuTerminalRenderer {
    /// Create a headless `wgpu` renderer targeting `Rgba8UnormSrgb` offscreen textures.
    pub fn new_headless() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY | wgpu::Backends::GL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        Self::init_with_instance(instance, None, 0, 0)
    }

    /// Create a windowed `wgpu` renderer bound to raw platform window & display handles.
    ///
    /// Supports macOS (`AppKitWindowHandle`), iOS (`UiKitWindowHandle`), Windows
    /// (`Win32WindowHandle`), Linux (`WaylandWindowHandle` / `XlibWindowHandle` / `XcbWindowHandle`),
    /// Android (`AndroidNdkWindowHandle`), and HarmonyOS (`OhosNdkWindowHandle`).
    ///
    /// # Safety
    /// `window` and `display` must refer to valid live native window/display handles that outlive
    /// the returned [`WgpuTerminalRenderer`].
    pub unsafe fn from_raw_window_handle(
        window: RawWindowHandle,
        display: RawDisplayHandle,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY | wgpu::Backends::GL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(display),
                    raw_window_handle: window,
                })
                .map_err(|e| format!("failed to create wgpu surface: {e}"))?
        };
        Self::init_with_instance(instance, Some(surface), width.max(1), height.max(1))
    }

    /// Safe ergonomic wrapper over [`Self::from_raw_window_handle`] using `raw-window-handle`
    /// lifetime-checked handles.
    ///
    /// Note: the caller must still drop the returned [`WgpuTerminalRenderer`] before destroying
    /// the underlying native window.
    pub fn from_window_handles(
        window: WindowHandle<'_>,
        display: DisplayHandle<'_>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        unsafe { Self::from_raw_window_handle(window.as_raw(), display.as_raw(), width, height) }
    }

    /// Create a windowed `wgpu` renderer bound to a layer-backed macOS AppKit `NSView*`.
    ///
    /// # Safety
    /// `ns_view` must be a valid non-null `NSView*` retained for the renderer's lifetime.
    pub unsafe fn from_macos_ns_view(
        ns_view: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let ptr = NonNull::new(ns_view)
            .ok_or_else(|| "from_macos_ns_view received null NSView pointer".to_string())?;
        let window = RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr));
        let display = RawDisplayHandle::AppKit(AppKitDisplayHandle::new());
        unsafe { Self::from_raw_window_handle(window, display, width, height) }
    }

    /// Create a windowed `wgpu` renderer bound to an iOS UIKit `UIView*` (`CAMetalLayer`).
    ///
    /// # Safety
    /// `ui_view` must be a valid non-null `UIView*` retained for the renderer's lifetime.
    pub unsafe fn from_ios_ui_view(
        ui_view: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let ptr = NonNull::new(ui_view)
            .ok_or_else(|| "from_ios_ui_view received null UIView pointer".to_string())?;
        let window = RawWindowHandle::UiKit(UiKitWindowHandle::new(ptr));
        let display = RawDisplayHandle::UiKit(UiKitDisplayHandle::new());
        unsafe { Self::from_raw_window_handle(window, display, width, height) }
    }

    /// Create a windowed `wgpu` renderer bound to a Windows Win32 `HWND` (and optional `HINSTANCE`).
    ///
    /// # Safety
    /// `hwnd` must be a valid non-zero Win32 `HWND` outliving the returned renderer.
    pub unsafe fn from_windows_hwnd(
        hwnd: isize,
        hinstance: Option<isize>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let hwnd_nz = NonZeroIsize::new(hwnd)
            .ok_or_else(|| "from_windows_hwnd received zero HWND".to_string())?;
        let mut wh = Win32WindowHandle::new(hwnd_nz);
        if let Some(hi) = hinstance.and_then(NonZeroIsize::new) {
            wh.hinstance = Some(hi);
        }
        let window = RawWindowHandle::Win32(wh);
        let display = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
        unsafe { Self::from_raw_window_handle(window, display, width, height) }
    }

    /// Create a windowed `wgpu` renderer bound to a Linux Wayland `wl_surface*` and `wl_display*`.
    ///
    /// # Safety
    /// Both `wl_surface` and `wl_display` must be valid non-null Wayland pointers outliving the renderer.
    pub unsafe fn from_linux_wayland(
        wl_surface: *mut c_void,
        wl_display: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let surf_ptr = NonNull::new(wl_surface)
            .ok_or_else(|| "from_linux_wayland received null wl_surface pointer".to_string())?;
        let disp_ptr = NonNull::new(wl_display)
            .ok_or_else(|| "from_linux_wayland received null wl_display pointer".to_string())?;
        let window = RawWindowHandle::Wayland(WaylandWindowHandle::new(surf_ptr));
        let display = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(disp_ptr));
        unsafe { Self::from_raw_window_handle(window, display, width, height) }
    }

    /// Create a windowed `wgpu` renderer bound to a Linux X11 Xlib `Window` and `Display*`.
    ///
    /// # Safety
    /// `window` must be a valid non-zero X11 `Window` ID on `display` outliving the renderer.
    pub unsafe fn from_linux_xlib(
        window: c_ulong,
        display: *mut c_void,
        screen: c_int,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        if window == 0 {
            return Err("from_linux_xlib received zero X11 Window ID".to_string());
        }
        let raw_window = RawWindowHandle::Xlib(XlibWindowHandle::new(window));
        let raw_display =
            RawDisplayHandle::Xlib(XlibDisplayHandle::new(NonNull::new(display), screen));
        unsafe { Self::from_raw_window_handle(raw_window, raw_display, width, height) }
    }

    /// Create a windowed `wgpu` renderer bound to an Android NDK `ANativeWindow*`.
    ///
    /// # Safety
    /// `a_native_window` must be a valid non-null `ANativeWindow*` retained for the renderer's lifetime.
    pub unsafe fn from_android_native_window(
        a_native_window: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let ptr = NonNull::new(a_native_window).ok_or_else(|| {
            "from_android_native_window received null ANativeWindow pointer".to_string()
        })?;
        let window = RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(ptr));
        let display = RawDisplayHandle::Android(AndroidDisplayHandle::new());
        unsafe { Self::from_raw_window_handle(window, display, width, height) }
    }

    /// Create a windowed `wgpu` renderer bound directly to a HarmonyOS / OpenHarmony
    /// `XComponent` `OHNativeWindow*` pointer using [`OhosNdkWindowHandle`].
    ///
    /// Configures low-latency presentation (`Mailbox` -> `FifoRelaxed` -> `Fifo`, max frame
    /// latency `1`) tuned for 120Hz LTPO displays.
    ///
    /// # Safety
    /// - `native_window` must be a valid, non-null `OHNativeWindow*` retained for the lifetime of
    ///   the returned [`WgpuTerminalRenderer`].
    pub unsafe fn from_ohos_window(
        native_window: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let ptr = NonNull::new(native_window)
            .ok_or_else(|| "from_ohos_window received null OHNativeWindow pointer".to_string())?;
        let window = RawWindowHandle::OhosNdk(OhosNdkWindowHandle::new(ptr));
        let display = RawDisplayHandle::Ohos(OhosDisplayHandle::new());
        unsafe { Self::from_raw_window_handle(window, display, width, height) }
    }

    fn init_with_instance(
        instance: wgpu::Instance,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface.as_ref(),
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("no compatible wgpu GPU adapter found: {e}"))?;

        let info = adapter.get_info();
        let backend_name = format_backend_name(info.backend);
        let adapter_name = info.name.clone();

        let required_limits =
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("nsh-ghostty wgpu device"),
            required_features: wgpu::Features::empty(),
            required_limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| format!("failed to open wgpu GPU device on {adapter_name}: {e}"))?;

        let (target_format, surface_config) = if let Some(ref surf) = surface {
            let caps = surf.get_capabilities(&adapter);
            // Prefer non-sRGB Unorm swapchain formats (`Bgra8Unorm` on Metal/DX12/Vulkan,
            // `Rgba8Unorm` on GLES/HarmonyOS/Android) so GPU hardware blends `swash` grayscale
            // glyph coverage in perceptual sRGB space — matching Apple CoreGraphics / Ghostty
            // `alpha-blending=native` and avoiding linear-light dark-on-light glyph washout.
            let format = if info.backend == wgpu::Backend::Gl {
                caps.formats
                    .iter()
                    .copied()
                    .find(|f| *f == wgpu::TextureFormat::Rgba8Unorm)
                    .or_else(|| caps.formats.iter().copied().find(|f| !f.is_srgb()))
                    .or_else(|| caps.formats.first().copied())
                    .unwrap_or(wgpu::TextureFormat::Rgba8Unorm)
            } else {
                caps.formats
                    .iter()
                    .copied()
                    .find(|f| *f == wgpu::TextureFormat::Bgra8Unorm)
                    .or_else(|| {
                        caps.formats
                            .iter()
                            .copied()
                            .find(|f| *f == wgpu::TextureFormat::Rgba8Unorm)
                    })
                    .or_else(|| caps.formats.iter().copied().find(|f| !f.is_srgb()))
                    .or_else(|| caps.formats.first().copied())
                    .unwrap_or(wgpu::TextureFormat::Bgra8Unorm)
            };
            let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                wgpu::PresentMode::Mailbox
            } else if caps.present_modes.contains(&wgpu::PresentMode::FifoRelaxed) {
                wgpu::PresentMode::FifoRelaxed
            } else if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
                wgpu::PresentMode::Fifo
            } else {
                caps.present_modes
                    .first()
                    .copied()
                    .unwrap_or(wgpu::PresentMode::Fifo)
            };
            let alpha_mode = caps
                .alpha_modes
                .iter()
                .copied()
                .find(|m| *m == wgpu::CompositeAlphaMode::Opaque)
                .or_else(|| caps.alpha_modes.first().copied())
                .unwrap_or(wgpu::CompositeAlphaMode::Auto);
            let cfg = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: width.max(1),
                height: height.max(1),
                present_mode,
                desired_maximum_frame_latency: 1,
                alpha_mode,
                view_formats: Vec::new(),
            };
            surf.configure(&device, &cfg);
            (format, Some(cfg))
        } else {
            (wgpu::TextureFormat::Rgba8Unorm, None)
        };

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nsh-ghostty viewport uniform"),
            size: std::mem::size_of::<ViewportUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let post_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nsh-ghostty post-process uniform"),
            size: std::mem::size_of::<PostUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let quad_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nsh-ghostty quad bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let quad_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nsh-ghostty quad bg"),
            layout: &quad_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let glyph_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nsh-ghostty dual-channel glyph bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
            ],
        });

        let image_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nsh-ghostty kitty image bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nsh-ghostty post-process bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let atlas = GlyphAtlas::with_system_fonts();
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nsh-ghostty atlas sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let atlas_texture = create_alpha_atlas_texture(&device, atlas.width(), atlas.height());
        let color_atlas_texture =
            create_color_atlas_texture(&device, atlas.color_width(), atlas.color_height());
        let glyph_bg = create_glyph_bind_group(
            &device,
            &glyph_bgl,
            &uniform_buf,
            &atlas_sampler,
            &atlas_texture,
            &color_atlas_texture,
        );
        let atlas_generation = atlas.generation();
        let color_atlas_generation = atlas.color_generation();

        let quad_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nsh-ghostty quad wgsl"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(QUAD_WGSL)),
        });
        let glyph_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nsh-ghostty glyph wgsl"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(GLYPH_WGSL)),
        });
        let image_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nsh-ghostty image wgsl"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(IMAGE_WGSL)),
        });

        let pipelines = build_pipelines(
            &device,
            target_format,
            &quad_bgl,
            &glyph_bgl,
            &image_bgl,
            &quad_shader,
            &glyph_shader,
            &image_shader,
        );

        let initial_quad_cap = 256usize;
        let initial_glyph_cap = 1024usize;
        let initial_image_cap = 32usize;
        let quad_buf = create_instance_buffer(
            &device,
            "nsh-ghostty quad instances",
            initial_quad_cap * std::mem::size_of::<QuadInstance>(),
        );
        let glyph_buf = create_instance_buffer(
            &device,
            "nsh-ghostty glyph instances",
            initial_glyph_cap * std::mem::size_of::<GlyphInstance>(),
        );
        let image_buf = create_instance_buffer(
            &device,
            "nsh-ghostty image instances",
            initial_image_cap * std::mem::size_of::<ImageInstance>(),
        );

        Ok(Self {
            _instance: instance,
            adapter,
            device,
            queue,
            adapter_name,
            backend_name,
            surface,
            surface_config,
            uniform_buf,
            quad_bgl,
            quad_bg,
            glyph_bgl,
            glyph_bg,
            image_bgl,
            atlas_sampler,
            atlas_texture,
            atlas_generation,
            color_atlas_texture,
            color_atlas_generation,
            quad_shader,
            glyph_shader,
            image_shader,
            pipelines,
            quad_buf,
            quad_cap: initial_quad_cap,
            glyph_buf,
            glyph_cap: initial_glyph_cap,
            glyph_scratch: Vec::with_capacity(initial_glyph_cap),
            image_buf,
            image_cap: initial_image_cap,
            image_scratch: Vec::with_capacity(initial_image_cap),
            image_draws: Vec::with_capacity(initial_image_cap),
            image_cache: HashMap::new(),
            frame_counter: 0,
            post_bgl,
            post_uniform_buf,
            post_process: None,
            last_scene_post_process: None,
            intermediate: None,
            start_time: Instant::now(),
            last_upload_key: None,
            last_quad_count: 0,
            last_glyph_count: 0,
            last_image_count: 0,
            offscreen: None,
            atlas,
            shaper: TextShaper::new(),
        })
    }

    /// Name of the active GPU adapter (e.g. `"Apple M4"`).
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Active backend name (e.g. `"wgpu-metal"`, `"wgpu-vulkan"`, `"wgpu-dx12"`, `"wgpu-gles"`).
    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    /// Returns `true` when a custom WGSL post-process shader pass is currently active.
    pub fn has_post_process(&self) -> bool {
        self.post_process.is_some()
    }

    /// Install or clear an optional custom WGSL post-processing shader pass.
    ///
    /// - Pass `None`, `Some("")`, or `Some("none")` to disable post-processing (zero extra pass
    ///   and zero intermediate allocation).
    /// - Pass `Some("crt")` to activate the built-in [`POST_PROCESS_CRT_WGSL`] scanlines & vignette
    ///   preset.
    /// - Pass any custom WGSL snippet defining:
    ///   `fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32>`
    ///
    /// Invalid WGSL is safely captured via `wgpu`'s validation error scope and returns `Err(...)`
    /// without panicking or disrupting the active renderer state.
    pub fn set_post_process_wgsl(&mut self, wgsl: Option<&str>) -> Result<(), String> {
        let Some(raw) = wgsl.map(str::trim).filter(|s| !s.is_empty()) else {
            self.post_process = None;
            self.last_upload_key = None;
            return Ok(());
        };
        if raw.eq_ignore_ascii_case("none") {
            self.post_process = None;
            self.last_upload_key = None;
            return Ok(());
        }

        let snippet = if raw.eq_ignore_ascii_case("crt") {
            POST_PROCESS_CRT_WGSL
        } else {
            if !raw.contains("post_process") {
                return Err(
                    "post-process WGSL must define `fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32>`"
                        .to_string(),
                );
            }
            raw
        };

        let full_wgsl = build_post_process_wgsl(snippet);
        let target_format = self
            .surface_config
            .as_ref()
            .map(|c| c.format)
            .unwrap_or(wgpu::TextureFormat::Rgba8Unorm);

        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("nsh-ghostty user post-process wgsl"),
                source: wgpu::ShaderSource::Wgsl(Cow::Owned(full_wgsl)),
            });
        let pipeline =
            build_post_process_pipeline(&self.device, target_format, &self.post_bgl, &shader);
        if let Some(err) = pollster::block_on(scope.pop()) {
            return Err(format!("invalid post-process WGSL shader: {err}"));
        }

        self.post_process = Some(CompiledPostProcess {
            shader,
            pipeline,
            target_format,
        });
        self.last_upload_key = None;
        Ok(())
    }

    /// Resize the attached windowed swapchain surface (no-op if headless).
    pub fn resize_surface(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if let (Some(surface), Some(cfg)) = (&self.surface, &mut self.surface_config)
            && (cfg.width != w || cfg.height != h)
        {
            cfg.width = w;
            cfg.height = h;
            surface.configure(&self.device, cfg);
        }
    }

    /// Render `scene` into an offscreen `Rgba8UnormSrgb` GPU texture, read back tightly-packed
    /// RGBA8 pixels, and return frame telemetry.
    pub fn render_to_rgba(
        &mut self,
        scene: &GpuScene,
        scale: f32,
    ) -> Result<RenderedGpuFrame, String> {
        let started = Instant::now();
        let scale = scale.clamp(0.5, 4.0);
        let logical_w = scene.width.max(1.0);
        let logical_h = scene.height.max(1.0);
        let phys_w = (logical_w * scale).round().max(1.0) as u32;
        let phys_h = (logical_h * scale).round().max(1.0) as u32;

        self.sync_scene_post_process(scene);
        let target_format = wgpu::TextureFormat::Rgba8Unorm;
        self.ensure_pipelines(target_format);
        self.ensure_offscreen(phys_w, phys_h);

        let (quad_count, glyph_count, image_count, _uploaded) =
            self.prepare_scene_buffers(scene, scale, false);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("nsh-ghostty offscreen encoder"),
            });

        let draw_calls = if self.post_process.is_some() {
            self.ensure_post_process_format(target_format);
            self.ensure_intermediate(phys_w, phys_h);
            let mut draws = {
                let inter = self.intermediate.as_ref().expect("intermediate ready");
                self.encode_render_pass(
                    &mut encoder,
                    &inter.view,
                    scene.clear_color,
                    false,
                    quad_count,
                    glyph_count,
                )
            };
            let target = self.offscreen.as_ref().expect("offscreen initialized");
            draws +=
                self.encode_post_process_pass(&mut encoder, &target.view, phys_w, phys_h, false);
            draws
        } else {
            let target = self.offscreen.as_ref().expect("offscreen initialized");
            self.encode_render_pass(
                &mut encoder,
                &target.view,
                scene.clear_color,
                false,
                quad_count,
                glyph_count,
            )
        };

        let target = self.offscreen.as_ref().expect("offscreen initialized");
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &target.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(target.padded_bytes_per_row),
                    rows_per_image: Some(target.height),
                },
            },
            wgpu::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit([encoder.finish()]);

        let slice = target.readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv()
            .map_err(|e| format!("GPU readback channel closed: {e}"))?
            .map_err(|e| format!("GPU readback buffer map failed: {e}"))?;

        let mapped = slice.get_mapped_range();
        let unpadded_row = (target.width as usize) * 4;
        let padded_row = target.padded_bytes_per_row as usize;
        let mut rgba = Vec::with_capacity(unpadded_row * (target.height as usize));
        for row in 0..(target.height as usize) {
            let start = row * padded_row;
            rgba.extend_from_slice(&mapped[start..start + unpadded_row]);
        }
        drop(mapped);
        target.readback.unmap();

        let gpu_time_us = started.elapsed().as_micros() as u64;

        Ok(RenderedGpuFrame {
            width: target.width,
            height: target.height,
            rgba,
            adapter_name: self.adapter_name.clone(),
            backend_name: self.backend_name.clone(),
            quad_count,
            glyph_count,
            image_count,
            draw_calls,
            gpu_time_us,
        })
    }

    /// Render `scene` into an offscreen `Rgba8UnormSrgb` GPU texture and wait for hardware GPU
    /// completion **without** copying pixels back to CPU memory.
    ///
    /// Measures true GPU hardware rendering cost for 120Hz frame budget verification on Apple
    /// Metal, Vulkan, DX12, and HarmonyOS Maleoon GLES 3.2.
    pub fn render_to_offscreen(
        &mut self,
        scene: &GpuScene,
        scale: f32,
    ) -> Result<GpuRenderStats, String> {
        let started = Instant::now();
        let scale = scale.clamp(0.5, 4.0);
        let logical_w = scene.width.max(1.0);
        let logical_h = scene.height.max(1.0);
        let phys_w = (logical_w * scale).round().max(1.0) as u32;
        let phys_h = (logical_h * scale).round().max(1.0) as u32;

        self.sync_scene_post_process(scene);
        let target_format = wgpu::TextureFormat::Rgba8Unorm;
        self.ensure_pipelines(target_format);
        self.ensure_offscreen(phys_w, phys_h);

        let (quad_count, glyph_count, image_count, uploaded_scene) =
            self.prepare_scene_buffers(scene, scale, false);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("nsh-ghostty offscreen gpu pass"),
            });
        let draw_calls = if self.post_process.is_some() {
            self.ensure_post_process_format(target_format);
            self.ensure_intermediate(phys_w, phys_h);
            let mut draws = {
                let inter = self.intermediate.as_ref().expect("intermediate ready");
                self.encode_render_pass(
                    &mut encoder,
                    &inter.view,
                    scene.clear_color,
                    false,
                    quad_count,
                    glyph_count,
                )
            };
            let target = self.offscreen.as_ref().expect("offscreen initialized");
            draws +=
                self.encode_post_process_pass(&mut encoder, &target.view, phys_w, phys_h, false);
            draws
        } else {
            let target = self.offscreen.as_ref().expect("offscreen initialized");
            self.encode_render_pass(
                &mut encoder,
                &target.view,
                scene.clear_color,
                false,
                quad_count,
                glyph_count,
            )
        };
        self.queue.submit([encoder.finish()]);
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());

        let gpu_time_us = started.elapsed().as_micros() as u64;
        let target = self.offscreen.as_ref().expect("offscreen initialized");
        Ok(GpuRenderStats {
            width: target.width,
            height: target.height,
            adapter_name: self.adapter_name.clone(),
            backend_name: self.backend_name.clone(),
            quad_count,
            glyph_count,
            image_count,
            draw_calls,
            gpu_time_us,
            uploaded_scene,
        })
    }

    /// Warm the glyph atlas on `scenes[0]` and benchmark rendering every scene in `scenes` via
    /// [`Self::render_to_offscreen`], returning 120Hz frame-pacing percentiles (`avg`, `p50`, `p95`,
    /// `max`, and sustained hardware `fps`).
    pub fn benchmark_scenes(
        &mut self,
        scenes: &[GpuScene],
        scale: f32,
    ) -> Result<GpuBenchmarkStats, String> {
        if scenes.is_empty() {
            return Err("benchmark_scenes requires at least one GpuScene".to_string());
        }
        let _ = self.render_to_offscreen(&scenes[0], scale)?;

        let mut samples_ms = Vec::with_capacity(scenes.len());
        let mut draw_calls = 0u32;
        let wall_start = Instant::now();
        for scene in scenes {
            let stats = self.render_to_offscreen(scene, scale)?;
            samples_ms.push((stats.gpu_time_us as f64) / 1000.0);
            draw_calls = stats.draw_calls;
        }
        let total_ms = wall_start.elapsed().as_secs_f64() * 1000.0;
        samples_ms.sort_by(|a, b| a.total_cmp(b));
        let avg_ms = samples_ms.iter().sum::<f64>() / (samples_ms.len() as f64);
        let pct = |p: f64| -> f64 {
            let idx = (((p / 100.0) * (samples_ms.len() as f64)).ceil() as usize)
                .saturating_sub(1)
                .min(samples_ms.len() - 1);
            samples_ms[idx]
        };
        let fps = if total_ms > 0.0 {
            (scenes.len() as f64) / (total_ms / 1000.0)
        } else {
            0.0
        };
        Ok(GpuBenchmarkStats {
            adapter_name: self.adapter_name.clone(),
            backend_name: self.backend_name.clone(),
            frames: scenes.len(),
            total_ms,
            fps,
            avg_ms,
            p50_ms: pct(50.0),
            p95_ms: pct(95.0),
            max_ms: *samples_ms.last().unwrap_or(&0.0),
            draw_calls_per_frame: draw_calls,
        })
    }

    /// Render `scene` directly to the attached windowed [`wgpu::Surface`] and present it.
    ///
    /// Returns the number of GPU draw calls issued.
    pub fn render_to_surface(&mut self, scene: &GpuScene, scale: f32) -> Result<u32, String> {
        let scale = scale.clamp(0.5, 4.0);
        let (format, surf_w, surf_h) = {
            let cfg = self
                .surface_config
                .as_ref()
                .ok_or_else(|| "WgpuTerminalRenderer has no attached window surface".to_string())?;
            (cfg.format, cfg.width.max(1), cfg.height.max(1))
        };

        self.sync_scene_post_process(scene);
        let use_post = self.post_process.is_some();
        let main_format = if use_post {
            wgpu::TextureFormat::Rgba8Unorm
        } else {
            format
        };
        self.ensure_pipelines(main_format);
        let main_is_srgb = main_format.is_srgb();
        let (quad_count, glyph_count, _image_count, _uploaded) =
            self.prepare_scene_buffers(scene, scale, main_is_srgb);

        if use_post {
            self.ensure_post_process_format(format);
            self.ensure_intermediate(surf_w, surf_h);
        }

        let surface = self
            .surface
            .as_ref()
            .ok_or_else(|| "missing wgpu surface".to_string())?;

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                if let Some(cfg) = &self.surface_config {
                    surface.configure(&self.device, cfg);
                }
                match surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(tex)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
                    other => {
                        return Err(format!(
                            "wgpu surface unavailable after reconfigure: {other:?}"
                        ));
                    }
                }
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                return Ok(0);
            }
            other => {
                return Err(format!("wgpu surface acquire error: {other:?}"));
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("nsh-ghostty surface encoder"),
            });
        let draw_calls = if use_post {
            let mut draws = {
                let inter = self.intermediate.as_ref().expect("intermediate ready");
                self.encode_render_pass(
                    &mut encoder,
                    &inter.view,
                    scene.clear_color,
                    false,
                    quad_count,
                    glyph_count,
                )
            };
            draws += self.encode_post_process_pass(
                &mut encoder,
                &view,
                surf_w,
                surf_h,
                format.is_srgb(),
            );
            draws
        } else {
            self.encode_render_pass(
                &mut encoder,
                &view,
                scene.clear_color,
                format.is_srgb(),
                quad_count,
                glyph_count,
            )
        };
        self.queue.submit([encoder.finish()]);
        frame.present();
        Ok(draw_calls)
    }

    fn sync_scene_post_process(&mut self, scene: &GpuScene) {
        let next = scene
            .post_process_wgsl
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if next != self.last_scene_post_process.as_deref() {
            self.last_scene_post_process = next.map(str::to_owned);
            if let Err(err) = self.set_post_process_wgsl(next) {
                eprintln!("[nsh-ghostty/gpu] scene post_process_wgsl ignored: {err}");
            }
        }
    }

    fn ensure_pipelines(&mut self, format: wgpu::TextureFormat) {
        if self.pipelines.format != format {
            self.pipelines = build_pipelines(
                &self.device,
                format,
                &self.quad_bgl,
                &self.glyph_bgl,
                &self.image_bgl,
                &self.quad_shader,
                &self.glyph_shader,
                &self.image_shader,
            );
        }
    }

    fn ensure_post_process_format(&mut self, format: wgpu::TextureFormat) {
        if let Some(pp) = &mut self.post_process
            && pp.target_format != format
        {
            pp.pipeline =
                build_post_process_pipeline(&self.device, format, &self.post_bgl, &pp.shader);
            pp.target_format = format;
        }
    }

    fn ensure_intermediate(&mut self, width: u32, height: u32) {
        let needs_recreate = match &self.intermediate {
            Some(t) => t.width != width || t.height != height,
            None => true,
        };
        if !needs_recreate {
            return;
        }

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nsh-ghostty post-process intermediate"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nsh-ghostty post-process bg"),
            layout: &self.post_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.post_uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.atlas_sampler),
                },
            ],
        });
        self.intermediate = Some(IntermediateTarget {
            width,
            height,
            _texture: texture,
            view,
            bind_group,
        });
    }

    fn ensure_offscreen(&mut self, width: u32, height: u32) {
        let needs_recreate = match &self.offscreen {
            Some(t) => t.width != width || t.height != height,
            None => true,
        };
        if !needs_recreate {
            return;
        }
        let unpadded = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded.div_ceil(align) * align;

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nsh-ghostty offscreen rgba"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nsh-ghostty offscreen readback"),
            size: (padded_bytes_per_row as u64) * (height as u64),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        self.offscreen = Some(OffscreenTarget {
            width,
            height,
            padded_bytes_per_row,
            texture,
            view,
            readback,
        });
    }

    fn prepare_scene_buffers(
        &mut self,
        scene: &GpuScene,
        scale: f32,
        linearize_srgb: bool,
    ) -> (usize, usize, usize, bool) {
        self.frame_counter = self.frame_counter.saturating_add(1);
        let text_bytes: usize = scene.glyph_runs.iter().map(|r| r.text.len()).sum();
        let image_hash = compute_image_hash(scene);
        let color_hash = compute_color_hash(scene);
        let clear_color_bits = [
            scene.clear_color[0].to_bits(),
            scene.clear_color[1].to_bits(),
            scene.clear_color[2].to_bits(),
            scene.clear_color[3].to_bits(),
        ];
        let upload_key = UploadCacheKey {
            revision: scene.revision,
            width_bits: scene.width.to_bits(),
            height_bits: scene.height.to_bits(),
            scale_bits: scale.to_bits(),
            linearize_srgb,
            ligatures: scene.ligatures,
            clear_color_bits,
            color_hash,
            quad_count: scene.quads.len(),
            run_count: scene.glyph_runs.len(),
            text_bytes,
            image_count: scene.images.len(),
            image_hash,
        };
        if scene.revision != 0 && self.last_upload_key == Some(upload_key) {
            return (
                self.last_quad_count,
                self.last_glyph_count,
                self.last_image_count,
                false,
            );
        }

        let uniform = ViewportUniform {
            viewport: [
                scene.width.max(1.0),
                scene.height.max(1.0),
                scale,
                if linearize_srgb { 1.0 } else { 0.0 },
            ],
        };
        self.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniform));

        // Upload Pass 1 quads
        let quad_count = scene.quads.len();
        if quad_count > 0 {
            if quad_count > self.quad_cap {
                self.quad_cap = quad_count.next_power_of_two();
                self.quad_buf = create_instance_buffer(
                    &self.device,
                    "nsh-ghostty quad instances",
                    self.quad_cap * std::mem::size_of::<QuadInstance>(),
                );
            }
            self.queue
                .write_buffer(&self.quad_buf, 0, bytemuck::cast_slice(&scene.quads));
        }

        // Shape, rasterize & build Pass 2 glyph instances (alpha text + full-color Color Emoji)
        self.glyph_scratch.clear();
        let font_px = ((scene.line_height * 0.74).clamp(8.0, 96.0)) * scale;
        let cell_width_px = scene.cell_width.max(1.0) * scale;
        let baseline_offset = scene.line_height * 0.78;
        let inv_scale = 1.0 / scale;

        for run in &scene.glyph_runs {
            let bold = (run.flags & GLYPH_FLAG_BOLD) != 0;
            let italic = (run.flags & GLYPH_FLAG_ITALIC) != 0;
            let faint = (run.flags & GLYPH_FLAG_FAINT) != 0;

            let mut color = run.color;
            if faint {
                color[3] *= 0.55;
            }

            let shaped = self.shaper.shape_run(
                &self.atlas,
                &run.text,
                bold,
                italic,
                font_px,
                cell_width_px,
                scene.ligatures,
            );

            for sg in &shaped.glyphs {
                // Valid non-zero OpenType glyph IDs with empty bitmaps (e.g. JetBrains Mono /
                // Fira Code contextual ligature spacer glyphs in `!=` and `===`) must remain
                // empty rather than falling back to ASCII character rasterization.
                let entry = if let Some(font_id) = sg.font_id
                    && sg.glyph_id != 0
                {
                    self.atlas.rasterize_glyph_id(
                        font_id,
                        sg.glyph_id,
                        sg.synth_bold,
                        sg.synth_italic,
                        font_px,
                    )
                } else {
                    let key = GlyphKey::new(sg.fallback_char, bold, italic, font_px);
                    self.atlas.rasterize(key)
                };

                if entry.size[0] > 0.0 && entry.size[1] > 0.0 {
                    let cell_x = run.x + (sg.cell_offset as f32) * scene.cell_width;
                    let gx = cell_x + (sg.x_offset + entry.offset[0]) * inv_scale;
                    let gy = run.y + baseline_offset - (sg.y_offset + entry.offset[1]) * inv_scale;
                    let gw = entry.size[0] * inv_scale;
                    let gh = entry.size[1] * inv_scale;
                    let flags = if entry.is_color {
                        GLYPH_INSTANCE_FLAG_COLOR
                    } else {
                        0
                    };
                    self.glyph_scratch.push(GlyphInstance {
                        rect: [gx, gy, gw, gh],
                        uv_rect: entry.uv,
                        color,
                        flags,
                        _pad: [0; 3],
                    });
                }
            }
        }

        // Upload dirty alpha + color emoji atlas pixels
        self.sync_atlas_texture();

        let glyph_count = self.glyph_scratch.len();
        if glyph_count > 0 {
            if glyph_count > self.glyph_cap {
                self.glyph_cap = glyph_count.next_power_of_two();
                self.glyph_buf = create_instance_buffer(
                    &self.device,
                    "nsh-ghostty glyph instances",
                    self.glyph_cap * std::mem::size_of::<GlyphInstance>(),
                );
            }
            self.queue.write_buffer(
                &self.glyph_buf,
                0,
                bytemuck::cast_slice(&self.glyph_scratch),
            );
        }

        // Sync Pass 3 Kitty Graphics textures & placement instances
        self.sync_image_textures(scene);
        self.image_scratch.clear();
        self.image_draws.clear();
        for p in &scene.images {
            let key = (p.image_id, p.image_generation);
            if let Some(cached) = self.image_cache.get_mut(&key) {
                cached.last_used_frame = self.frame_counter;
                let idx = self.image_scratch.len() as u32;
                self.image_scratch.push(ImageInstance {
                    rect: p.rect,
                    uv_rect: p.uv_rect,
                });
                self.image_draws.push(PreparedImageDraw {
                    layer: p.layer,
                    key,
                    instance_index: idx,
                });
            }
        }
        let image_count = self.image_scratch.len();
        if image_count > 0 {
            if image_count > self.image_cap {
                self.image_cap = image_count.next_power_of_two();
                self.image_buf = create_instance_buffer(
                    &self.device,
                    "nsh-ghostty image instances",
                    self.image_cap * std::mem::size_of::<ImageInstance>(),
                );
            }
            self.queue.write_buffer(
                &self.image_buf,
                0,
                bytemuck::cast_slice(&self.image_scratch),
            );
        }

        self.last_upload_key = Some(upload_key);
        self.last_quad_count = quad_count;
        self.last_glyph_count = glyph_count;
        self.last_image_count = image_count;

        (quad_count, glyph_count, image_count, true)
    }

    fn sync_atlas_texture(&mut self) {
        let mut recreate_bg = false;
        if self.atlas.generation() != self.atlas_generation {
            self.atlas_texture =
                create_alpha_atlas_texture(&self.device, self.atlas.width(), self.atlas.height());
            self.atlas_generation = self.atlas.generation();
            recreate_bg = true;
        }
        if self.atlas.color_generation() != self.color_atlas_generation {
            self.color_atlas_texture = create_color_atlas_texture(
                &self.device,
                self.atlas.color_width(),
                self.atlas.color_height(),
            );
            self.color_atlas_generation = self.atlas.color_generation();
            recreate_bg = true;
        }
        if recreate_bg {
            self.glyph_bg = create_glyph_bind_group(
                &self.device,
                &self.glyph_bgl,
                &self.uniform_buf,
                &self.atlas_sampler,
                &self.atlas_texture,
                &self.color_atlas_texture,
            );
        }

        if let Some(dirty) = self.atlas.take_dirty_region() {
            let atlas_w = self.atlas.width();
            let pixels = self.atlas.pixels();
            let start = (dirty.y as usize) * (atlas_w as usize) + (dirty.x as usize);
            let slice = &pixels[start..];
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: dirty.x,
                        y: dirty.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                slice,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(atlas_w),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: dirty.width,
                    height: dirty.height,
                    depth_or_array_layers: 1,
                },
            );
        }

        if let Some(dirty) = self.atlas.take_color_dirty_region() {
            let color_w = self.atlas.color_width();
            let pixels = self.atlas.color_pixels();
            let start = ((dirty.y as usize) * (color_w as usize) + (dirty.x as usize)) * 4;
            let slice = &pixels[start..];
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.color_atlas_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: dirty.x,
                        y: dirty.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                slice,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(color_w * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: dirty.width,
                    height: dirty.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn sync_image_textures(&mut self, scene: &GpuScene) {
        for tex in &scene.image_textures {
            if tex.width == 0 || tex.height == 0 {
                continue;
            }
            let expected = (tex.width as usize)
                .saturating_mul(tex.height as usize)
                .saturating_mul(4);
            if tex.rgba.len() != expected {
                continue;
            }
            let key = (tex.id, tex.generation);
            if let Some(existing) = self.image_cache.get_mut(&key) {
                existing.last_used_frame = self.frame_counter;
                continue;
            }

            if self.image_cache.len() >= MAX_CACHED_GPU_IMAGES
                && let Some((&oldest_key, _)) = self
                    .image_cache
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used_frame)
            {
                self.image_cache.remove(&oldest_key);
            }

            let gpu_tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("nsh-ghostty kitty image rgba"),
                size: wgpu::Extent3d {
                    width: tex.width,
                    height: tex.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &gpu_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &tex.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(tex.width * 4),
                    rows_per_image: Some(tex.height),
                },
                wgpu::Extent3d {
                    width: tex.width,
                    height: tex.height,
                    depth_or_array_layers: 1,
                },
            );
            let view = gpu_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("nsh-ghostty kitty image bg"),
                layout: &self.image_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.atlas_sampler),
                    },
                ],
            });
            self.image_cache.insert(
                key,
                CachedGpuImage {
                    _texture: gpu_tex,
                    bind_group,
                    last_used_frame: self.frame_counter,
                },
            );
        }
    }

    fn encode_image_layer<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        layer: GpuImageLayer,
    ) -> u32 {
        if self.image_draws.is_empty() {
            return 0;
        }
        let mut bound = false;
        let mut draw_calls = 0u32;
        let mut i = 0usize;
        while i < self.image_draws.len() {
            let entry = self.image_draws[i];
            if entry.layer != layer {
                i += 1;
                continue;
            }
            let start = entry.instance_index;
            let mut end = start + 1;
            let key = entry.key;
            i += 1;
            // Batch consecutive placements sharing the same texture & layer into 1 draw call
            while i < self.image_draws.len()
                && self.image_draws[i].layer == layer
                && self.image_draws[i].key == key
                && self.image_draws[i].instance_index == end
            {
                end += 1;
                i += 1;
            }
            if let Some(cached) = self.image_cache.get(&key) {
                if !bound {
                    pass.set_pipeline(&self.pipelines.image);
                    pass.set_vertex_buffer(0, self.image_buf.slice(..));
                    bound = true;
                }
                pass.set_bind_group(0, &cached.bind_group, &[]);
                pass.draw(0..6, start..end);
                draw_calls += 1;
            }
        }
        draw_calls
    }

    fn encode_render_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        clear_srgb: [f32; 4],
        is_srgb: bool,
        quad_count: usize,
        glyph_count: usize,
    ) -> u32 {
        let clear = if is_srgb {
            wgpu::Color {
                r: srgb_to_linear_f64(clear_srgb[0] as f64),
                g: srgb_to_linear_f64(clear_srgb[1] as f64),
                b: srgb_to_linear_f64(clear_srgb[2] as f64),
                a: clear_srgb[3] as f64,
            }
        } else {
            wgpu::Color {
                r: clear_srgb[0] as f64,
                g: clear_srgb[1] as f64,
                b: clear_srgb[2] as f64,
                a: clear_srgb[3] as f64,
            }
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("nsh-ghostty main pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        let mut draw_calls = 0u32;

        // Pass 3a: Kitty Graphics images below cell backgrounds
        draw_calls += self.encode_image_layer(&mut pass, GpuImageLayer::BelowBackground);

        // Pass 1: instanced quads (backgrounds, highlights, underlines, cursor, scrollbar)
        if quad_count > 0 {
            pass.set_pipeline(&self.pipelines.quad);
            pass.set_bind_group(0, &self.quad_bg, &[]);
            pass.set_vertex_buffer(0, self.quad_buf.slice(..));
            pass.draw(0..6, 0..(quad_count as u32));
            draw_calls += 1;
        }

        // Pass 3b: Kitty Graphics images above backgrounds and below text
        draw_calls += self.encode_image_layer(&mut pass, GpuImageLayer::BelowText);

        // Pass 2: instanced glyphs from dual-channel R8Unorm + Rgba8Unorm Color Emoji atlas
        if glyph_count > 0 {
            pass.set_pipeline(&self.pipelines.glyph);
            pass.set_bind_group(0, &self.glyph_bg, &[]);
            pass.set_vertex_buffer(0, self.glyph_buf.slice(..));
            pass.draw(0..6, 0..(glyph_count as u32));
            draw_calls += 1;
        }

        // Pass 3c: Kitty Graphics images above terminal text
        draw_calls += self.encode_image_layer(&mut pass, GpuImageLayer::AboveText);

        draw_calls
    }

    fn encode_post_process_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        dst_view: &wgpu::TextureView,
        phys_w: u32,
        phys_h: u32,
        dst_is_srgb: bool,
    ) -> u32 {
        let Some(pp) = &self.post_process else {
            return 0;
        };
        let Some(inter) = &self.intermediate else {
            return 0;
        };

        let post_uniform = PostUniform {
            params: [
                phys_w.max(1) as f32,
                phys_h.max(1) as f32,
                self.start_time.elapsed().as_secs_f32(),
                if dst_is_srgb { 1.0 } else { 0.0 },
            ],
        };
        self.queue
            .write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&post_uniform));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("nsh-ghostty post-process pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pp.pipeline);
        pass.set_bind_group(0, &inter.bind_group, &[]);
        pass.draw(0..3, 0..1);
        1
    }

    /// Reference to the underlying [`wgpu::Adapter`] metadata.
    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.adapter.get_info()
    }
}

/// Probe and cache the host machine's active hardware GPU backend description
/// (e.g. `"wgpu-metal (Apple M4 Max)"`).
pub fn probe_gpu_backend() -> Option<String> {
    static PROBED: OnceLock<Option<String>> = OnceLock::new();
    PROBED
        .get_or_init(|| {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::PRIMARY | wgpu::Backends::GL,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                }))
                .ok()?;
            let info = adapter.get_info();
            Some(format!(
                "{} ({})",
                format_backend_name(info.backend),
                info.name
            ))
        })
        .clone()
}

fn compute_color_hash(scene: &GpuScene) -> u64 {
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for c in scene.clear_color {
        h ^= u64::from(c.to_bits());
        h = h.wrapping_mul(FNV_PRIME);
    }
    for q in &scene.quads {
        for c in q.color {
            h ^= u64::from(c.to_bits());
            h = h.wrapping_mul(FNV_PRIME);
        }
    }
    for r in &scene.glyph_runs {
        for c in r.color {
            h ^= u64::from(c.to_bits());
            h = h.wrapping_mul(FNV_PRIME);
        }
        h ^= u64::from(r.flags);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

fn compute_image_hash(scene: &GpuScene) -> u64 {
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in &scene.images {
        h ^= u64::from(p.image_id);
        h = h.wrapping_mul(FNV_PRIME);
        h ^= p.image_generation;
        h = h.wrapping_mul(FNV_PRIME);
        h ^= u64::from(p.layer.as_u8());
        h = h.wrapping_mul(FNV_PRIME);
        h ^= p.z_index as u64;
        h = h.wrapping_mul(FNV_PRIME);
        for v in p.rect {
            h ^= u64::from(v.to_bits());
            h = h.wrapping_mul(FNV_PRIME);
        }
    }
    h
}

fn format_backend_name(backend: wgpu::Backend) -> String {
    match backend {
        wgpu::Backend::Metal => "wgpu-metal".to_string(),
        wgpu::Backend::Vulkan => "wgpu-vulkan".to_string(),
        wgpu::Backend::Dx12 => "wgpu-dx12".to_string(),
        wgpu::Backend::Gl => "wgpu-gles".to_string(),
        wgpu::Backend::BrowserWebGpu => "wgpu-webgpu".to_string(),
        wgpu::Backend::Noop => "wgpu-noop".to_string(),
    }
}

fn srgb_to_linear_f64(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn create_instance_buffer(device: &wgpu::Device, label: &str, size_bytes: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size_bytes.max(64) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_alpha_atlas_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("nsh-ghostty glyph atlas r8"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_color_atlas_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("nsh-ghostty color emoji atlas rgba8"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_glyph_bind_group(
    device: &wgpu::Device,
    glyph_bgl: &wgpu::BindGroupLayout,
    uniform_buf: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    alpha_texture: &wgpu::Texture,
    color_texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    let alpha_view = alpha_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("nsh-ghostty dual-channel glyph bg"),
        layout: glyph_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&alpha_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&color_view),
            },
        ],
    })
}

fn build_post_process_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    post_bgl: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("nsh-ghostty post-process layout"),
        bind_group_layouts: &[Some(post_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("nsh-ghostty post-process pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_pipelines(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    quad_bgl: &wgpu::BindGroupLayout,
    glyph_bgl: &wgpu::BindGroupLayout,
    image_bgl: &wgpu::BindGroupLayout,
    quad_shader: &wgpu::ShaderModule,
    glyph_shader: &wgpu::ShaderModule,
    image_shader: &wgpu::ShaderModule,
) -> Pipelines {
    let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("nsh-ghostty quad pipeline layout"),
        bind_group_layouts: &[Some(quad_bgl)],
        immediate_size: 0,
    });

    const QUAD_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Uint32,
        3 => Float32x3
    ];

    let quad = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("nsh-ghostty quad pipeline"),
        layout: Some(&quad_layout),
        vertex: wgpu::VertexState {
            module: quad_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<QuadInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &QUAD_ATTRS,
            }],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: quad_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let glyph_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("nsh-ghostty glyph pipeline layout"),
        bind_group_layouts: &[Some(glyph_bgl)],
        immediate_size: 0,
    });

    const GLYPH_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Float32x4,
        3 => Uint32
    ];

    let glyph = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("nsh-ghostty glyph pipeline"),
        layout: Some(&glyph_layout),
        vertex: wgpu::VertexState {
            module: glyph_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<GlyphInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &GLYPH_ATTRS,
            }],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: glyph_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let image_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("nsh-ghostty image pipeline layout"),
        bind_group_layouts: &[Some(image_bgl)],
        immediate_size: 0,
    });

    const IMAGE_ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4
    ];

    let image = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("nsh-ghostty image pipeline"),
        layout: Some(&image_layout),
        vertex: wgpu::VertexState {
            module: image_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<ImageInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &IMAGE_ATTRS,
            }],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: image_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    Pipelines {
        format,
        quad,
        glyph,
        image,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::gpu::scene::{
        GLYPH_FLAG_BOLD, GLYPH_FLAG_WIDE, GpuGlyphRun, GpuImagePlacement, GpuImageTexture,
        QUAD_KIND_CURLY_UNDERLINE, QUAD_KIND_HOLLOW_BORDER, QUAD_KIND_ROUNDED_PILL,
        QUAD_KIND_SOLID_RECT,
    };

    /// Serializes Metal/Vulkan headless GPU tests so concurrent test threads do not contend on
    /// the same hardware command queue during 120Hz frame-pacing assertions.
    static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn headless_gpu_renders_quads_curly_underline_and_glyphs() {
        let _gpu_guard = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut renderer = match WgpuTerminalRenderer::new_headless() {
            Ok(r) => r,
            Err(err) => {
                eprintln!("skipping headless GPU test (no adapter): {err}");
                return;
            }
        };

        let scene = GpuScene {
            revision: 1,
            cols: 40,
            rows: 8,
            width: 320.0,
            height: 160.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.086, 0.098, 0.133, 1.0],
            quads: vec![
                QuadInstance {
                    rect: [8.0, 8.0, 96.0, 18.0],
                    color: [0.15, 0.65, 0.25, 1.0],
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                },
                QuadInstance {
                    rect: [8.0, 40.0, 120.0, 4.0],
                    color: [0.95, 0.2, 0.2, 1.0],
                    kind: QUAD_KIND_CURLY_UNDERLINE,
                    params: [1.3, 6.0, 0.0],
                },
                QuadInstance {
                    rect: [8.0, 44.0, 12.0, 18.0],
                    color: [0.2, 0.85, 0.95, 1.0],
                    kind: QUAD_KIND_HOLLOW_BORDER,
                    params: [1.5, 0.0, 0.0],
                },
                QuadInstance {
                    rect: [312.0, 20.0, 5.0, 60.0],
                    color: [0.85, 0.9, 1.0, 0.6],
                    kind: QUAD_KIND_ROUNDED_PILL,
                    params: [2.5, 0.0, 0.0],
                },
            ],
            glyph_runs: vec![
                GpuGlyphRun {
                    col: 0,
                    row: 0,
                    x: 8.0,
                    y: 8.0,
                    color: [1.0, 1.0, 1.0, 1.0],
                    flags: GLYPH_FLAG_BOLD,
                    text: "Ghostty GPU".to_string(),
                },
                GpuGlyphRun {
                    col: 0,
                    row: 3,
                    x: 8.0,
                    y: 62.0,
                    color: [1.0, 0.9, 0.3, 1.0],
                    flags: GLYPH_FLAG_WIDE,
                    text: "中文GPU".to_string(),
                },
            ],
            ..Default::default()
        };

        let frame = renderer
            .render_to_rgba(&scene, 1.0)
            .expect("offscreen GPU render succeeds");
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 160);
        assert_eq!(frame.rgba.len(), 320 * 160 * 4);
        assert_eq!(frame.draw_calls, 2);
        assert_eq!(frame.quad_count, 4);
        assert!(frame.glyph_count >= 10);

        let pixel = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * frame.width + x) * 4) as usize;
            [
                frame.rgba[i],
                frame.rgba[i + 1],
                frame.rgba[i + 2],
                frame.rgba[i + 3],
            ]
        };

        let bg = pixel(2, 2);
        assert!((bg[0] as i32 - 22).abs() <= 2, "bg={bg:?}");
        assert!((bg[1] as i32 - 25).abs() <= 2, "bg={bg:?}");
        assert!((bg[2] as i32 - 34).abs() <= 2, "bg={bg:?}");
        assert_eq!(bg[3], 255);

        let mut saw_green = false;
        let mut saw_bright_glyph = false;
        for y in 8..26 {
            for x in 8..104 {
                let p = pixel(x, y);
                if p[1] > 140 && p[0] < 80 {
                    saw_green = true;
                }
                if p[0] > 180 && p[1] > 180 && p[2] > 180 {
                    saw_bright_glyph = true;
                }
            }
        }
        assert!(saw_green, "expected green quad pixels in row 0");
        assert!(saw_bright_glyph, "expected white glyph pixels over row 0");

        let mut saw_red_wave = false;
        for y in 40..44 {
            for x in 8..128 {
                let p = pixel(x, y);
                if p[0] > 160 && p[1] < 80 {
                    saw_red_wave = true;
                }
            }
        }
        assert!(saw_red_wave, "expected analytic red curly underline pixels");

        let mut saw_yellow_glyph = false;
        for y in 62..82 {
            for x in 8..80 {
                let p = pixel(x, y);
                if p[0] > 160 && p[1] > 140 && p[2] < 120 {
                    saw_yellow_glyph = true;
                }
            }
        }
        assert!(
            saw_yellow_glyph,
            "expected yellow CJK glyph pixels on row 3"
        );

        let cached = renderer
            .render_to_offscreen(&scene, 1.0)
            .expect("offscreen GPU render succeeds");
        assert_eq!(cached.draw_calls, 2);
        assert!(
            !cached.uploaded_scene,
            "same revision should skip re-upload"
        );

        let scenes: Vec<GpuScene> = (1..=120u64)
            .map(|rev| {
                let mut s = scene.clone();
                s.revision = rev + 10;
                s.glyph_runs[0].text = format!("Frame {rev:03}/120 120Hz GPU");
                s
            })
            .collect();
        let bench = renderer
            .benchmark_scenes(&scenes, 1.0)
            .expect("120-frame GPU benchmark succeeds");
        eprintln!(
            "[wgpu 120Hz bench] {} ({}): {}f in {:.2}ms -> {:.1} FPS (avg {:.3}ms, p50 {:.3}ms, p95 {:.3}ms, max {:.3}ms, {} draws/f)",
            bench.adapter_name,
            bench.backend_name,
            bench.frames,
            bench.total_ms,
            bench.fps,
            bench.avg_ms,
            bench.p50_ms,
            bench.p95_ms,
            bench.max_ms,
            bench.draw_calls_per_frame,
        );
        assert_eq!(bench.frames, 120);
        assert_eq!(bench.draw_calls_per_frame, 2);
        crate::gpu::test_timing::assert_gpu_p95(&renderer.adapter_info(), bench.p95_ms, 8.33);
    }

    #[test]
    fn headless_gpu_renders_full_color_emoji_untinted() {
        let _gpu_guard = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut renderer = match WgpuTerminalRenderer::new_headless() {
            Ok(r) => r,
            Err(err) => {
                eprintln!("skipping headless Color Emoji GPU test: {err}");
                return;
            }
        };

        // Pure neutral dark background + pure white foreground color:
        // Any chromatic pixel (max-min >= 30) PROVES untinted RGBA Color Emoji atlas rendering!
        let scene = GpuScene {
            revision: 1,
            cols: 20,
            rows: 3,
            width: 240.0,
            height: 72.0,
            cell_width: 10.0,
            line_height: 22.0,
            padding: 8.0,
            clear_color: [0.05, 0.05, 0.05, 1.0],
            quads: Vec::new(),
            glyph_runs: vec![GpuGlyphRun {
                col: 0,
                row: 0,
                x: 8.0,
                y: 12.0,
                color: [1.0, 1.0, 1.0, 1.0],
                flags: GLYPH_FLAG_WIDE,
                text: "🎨🚀🔥".to_string(),
            }],
            ..Default::default()
        };

        let frame = renderer
            .render_to_rgba(&scene, 2.0)
            .expect("Color Emoji GPU render succeeds");
        assert!(frame.glyph_count >= 3);

        let mut chromatic_pixels = 0usize;
        for px in frame.rgba.as_chunks::<4>().0 {
            let max_c = px[0].max(px[1]).max(px[2]);
            let min_c = px[0].min(px[1]).min(px[2]);
            if max_c.saturating_sub(min_c) >= 30 {
                chromatic_pixels += 1;
            }
        }
        assert!(
            chromatic_pixels >= 20,
            "expected full-color RGBA emoji pixels (found {chromatic_pixels} chromatic pixels)"
        );
    }

    #[test]
    fn headless_gpu_renders_kitty_graphics_across_three_z_layers() {
        let _gpu_guard = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut renderer = match WgpuTerminalRenderer::new_headless() {
            Ok(r) => r,
            Err(err) => {
                eprintln!("skipping Kitty Graphics GPU test: {err}");
                return;
            }
        };

        let make_solid_tex = |id: u32, r: u8, g: u8, b: u8| -> GpuImageTexture {
            let mut rgba = Vec::with_capacity(4 * 4 * 4);
            for _ in 0..16 {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
            GpuImageTexture {
                id,
                generation: 1,
                width: 4,
                height: 4,
                rgba: Arc::from(rgba),
            }
        };

        // 1. Red image in BelowBackground at x=8..40, partially covered by opaque green quad x=8..24
        // 2. Blue image in BelowText at x=60..120 with bright white glyph "MMMM" drawn on top
        // 3. Magenta image in AboveText at x=140..180 covering a yellow quad + white glyph underneath
        let scene = GpuScene {
            revision: 1,
            cols: 30,
            rows: 4,
            width: 240.0,
            height: 80.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.04, 0.04, 0.06, 1.0],
            quads: vec![
                // Covers left half of Red BelowBackground image
                QuadInstance {
                    rect: [8.0, 8.0, 16.0, 32.0],
                    color: [0.05, 0.85, 0.1, 1.0],
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                },
                // Underneath Magenta AboveText image
                QuadInstance {
                    rect: [140.0, 8.0, 40.0, 32.0],
                    color: [0.95, 0.9, 0.05, 1.0],
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                },
            ],
            glyph_runs: vec![
                GpuGlyphRun {
                    col: 0,
                    row: 0,
                    x: 64.0,
                    y: 12.0,
                    color: [1.0, 1.0, 1.0, 1.0],
                    flags: GLYPH_FLAG_BOLD,
                    text: "MMMM".to_string(),
                },
                GpuGlyphRun {
                    col: 0,
                    row: 0,
                    x: 144.0,
                    y: 12.0,
                    color: [0.0, 1.0, 1.0, 1.0],
                    flags: GLYPH_FLAG_BOLD,
                    text: "XXXX".to_string(),
                },
            ],
            images: vec![
                GpuImagePlacement {
                    image_id: 1,
                    image_generation: 1,
                    rect: [8.0, 8.0, 32.0, 32.0],
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    layer: GpuImageLayer::BelowBackground,
                    z_index: -100,
                },
                GpuImagePlacement {
                    image_id: 2,
                    image_generation: 1,
                    rect: [60.0, 8.0, 60.0, 32.0],
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    layer: GpuImageLayer::BelowText,
                    z_index: -5,
                },
                GpuImagePlacement {
                    image_id: 3,
                    image_generation: 1,
                    rect: [140.0, 8.0, 40.0, 32.0],
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    layer: GpuImageLayer::AboveText,
                    z_index: 10,
                },
            ],
            image_textures: vec![
                make_solid_tex(1, 240, 20, 20),
                make_solid_tex(2, 20, 40, 235),
                make_solid_tex(3, 230, 20, 220),
            ],
            ..Default::default()
        };

        let frame = renderer
            .render_to_rgba(&scene, 1.0)
            .expect("Kitty Graphics GPU render succeeds");
        assert_eq!(frame.image_count, 3);
        // 3 image layers + 1 quad pass + 1 glyph pass = 5 draws
        assert_eq!(frame.draw_calls, 5);

        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * frame.width + x) * 4) as usize;
            [
                frame.rgba[i],
                frame.rgba[i + 1],
                frame.rgba[i + 2],
                frame.rgba[i + 3],
            ]
        };

        // Left half of BelowBackground red image is occluded by green quad -> GREEN!
        let left_covered = px(14, 20);
        assert!(
            left_covered[1] > 180 && left_covered[0] < 60,
            "BelowBackground should be covered by quad, got {left_covered:?}"
        );
        // Right half of BelowBackground red image is uncovered -> RED!
        let right_uncovered = px(32, 20);
        assert!(
            right_uncovered[0] > 200 && right_uncovered[1] < 60,
            "Uncovered BelowBackground should be red, got {right_uncovered:?}"
        );

        // BelowText blue image has white text drawn ON TOP of it -> both blue AND white pixels!
        let mut saw_blue = false;
        let mut saw_white_over_blue = false;
        for y in 10..34 {
            for x in 62..116 {
                let p = px(x, y);
                if p[2] > 200 && p[0] < 60 {
                    saw_blue = true;
                }
                if p[0] > 200 && p[1] > 200 && p[2] > 200 {
                    saw_white_over_blue = true;
                }
            }
        }
        assert!(saw_blue, "expected BelowText blue image pixels");
        assert!(
            saw_white_over_blue,
            "expected white text glyphs rendered on top of BelowText image"
        );

        // AboveText magenta image covers BOTH yellow quad AND cyan text -> pure MAGENTA everywhere!
        let above = px(155, 20);
        assert!(
            above[0] > 200 && above[2] > 190 && above[1] < 50,
            "AboveText image must cover quad & text underneath, got {above:?}"
        );
    }

    #[test]
    fn headless_gpu_post_process_crt_custom_wgsl_and_invalid_shader_safety() {
        let _gpu_guard = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut renderer = match WgpuTerminalRenderer::new_headless() {
            Ok(r) => r,
            Err(err) => {
                eprintln!("skipping Post-Process WGSL GPU test: {err}");
                return;
            }
        };

        let scene = GpuScene {
            revision: 1,
            cols: 20,
            rows: 4,
            width: 160.0,
            height: 80.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.85, 0.15, 0.1, 1.0], // vivid red background
            quads: vec![QuadInstance {
                rect: [20.0, 20.0, 120.0, 40.0],
                color: [0.9, 0.2, 0.1, 1.0],
                kind: QUAD_KIND_SOLID_RECT,
                params: [0.0; 3],
            }],
            glyph_runs: vec![GpuGlyphRun {
                col: 0,
                row: 0,
                x: 24.0,
                y: 26.0,
                color: [1.0, 1.0, 1.0, 1.0],
                flags: 0,
                text: "-> => != ===".to_string(),
            }],
            ligatures: true,
            ..Default::default()
        };

        // 1. Baseline without post-process
        assert!(!renderer.has_post_process());
        let base = renderer
            .render_to_rgba(&scene, 1.0)
            .expect("baseline render succeeds");
        assert_eq!(base.draw_calls, 2);

        // 2. Built-in CRT preset modifies output pixels and adds exactly 1 fullscreen pass
        renderer
            .set_post_process_wgsl(Some("crt"))
            .expect("CRT WGSL compiles");
        assert!(renderer.has_post_process());
        let crt = renderer
            .render_to_rgba(&scene, 1.0)
            .expect("CRT render succeeds");
        assert_eq!(crt.draw_calls, 3);
        assert_ne!(
            crt.rgba, base.rgba,
            "CRT post-process must visibly modify frame"
        );

        // 3. Custom WGSL swapping red & blue channels produces blue output from red input!
        let swap_rb = r#"
fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32> {
    return vec4<f32>(color.b, color.g, color.r, color.a);
}
"#;
        renderer
            .set_post_process_wgsl(Some(swap_rb))
            .expect("custom R/B swap WGSL compiles");
        let swapped = renderer
            .render_to_rgba(&scene, 1.0)
            .expect("custom WGSL render succeeds");
        let corner = &swapped.rgba[0..4];
        assert!(
            corner[2] > 180 && corner[0] < 60,
            "R/B swap shader should turn red into blue, got {corner:?}"
        );

        // 4. Invalid WGSL returns Err safely without crashing or poisoning the renderer!
        let bad = renderer.set_post_process_wgsl(Some("fn post_process(invalid syntax {{{"));
        assert!(bad.is_err(), "invalid WGSL must return Err");
        // Missing entry point also rejected
        assert!(
            renderer
                .set_post_process_wgsl(Some("fn wrong_name() {}"))
                .is_err()
        );

        // 5. Disabling post-process restores zero-overhead 2-draw-call rendering
        renderer
            .set_post_process_wgsl(None)
            .expect("clearing post-process succeeds");
        assert!(!renderer.has_post_process());
        let restored = renderer
            .render_to_rgba(&scene, 1.0)
            .expect("post-disable render succeeds");
        assert_eq!(restored.draw_calls, 2);
        assert_eq!(restored.rgba, base.rgba);
    }
}
