//! Platform-agnostic GPU rendering pipeline, binary `GHFR` v2 frame protocol, multi-platform
//! surface registry, C-ABI bridge, and hardware `wgpu` backend.
//!
//! - **Always compiled (including `wasm32` and `--no-default-features`)**:
//!   - [`scene`]: [`TerminalRendererMode`], [`QuadInstance`], [`GpuGlyphRun`], [`GpuImageLayer`],
//!     [`GpuImageTexture`], [`GpuImagePlacement`], [`GpuScene`], [`build_gpu_scene`]
//!   - [`packet`]: compact zero-JSON `GHFR` v2 binary encoder & bounds-checked decoder
//!   - [`registry`]: global [`SurfaceRegistry`] (`"nsh-ghostty.surface"`) for platform hosts
//!   - [`cabi`]: stable `extern "C"` `GHFR` v2 packet & backend registration symbols for iOS
//!     Swift, Android JNI, and custom C/C++ embedders
//!   - [`shaders`]: WGSL + GLSL ES 3.00 shaders for Quads, Dual-Channel Color Emoji Glyphs,
//!     Kitty Graphics Images, and Custom WGSL Post-Processing
//! - **Hardware GPU backend (`#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]`)**:
//!   - [`atlas`]: dual-channel `swash` + `fontdb` `R8Unorm` alpha + `Rgba8Unorm` Color Emoji atlas
//!   - [`shaper`]: `swash` OpenType ligature & complex text shaper with bounded 4096-entry LRU cache
//!   - [`wgpu_renderer`]: real `wgpu 29` Metal / Vulkan / DX12 / GLES 4-pass renderer
//!   - [`surfaces`]: unified [`PlatformSurface`] adapters for all 6 native platforms (macOS, iOS,
//!     Windows, Linux Wayland/X11, Android, HarmonyOS)
//! - **Pure-Rust HarmonyOS GPU surface host (`#[cfg(all(feature = "gpu", target_env = "ohos"))]`)**:
//!   - [`ohos_host`]: registers `"nsh-ghostty.surface"` directly via `nsh-platform-harmonyos`'s
//!     `register_gpu_surface_with_options` with zero C/ArkTS glue

pub mod cabi;
pub mod packet;
pub mod registry;
pub mod scene;
pub mod shaders;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub mod atlas;
#[cfg(all(feature = "gpu", target_env = "ohos"))]
pub mod ohos_host;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub mod shaper;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub mod surfaces;
#[cfg(all(test, feature = "gpu", not(target_arch = "wasm32")))]
mod test_timing;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub mod wgpu_renderer;

pub use packet::{
    GLYPH_RUN_HEADER_LEN, IMAGE_PLACEMENT_LEN, IMAGE_TEXTURE_HEADER_LEN, PACKET_FLAG_HAS_IMAGES,
    PACKET_FLAG_HAS_POST_PROCESS, PACKET_FLAG_LIGATURES, PACKET_HEADER_LEN, PACKET_MAGIC,
    PACKET_VERSION, decode_packet, encode_packet,
};
pub use registry::{
    NATIVE_SURFACE_COMPONENT, SurfaceRegistry, SurfaceSlot, acquire_scene, active_session_count,
    active_surface_backend, allocate_session, encode_session_packet, has_native_surface,
    publish_scene, register_surface_backend, release_session, session_revision,
    unregister_surface_backend,
};
pub use scene::{
    GLYPH_FLAG_BOLD, GLYPH_FLAG_CURSOR_INVERTED, GLYPH_FLAG_FAINT, GLYPH_FLAG_ITALIC,
    GLYPH_FLAG_WIDE, GpuGlyphRun, GpuImageLayer, GpuImagePlacement, GpuImageTexture, GpuMetrics,
    GpuOverlay, GpuScene, QUAD_KIND_CURLY_UNDERLINE, QUAD_KIND_DASHED_UNDERLINE,
    QUAD_KIND_DOTTED_UNDERLINE, QUAD_KIND_DOUBLE_UNDERLINE, QUAD_KIND_HOLLOW_BORDER,
    QUAD_KIND_ROUNDED_PILL, QUAD_KIND_SINGLE_UNDERLINE, QUAD_KIND_SOLID_RECT, QuadInstance,
    TerminalRendererMode, build_default_gpu_scene, build_gpu_scene,
};
pub use shaders::{POST_PROCESS_CRT_WGSL, build_post_process_wgsl};

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use atlas::{DirtyRegion, FontId, GlyphAtlas, GlyphEntry, GlyphKey, is_emoji_scalar};
#[cfg(all(feature = "gpu", target_env = "ohos"))]
pub use ohos_host::register_harmonyos_gpu_surface;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use shaper::{ShapedGlyph, ShapedRun, TextShaper};
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use surfaces::{PlatformSurface, PlatformSurfaceKind};
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use wgpu_renderer::{
    GpuBenchmarkStats, GpuRenderStats, RenderedGpuFrame, WgpuTerminalRenderer,
};

/// Probe the host's hardware GPU backend (e.g. `Some("wgpu-metal (Apple M4)")`).
///
/// Returns `None` when built without the `gpu` feature, on `wasm32`, or when no hardware GPU
/// adapter is available.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn probe_gpu_backend() -> Option<String> {
    wgpu_renderer::probe_gpu_backend()
}

/// Probe the host's hardware GPU backend (stub returning `None` when native `wgpu` is disabled).
#[cfg(not(all(feature = "gpu", not(target_arch = "wasm32"))))]
pub fn probe_gpu_backend() -> Option<String> {
    None
}
