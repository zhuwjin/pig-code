//! Bridge crate for NSH 0.10.0 OTA extension management.
//!
//! 1. Unifies `nsh-engine/updater` into the generated runner workspace so
//!    `UpdaterOverNetwork::host_profile` reports the host's real linked parts
//!    and native modules (upstream NSH 0.10.0 workaround).
//! 2. Exposes `removeExtension(id)` to delete an installed `.nshpkg` extension
//!    from `<data_dir>/updates/extensions/<id>` and clear its accepted build
//!    entry in `<data_dir>/updates/trust/nsh-trust.json` so it can be cleanly
//!    reinstalled later.

use std::fs;
use std::path::Path;

use nsh_core::prelude::*;

fn is_valid_extension_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

fn remove_extension_under(data_dir: &Path, id: &str) -> Result<bool, String> {
    if !is_valid_extension_id(id) {
        return Err(format!("invalid extension id: {id}"));
    }

    let updates_dir = data_dir.join("updates");
    let ext_dir = updates_dir.join("extensions").join(id);
    let mut removed = false;

    if ext_dir.exists() {
        fs::remove_dir_all(&ext_dir)
            .map_err(|err| format!("failed to remove extension directory: {err}"))?;
        removed = true;
    }

    let trust_path = updates_dir.join("trust").join("nsh-trust.json");
    if trust_path.is_file() {
        let raw = fs::read_to_string(&trust_path)
            .map_err(|err| format!("failed to read trust store: {err}"))?;
        if let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(builds) = json.get_mut("builds").and_then(|v| v.as_object_mut())
            && builds.remove(id).is_some()
        {
            let updated = serde_json::to_string_pretty(&json)
                .map_err(|err| format!("failed to serialize trust store: {err}"))?;
            fs::write(&trust_path, updated)
                .map_err(|err| format!("failed to update trust store: {err}"))?;
            removed = true;
        }
    }

    Ok(removed)
}

/// Native helpers for managing locally installed `.nshpkg` UI extensions.
#[module]
pub struct ExtensionStorage;

#[module]
impl ExtensionStorage {
    /// Removes an installed `.nshpkg` extension directory and clears its
    /// accepted build entry from `nsh-trust.json` so it can be reinstalled.
    pub fn remove_extension(id: String) -> Result<bool, String> {
        let Some(data_dir) = nsh_core::data_dir() else {
            return Ok(false);
        };
        remove_extension_under(&data_dir, &id)
    }
}

#[native_module("pig-nsh-updater-fix")]
fn native_exports(registry: &mut Registry) {
    registry.module::<ExtensionStorage>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_extension_ids_strictly() {
        assert!(is_valid_extension_id("com.pigcode.ext.a2ui"));
        assert!(is_valid_extension_id("com.pigcode.ext.token-stats"));
        assert!(!is_valid_extension_id(""));
        assert!(!is_valid_extension_id(".."));
        assert!(!is_valid_extension_id("../escape"));
        assert!(!is_valid_extension_id("a/b"));
        assert!(!is_valid_extension_id("a\\b"));
        assert!(!is_valid_extension_id(".hidden"));
    }

    #[test]
    fn removes_extension_dir_and_trust_build_entry() {
        let root = std::env::temp_dir().join(format!(
            "pig-nsh-updater-fix-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);

        let ext_dir = root.join("updates").join("extensions").join("com.pigcode.ext.demo");
        let trust_dir = root.join("updates").join("trust");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::create_dir_all(&trust_dir).unwrap();
        fs::write(ext_dir.join("current.nshpkg"), b"pkg").unwrap();
        fs::write(
            trust_dir.join("nsh-trust.json"),
            r#"{"revocations":null,"builds":{"com.pigcode.ext.demo":3,"com.pigcode.ext.other":2}}"#,
        )
        .unwrap();

        assert!(remove_extension_under(&root, "com.pigcode.ext.demo").unwrap());
        assert!(!ext_dir.exists());

        let updated: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(trust_dir.join("nsh-trust.json")).unwrap(),
        )
        .unwrap();
        assert!(updated["builds"].get("com.pigcode.ext.demo").is_none());
        assert_eq!(updated["builds"]["com.pigcode.ext.other"], 2);

        let _ = fs::remove_dir_all(&root);
    }
}
