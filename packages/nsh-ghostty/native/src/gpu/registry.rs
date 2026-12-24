//! Global thread-safe GPU surface registry for multi-platform `nshm` native surface hosts.
//!
//! Platform crates (such as `nsh-platform-macos`, `nsh-platform-harmonyos`, iOS/Android/Windows/Linux
//! hosts, or custom embedders) register their native surface component under
//! [`NATIVE_SURFACE_COMPONENT`] (`"nsh-ghostty.surface"`), call [`register_surface_backend`] during
//! initialization, and consume the latest [`GpuScene`] or binary `GHFR` packet for a given
//! `session_id` via [`acquire_scene`] / [`encode_session_packet`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::packet::encode_packet;
use super::scene::GpuScene;

/// Canonical NSH native component identifier mounted when GPU surface mode is active.
///
/// Platform adapters register a native host view under this exact name — for example,
/// `NshSurface.registerComponent("nsh-ghostty.surface", ...)` on HarmonyOS or
/// `#[native_components(macos)]` on macOS.
pub const NATIVE_SURFACE_COMPONENT: &str = "nsh-ghostty.surface";

/// Snapshot slot stored for an active terminal GPU surface session.
#[derive(Clone, Debug)]
pub struct SurfaceSlot {
    /// Stable monotonic session identifier.
    pub session_id: u64,
    /// Monotonic scene revision counter (increments on every published scene).
    pub revision: u64,
    /// Latest immutable [`GpuScene`] published by the terminal component or session.
    pub scene: Option<Arc<GpuScene>>,
}

/// Thread-safe registry mapping `session_id -> Arc<SurfaceSlot>` and tracking the active
/// platform native surface backend name.
#[derive(Debug, Default)]
pub struct SurfaceRegistry {
    next_id: AtomicU64,
    slots: Mutex<HashMap<u64, Arc<SurfaceSlot>>>,
    backend: Mutex<Option<String>>,
}

impl SurfaceRegistry {
    /// Create a fresh, isolated [`SurfaceRegistry`] (useful for tests or multi-tenant hosts).
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            slots: Mutex::new(HashMap::new()),
            backend: Mutex::new(None),
        }
    }

    /// Access the process-wide global [`SurfaceRegistry`].
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<SurfaceRegistry> = OnceLock::new();
        GLOBAL.get_or_init(SurfaceRegistry::new)
    }

    /// Register the active platform native surface backend name (e.g. `"harmony-xcomponent-gles3"`
    /// or `"wgpu-metal-nsview"`).
    pub fn register_backend(&self, name: impl Into<String>) {
        let name = name.into();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut guard = self.backend.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(trimmed.to_owned());
    }

    /// Clear the registered native surface backend name.
    pub fn unregister_backend(&self) {
        let mut guard = self.backend.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    /// Return the currently registered native surface backend name, if any.
    pub fn active_backend(&self) -> Option<String> {
        let guard = self.backend.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    }

    /// Returns `true` when a platform native GPU surface backend has been registered.
    pub fn has_native_surface(&self) -> bool {
        let guard = self.backend.lock().unwrap_or_else(|e| e.into_inner());
        guard.is_some()
    }

    /// Allocate a fresh non-zero session ID and reserve its slot in the registry.
    pub fn allocate_session(&self) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = if id == 0 {
            self.next_id.fetch_add(1, Ordering::Relaxed)
        } else {
            id
        };
        let slot = Arc::new(SurfaceSlot {
            session_id: id,
            revision: 0,
            scene: None,
        });
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.insert(id, slot);
        id
    }

    /// Publish an immutable [`GpuScene`] for `session_id`, returning the new revision number.
    ///
    /// If `scene.revision > prev_revision`, that revision is used; otherwise the slot's revision
    /// increments monotonically by 1 so observers can always detect updates via a simple integer check.
    pub fn publish_scene(&self, session_id: u64, scene: Arc<GpuScene>) -> u64 {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let prev_rev = slots.get(&session_id).map(|s| s.revision).unwrap_or(0);
        let next_rev = if scene.revision > prev_rev {
            scene.revision
        } else {
            prev_rev.saturating_add(1)
        };
        slots.insert(
            session_id,
            Arc::new(SurfaceSlot {
                session_id,
                revision: next_rev,
                scene: Some(scene),
            }),
        );
        next_rev
    }

    /// Retrieve the full [`SurfaceSlot`] for `session_id`.
    pub fn slot(&self, session_id: u64) -> Option<Arc<SurfaceSlot>> {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.get(&session_id).cloned()
    }

    /// Acquire the latest [`GpuScene`] published for `session_id`.
    pub fn acquire_scene(&self, session_id: u64) -> Option<Arc<GpuScene>> {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.get(&session_id).and_then(|s| s.scene.clone())
    }

    /// Return the current monotonic revision number for `session_id` (`0` if unknown or empty).
    pub fn session_revision(&self, session_id: u64) -> u64 {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.get(&session_id).map(|s| s.revision).unwrap_or(0)
    }

    /// Encode the latest published [`GpuScene`] for `session_id` into a binary `GHFR` packet.
    pub fn encode_session_packet(&self, session_id: u64) -> Option<Vec<u8>> {
        let scene = self.acquire_scene(session_id)?;
        Some(encode_packet(&scene))
    }

    /// Remove `session_id` from the registry, releasing its cached [`GpuScene`].
    pub fn release_session(&self, session_id: u64) -> bool {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.remove(&session_id).is_some()
    }

    /// Return the number of currently active surface sessions.
    pub fn active_session_count(&self) -> usize {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.len()
    }
}

