//! Native Shell (NSH) Ghostty (`libghostty-vt`) terminal engine, GPU renderer,
//! drop-in `nsh-base` provider, and headless session module.
//!
//! ## Rust (RS) Usage
//!
//! ```ignore
//! use nsh_core::prelude::*;
//! use nsh_ghostty::*;
//!
//! #[component]
//! pub fn App() -> impl IntoElement {
//!     ghostty_terminal()
//!         .theme(TerminalThemeName::TokyoNight)
//!         .renderer(TerminalRendererMode::Auto)
//!         .scrollback(10_000)
//!         .flex_1()
//! }
//! ```
//!
//! ## TSX Usage
//!
//! Registers the `"nsh-ghostty/native"` NSH native module exporting
//! `GhosttyProvider`, `GhosttyTerminal`, `GhosttySession`, `Ghostty`, and
//! (with the optional `pty` feature) `GhosttyPty`.

pub mod component;
pub mod emulator;
pub mod engine;
pub mod gpu;
pub mod input;
pub mod painter;
pub mod session;
pub mod theme;

pub use component::{
    GhosttyTerminal, GhosttyTerminalApi, GhosttyTerminalElement, GhosttyTerminalEvent,
    GhosttyTerminalProps, ghostty_terminal,
};
pub use emulator::{
    GhosttyEmulator, GhosttyProvider, GhosttyProviderElement, GhosttyProviderProps,
    ghostty_emulator_factory, ghostty_provider, provide_ghostty_emulator,
};
pub use engine::{
    BgSpan, CellAttrs, DetectedLink, DetectedLinkKind, FrameCursor, FrameImageData,
    FrameImagePlacement, FrameRow, FrameRun, GhosttyCursorStyle, GhosttyEngine, GhosttyEvent,
    HighlightSpan, ImageLayerKind, OptionAsAltMode, ScrollbarInfo, SemanticPromptKind,
    TerminalFrame, UnderlineKind,
};
pub use gpu::{
    GpuImageLayer, GpuImagePlacement, GpuImageTexture, POST_PROCESS_CRT_WGSL, TerminalRendererMode,
};
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub use gpu::{PlatformSurface, PlatformSurfaceKind};
pub use painter::{PaintMetrics, PaintOverlay, paint_frame, scrollbar_track_rect};
#[cfg(all(feature = "pty", not(target_arch = "wasm32")))]
pub use session::GhosttyPty;
pub use session::{Ghostty, GhosttySession};
pub use theme::{CustomThemePatch, Rgb, TerminalTheme, TerminalThemeName};

use nsh_core::prelude::{Registry, native_module};

#[native_module("nsh-ghostty/native")]
fn native(registry: &mut Registry) {
    #[cfg(all(feature = "gpu", target_env = "ohos"))]
    crate::gpu::ohos_host::register_harmonyos_gpu_surface();

    registry
        .register::<GhosttyProvider>()
        .register::<GhosttyTerminal>()
        .class::<GhosttySession>()
        .module::<Ghostty>();
    #[cfg(all(feature = "pty", not(target_arch = "wasm32")))]
    registry.class::<GhosttyPty>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_module_registry_specifier_exports_and_docs() {
        let reg = registry();
        assert_eq!(reg.specifier(), Some("nsh-ghostty/native"));

        let undocumented = reg.undocumented();
        assert!(
            undocumented.is_empty(),
            "undocumented JS exports found: {undocumented:?}"
        );

        let specs = reg.specs();
        let components: Vec<&str> = specs.iter().map(|s| s.export.as_str()).collect();
        assert!(components.contains(&"GhosttyProvider"));
        assert!(components.contains(&"GhosttyTerminal"));

        let module_specs = reg.module_specs();
        let modules: Vec<&str> = module_specs.iter().map(|m| m.name).collect();
        assert!(modules.contains(&"Ghostty"));
        let ghostty_mod = module_specs
            .iter()
            .find(|m| m.name == "Ghostty")
            .expect("Ghostty module registered");
        assert!(
            ghostty_mod
                .functions
                .iter()
                .any(|f| f.name == "capabilities"),
            "Ghostty.capabilities missing from registry"
        );

        let class_specs = reg.class_specs();
        let classes: Vec<&str> = class_specs.iter().map(|c| c.name).collect();
        assert!(classes.contains(&"GhosttySession"));
        let session_cls = class_specs
            .iter()
            .find(|c| c.name == "GhosttySession")
            .expect("GhosttySession class registered");
        for expected in [
            "setCustomTheme",
            "jumpToPrevPrompt",
            "jumpToNextPrompt",
            "selectCommandOutput",
            "linkAt",
            "kittyImageCount",
            "injectInlineImageRgba",
            "replyClipboardRead",
        ] {
            assert!(
                session_cls.members.iter().any(|m| m.name == expected),
                "GhosttySession.{expected} missing from registry"
            );
        }
        #[cfg(all(feature = "pty", not(target_arch = "wasm32")))]
        assert!(classes.contains(&"GhosttyPty"));
    }
}
