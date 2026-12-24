//! Stable C-ABI bridge for native GPU surface hosts.
//!
//! Allows iOS Swift, Android JNI, and custom C/C++ embedders to pull binary `GHFR` v2
//! [`GpuScene`](super::scene::GpuScene) packets from [`SurfaceRegistry`](super::registry::SurfaceRegistry)
//! without coupling to Rust ABI types.
//!
//! On HarmonyOS, `nsh-ghostty` integrates directly in pure Rust via
//! [`ohos_host`](super::ohos_host) and `nsh-platform-harmonyos`'s `GpuSurfaceRenderer`
//! extension point — requiring no C glue or `dlsym` shims.

use std::slice;

use super::registry::{encode_session_packet, register_surface_backend_owned, session_revision};

/// Encode the latest published [`GpuScene`](super::scene::GpuScene) for `session_id` into a newly
/// allocated heap buffer containing a binary `GHFR` v2 packet.
///
/// On success, writes the buffer pointer to `*out_ptr`, writes its byte length to `*out_len`, and
/// returns `true`. The caller MUST release the buffer with [`nsh_ghostty_surface_packet_free`].
///
/// Returns `false` (and leaves outputs untouched or zeroed when non-null) if `out_ptr` or `out_len`
/// is null or no scene has been published for `session_id`.
///
/// # Safety
/// `out_ptr` and `out_len`, when non-null, must be valid, properly aligned writable pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_ghostty_surface_packet_encode(
    session_id: u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> bool {
    if out_ptr.is_null() || out_len.is_null() {
        return false;
    }

    let Some(packet) = encode_session_packet(session_id) else {
        unsafe {
            *out_ptr = std::ptr::null_mut();
            *out_len = 0;
        }
        return false;
    };

    let boxed: Box<[u8]> = packet.into_boxed_slice();
    let len = boxed.len();
    let ptr = Box::into_raw(boxed) as *mut u8;

    unsafe {
        *out_ptr = ptr;
        *out_len = len;
    }
    true
}

/// Free a packet buffer previously returned by [`nsh_ghostty_surface_packet_encode`].
///
/// Passing a null pointer or zero length is a safe no-op.
///
/// # Safety
/// `ptr` and `len` must be the exact values produced by a prior successful call to
/// [`nsh_ghostty_surface_packet_encode`] and must not have been freed already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_ghostty_surface_packet_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    unsafe {
        let slice_ptr = std::ptr::slice_from_raw_parts_mut(ptr, len);
        drop(Box::from_raw(slice_ptr));
    }
}

/// Return the current monotonic frame revision number for `session_id` (`0` if unknown or empty).
///
/// Native hosts (e.g., an iOS `CADisplayLink` or Android `Choreographer` draw loop) can poll this
/// cheap counter and call [`nsh_ghostty_surface_packet_encode`] only when the revision advances.
#[unsafe(no_mangle)]
pub extern "C" fn nsh_ghostty_surface_revision(session_id: u64) -> u64 {
    session_revision(session_id)
}

/// Register a native GPU surface backend identifier (UTF-8, non-empty) from C / C++ / Swift / JNI.
///
/// Returns `true` when `name_ptr` points to a valid non-empty UTF-8 string.
///
/// # Safety
/// `name_ptr` must be valid for reads of `name_len` bytes when `name_len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nsh_ghostty_surface_register_backend(
    name_ptr: *const u8,
    name_len: usize,
) -> bool {
    if name_ptr.is_null() || name_len == 0 || name_len > 256 {
        return false;
    }
    let bytes = unsafe { slice::from_raw_parts(name_ptr, name_len) };
    let Ok(name) = std::str::from_utf8(bytes) else {
        return false;
    };
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    register_surface_backend_owned(trimmed.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::gpu::packet::decode_packet;
    use crate::gpu::registry::{allocate_session, publish_scene, release_session};
    use crate::gpu::scene::{GpuGlyphRun, GpuScene, QUAD_KIND_CURLY_UNDERLINE, QuadInstance};

    #[test]
    fn cabi_packet_encode_decode_free_roundtrip() {
        let sid = allocate_session();
        assert_eq!(nsh_ghostty_surface_revision(sid), 0);

        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 99;
        // No scene yet -> returns false and zeroes out params
        assert!(!unsafe { nsh_ghostty_surface_packet_encode(sid, &mut ptr, &mut len) });
        assert!(ptr.is_null());
        assert_eq!(len, 0);

        let scene = GpuScene {
            revision: 7,
            cols: 40,
            rows: 10,
            width: 336.0,
            height: 196.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.1, 0.12, 0.16, 1.0],
            quads: vec![QuadInstance {
                rect: [8.0, 24.0, 64.0, 3.0],
                color: [1.0, 0.25, 0.25, 1.0],
                kind: QUAD_KIND_CURLY_UNDERLINE,
                params: [1.2, 6.0, 0.0],
            }],
            glyph_runs: vec![GpuGlyphRun {
                col: 0,
                row: 0,
                x: 8.0,
                y: 8.0,
                color: [1.0, 1.0, 1.0, 1.0],
                flags: 1,
                text: "Native GPU!".to_string(),
            }],
            ..Default::default()
        };

        let rev = publish_scene(sid, Arc::new(scene.clone()));
        assert_eq!(rev, 7);
        assert_eq!(nsh_ghostty_surface_revision(sid), 7);

        let ok = unsafe { nsh_ghostty_surface_packet_encode(sid, &mut ptr, &mut len) };
        assert!(ok);
        assert!(!ptr.is_null());
        assert!(len > 64);

        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        let decoded = decode_packet(bytes).expect("C-ABI packet decodes cleanly");
        assert_eq!(decoded, scene);

        unsafe {
            nsh_ghostty_surface_packet_free(ptr, len);
            // Null / zero free must be a safe no-op
            nsh_ghostty_surface_packet_free(std::ptr::null_mut(), 0);
        }

        // Null pointer guards
        assert!(!unsafe { nsh_ghostty_surface_packet_encode(sid, std::ptr::null_mut(), &mut len) });
        assert!(!unsafe { nsh_ghostty_surface_packet_encode(sid, &mut ptr, std::ptr::null_mut()) });

        assert!(release_session(sid));
    }
}