/// Register the process-wide native GPU surface backend name (e.g. `"harmony-xcomponent-gles3"`).
pub fn register_surface_backend(name: &'static str) {
    SurfaceRegistry::global().register_backend(name);
}

/// Register a dynamically-owned backend name (used by C-ABI embedders).
pub(crate) fn register_surface_backend_owned(name: String) {
    SurfaceRegistry::global().register_backend(name);
}

/// Clear the process-wide native GPU surface backend registration.
pub fn unregister_surface_backend() {
    SurfaceRegistry::global().unregister_backend();
}

/// Return the currently registered native GPU surface backend name, if any.
pub fn active_surface_backend() -> Option<String> {
    SurfaceRegistry::global().active_backend()
}

/// Returns `true` when a platform native GPU surface component is registered for
/// [`NATIVE_SURFACE_COMPONENT`].
pub fn has_native_surface() -> bool {
    SurfaceRegistry::global().has_native_surface()
}

/// Allocate a fresh session ID in the global [`SurfaceRegistry`].
pub fn allocate_session() -> u64 {
    SurfaceRegistry::global().allocate_session()
}

/// Publish an immutable [`GpuScene`] for `session_id` in the global [`SurfaceRegistry`].
pub fn publish_scene(session_id: u64, scene: Arc<GpuScene>) -> u64 {
    SurfaceRegistry::global().publish_scene(session_id, scene)
}

/// Acquire the latest [`GpuScene`] for `session_id` from the global [`SurfaceRegistry`].
pub fn acquire_scene(session_id: u64) -> Option<Arc<GpuScene>> {
    SurfaceRegistry::global().acquire_scene(session_id)
}

/// Return the current revision for `session_id` from the global [`SurfaceRegistry`].
pub fn session_revision(session_id: u64) -> u64 {
    SurfaceRegistry::global().session_revision(session_id)
}

/// Encode the latest published scene for `session_id` into a binary `GHFR` packet.
pub fn encode_session_packet(session_id: u64) -> Option<Vec<u8>> {
    SurfaceRegistry::global().encode_session_packet(session_id)
}

/// Release `session_id` and drop its cached scene from the global [`SurfaceRegistry`].
pub fn release_session(session_id: u64) -> bool {
    SurfaceRegistry::global().release_session(session_id)
}

/// Return the number of currently active sessions in the global [`SurfaceRegistry`].
pub fn active_session_count() -> usize {
    SurfaceRegistry::global().active_session_count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::packet::decode_packet;
    use crate::gpu::scene::{GpuGlyphRun, QUAD_KIND_SOLID_RECT, QuadInstance};

    fn sample_scene(rev: u64) -> GpuScene {
        GpuScene {
            revision: rev,
            cols: 80,
            rows: 24,
            width: 656.0,
            height: 448.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.086, 0.098, 0.133, 1.0],
            quads: vec![QuadInstance {
                rect: [8.0, 8.0, 80.0, 18.0],
                color: [0.2, 0.3, 0.4, 1.0],
                kind: QUAD_KIND_SOLID_RECT,
                params: [0.0; 3],
            }],
            glyph_runs: vec![GpuGlyphRun {
                col: 0,
                row: 0,
                x: 8.0,
                y: 8.0,
                color: [0.9, 0.9, 0.95, 1.0],
                flags: 0,
                text: "hello gpu".to_string(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn isolated_registry_session_lifecycle_and_packet_encode() {
        let reg = SurfaceRegistry::new();
        assert!(!reg.has_native_surface());
        reg.register_backend("harmony-xcomponent-gles3");
        assert!(reg.has_native_surface());
        assert_eq!(
            reg.active_backend().as_deref(),
            Some("harmony-xcomponent-gles3")
        );

        let sid = reg.allocate_session();
        assert!(sid > 0);
        assert_eq!(reg.session_revision(sid), 0);
        assert!(reg.acquire_scene(sid).is_none());

        let rev1 = reg.publish_scene(sid, Arc::new(sample_scene(1)));
        assert_eq!(rev1, 1);
        assert_eq!(reg.session_revision(sid), 1);

        let acquired = reg.acquire_scene(sid).expect("scene present");
        assert_eq!(acquired.cols, 80);
        assert_eq!(acquired.glyph_runs[0].text, "hello gpu");

        let pkt = reg.encode_session_packet(sid).expect("packet encoded");
        let decoded = decode_packet(&pkt).expect("packet decodes");
        assert_eq!(decoded, *acquired);

        // Publishing with same revision still bumps monotonically
        let rev2 = reg.publish_scene(sid, Arc::new(sample_scene(1)));
        assert_eq!(rev2, 2);

        assert!(reg.release_session(sid));
        assert!(!reg.release_session(sid));
        assert!(reg.acquire_scene(sid).is_none());
        assert_eq!(reg.session_revision(sid), 0);

        reg.unregister_backend();
        assert!(!reg.has_native_surface());
    }
}
