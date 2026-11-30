use super::*;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

type BaselineMap = HashMap<PathBuf, Option<Vec<u8>>>;

/// Session change tracking with one ownership model:
///
/// - `originals` is the session-wide first-seen baseline, shared by the parent
///   session and every foreground/background child driver. The first
///   `snapshot` of a path wins (whatever driver makes it), so the persisted
///   `file_originals` row is always the true earliest value even when a
///   background child and the parent race on the same path.
/// - `dirty` is the shared set of newly inserted baselines awaiting the store.
///   Any driver's gate may drain it; a turn-end drain is the backstop.
/// - `turn_originals` is the turn-summary scope. Foreground children share the
///   parent's scope (their writes belong to the parent turn summary); detached
///   background children have no turn scope at all (their writes are reported
///   via FileChanged, not the parent's current-turn summary), so they never
///   allocate or record an unused map.
pub struct ChangeTracker {
    originals: Arc<Mutex<BaselineMap>>,
    dirty: Arc<Mutex<HashSet<PathBuf>>>,
    turn_originals: Option<Arc<Mutex<BaselineMap>>>,
}

impl Default for ChangeTracker {
    fn default() -> Self {
        Self {
            originals: Arc::default(),
            dirty: Arc::default(),
            turn_originals: Some(Arc::default()),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ChangeTracker {
    /// A foreground child driver: shares the session baselines, the dirty
    /// queue and the parent's current-turn summary.
    pub fn foreground_child(&self) -> Self {
        Self {
            originals: Arc::clone(&self.originals),
            dirty: Arc::clone(&self.dirty),
            turn_originals: self.turn_originals.clone(),
        }
    }

    /// A detached background child driver: shares the session baselines and
    /// the dirty queue only.
    pub fn detached_child(&self) -> Self {
        Self {
            originals: Arc::clone(&self.originals),
            dirty: Arc::clone(&self.dirty),
            turn_originals: None,
        }
    }
}

/// Read a file's raw bytes through an `ExecutorFileSystem` (None = file does not exist).
fn read_original_bytes_with_fs(
    fs: &dyn crate::task::ExecutorFileSystem,
    path: &Path,
) -> Result<Option<Vec<u8>>, String> {
    match fs.read_all(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to read {}: {e}", path.display())),
    }
}

/// Bytes → LF model view: pig_utils text::decode first, falling back to lossy UTF-8 on failure (diff fallback)
pub(crate) fn decoded_view(bytes: &[u8]) -> String {
    match pig_utils::text::decode(bytes) {
        Ok(doc) => doc.text,
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Snapshot persistence encoding prefix: non-UTF-8 bytes cross the String boundary as hexadecimal
const SNAPSHOT_HEX_PREFIX: &str = "pigcode:hex:";

/// Raw bytes → persisted String: valid UTF-8 converts directly; otherwise hex (keeping the store/session signatures unchanged)
pub fn snapshot_to_store(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let mut out = String::with_capacity(SNAPSHOT_HEX_PREFIX.len() + bytes.len() * 2);
            out.push_str(SNAPSHOT_HEX_PREFIX);
            for byte in bytes {
                out.push(
                    char::from_digit((byte >> 4) as u32, 16).expect("0-15 is a valid hex digit"),
                );
                out.push(
                    char::from_digit((byte & 0x0f) as u32, 16).expect("0-15 is a valid hex digit"),
                );
            }
            out
        }
    }
}

/// Persisted String → raw bytes: decode when the hex prefix is present; no prefix = valid UTF-8 stored directly by the writer
/// (snapshot_to_store adds the hex prefix only for non-UTF-8 bytes; UTF-8 originals get no prefix)
pub fn snapshot_from_store(s: &str) -> Vec<u8> {
    let Some(hex) = s.strip_prefix(SNAPSHOT_HEX_PREFIX) else {
        return s.as_bytes().to_vec();
    };
    let digits = hex.as_bytes();
    let mut out = Vec::with_capacity(digits.len() / 2);
    let mut index = 0;
    while index + 1 < digits.len() {
        let high = (digits[index] as char).to_digit(16);
        let low = (digits[index + 1] as char).to_digit(16);
        match (high, low) {
            (Some(high), Some(low)) => out.push(((high << 4) | low) as u8),
            // Invalid hex (corrupted data): truncate as a safety net, never panic
            _ => break,
        }
        index += 2;
    }
    out
}

impl ChangeTracker {
    /// Snapshot raw bytes before modification (None = the file did not exist).
    /// The session baseline is inserted by whichever driver gets here first and
    /// is never re-read afterwards; the turn scope records the pre-write state
    /// only for its first writer.
    pub fn snapshot(&mut self, path: &Path) -> Result<(), String> {
        self.snapshot_with_fs(&crate::task::LocalFileSystem, path)
    }

    /// Snapshot raw bytes before modification through an [`ExecutorFileSystem`].
    pub fn snapshot_with_fs(
        &mut self,
        fs: &dyn crate::task::ExecutorFileSystem,
        path: &Path,
    ) -> Result<(), String> {
        let path_buf = path.to_path_buf();
        let inserted = {
            let mut originals = lock(&self.originals);
            match originals.entry(path_buf.clone()) {
                std::collections::hash_map::Entry::Occupied(_) => false,
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(read_original_bytes_with_fs(fs, path)?);
                    true
                }
            }
        };
        if inserted {
            lock(&self.dirty).insert(path_buf.clone());
        }
        // The first write in this tracker's turn scope records the disk state
        // before that write; concurrent foreground siblings share the scope,
        // so whichever snapshots first supplies the turn-start value. Detached
        // children have no turn scope and stop at the session baselines.
        if let Some(turn_scope) = &self.turn_originals {
            let mut turn = lock(turn_scope);
            if let std::collections::hash_map::Entry::Vacant(entry) = turn.entry(path_buf) {
                entry.insert(read_original_bytes_with_fs(fs, path)?);
            }
        }
        Ok(())
    }

    /// Take the newly inserted baselines awaiting persistence. Shared across
    /// the session and all child drivers: whichever gate drains first persists
    /// them; the turn-end drain is the backstop.
    pub fn take_dirty(&mut self) -> Vec<PathBuf> {
        lock(&self.dirty).drain().collect()
    }

    /// Read a path's original snapshot (a None value = the file did not originally exist; a None return = untracked).
    /// Internal bytes go through snapshot_to_store into a persisted String; the session-side 4MB check logic is unchanged.
    pub fn original(&self, path: &Path) -> Option<Option<String>> {
        lock(&self.originals)
            .get(path)
            .map(|original| original.as_deref().map(snapshot_to_store))
    }

    /// Restore the baseline after restart (from the file_originals table; restored entries are not marked dirty, avoiding write-back).
    /// The persisted String is turned back into bytes via snapshot_from_store.
    pub fn restore(&mut self, entries: Vec<(PathBuf, Option<String>)>) {
        let mut originals = lock(&self.originals);
        for (path, original) in entries {
            originals.insert(path, original.map(|s| snapshot_from_store(&s)));
        }
    }

    /// Produce the "original → current" unified diff and added/removed line counts (both sides decoded to the LF view first).
    pub fn diff(&mut self, cwd: &Path, path: &Path) -> Result<FileChange, String> {
        self.diff_with_fs(&crate::task::LocalFileSystem, cwd, path)
    }

    /// Produce the "original → current" unified diff through an [`ExecutorFileSystem`].
    pub fn diff_with_fs(
        &mut self,
        fs: &dyn crate::task::ExecutorFileSystem,
        cwd: &Path,
        path: &Path,
    ) -> Result<FileChange, String> {
        let original_bytes = lock(&self.originals)
            .get(path)
            .ok_or_else(|| "file not tracked".to_string())?
            .clone()
            .unwrap_or_default();
        let original = decoded_view(&original_bytes);
        let current_bytes = match fs.read_all(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
        };
        let current = decoded_view(&current_bytes);
        let diff = similar::TextDiff::from_lines(&original, &current);
        let mut additions = 0;
        let mut deletions = 0;
        for change in diff.iter_all_changes() {
            match change.tag() {
                similar::ChangeTag::Insert => additions += 1,
                similar::ChangeTag::Delete => deletions += 1,
                _ => {}
            }
        }
        let cwd_canonical = fs.canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let relative = path
            .strip_prefix(&cwd_canonical)
            .or_else(|_| path.strip_prefix(cwd))
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|_| path.to_path_buf());
        let relative = relative.to_string_lossy().replace('\\', "/");
        let unified = diff
            .unified_diff()
            .context_radius(3)
            .header(&format!("a/{relative}"), &format!("b/{relative}"))
            .to_string();
        Ok(FileChange {
            path: relative,
            unified_diff: unified,
            additions,
            deletions,
        })
    }

    /// Compute and clear "this turn's changes": per file, the net diff of "before the first write of this turn → current disk" (LF view).
    /// A zero net delta (reverted to the original within the turn) produces nothing; deleted files produce nothing for now.
    pub fn take_turn_changes(&mut self, cwd: &Path) -> Vec<FileChange> {
        self.take_turn_changes_with_fs(&crate::task::LocalFileSystem, cwd)
    }

    pub fn take_turn_changes_with_fs(
        &mut self,
        fs: &dyn crate::task::ExecutorFileSystem,
        cwd: &Path,
    ) -> Vec<FileChange> {
        let Some(turn_scope) = &self.turn_originals else {
            return Vec::new();
        };
        let entries = {
            let mut turn = lock(turn_scope);
            std::mem::take(&mut *turn)
        };
        let mut changes = Vec::new();
        for (path, before) in entries {
            let before = decoded_view(&before.unwrap_or_default());
            let Ok(current_bytes) = fs.read_all(&path) else {
                continue;
            };
            let current = decoded_view(&current_bytes);
            let change = per_edit_diff(cwd, &path, &before, &current);
            if change.additions == 0 && change.deletions == 0 {
                continue;
            }
            changes.push(change);
        }
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        changes
    }

    /// Revert: write the original bytes back verbatim (byte-exact for GBK/UTF-16/CRLF); newly created files are deleted.
    pub fn revert(&mut self, path: &Path) -> Result<(), CoreError> {
        self.revert_with_fs(&crate::task::LocalFileSystem, path)
    }

    pub fn revert_with_fs(
        &mut self,
        fs: &dyn crate::task::ExecutorFileSystem,
        path: &Path,
    ) -> Result<(), CoreError> {
        let Some(original) = lock(&self.originals).remove(path) else {
            return Err(CoreError::RevertNotModified);
        };
        match original {
            Some(bytes) => fs.write_atomic(path, &bytes).map_err(|e| CoreError::RevertWrite {
                path: path.display().to_string(),
                detail: e.to_string(),
            }),
            None => fs.remove_file(path).map_err(|e| CoreError::RevertDelete {
                path: path.display().to_string(),
                detail: e.to_string(),
            }),
        }
    }

    pub fn tracked_paths(&self) -> Vec<String> {
        lock(&self.originals)
            .keys()
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The session baselines and dirty queue stay shared, foreground children
    /// share the parent's turn scope, and detached children allocate none.
    #[test]
    fn foreground_children_share_the_turn_scope_and_detached_children_skip_it() {
        let parent = ChangeTracker::default();
        let foreground = parent.foreground_child();
        assert!(
            foreground
                .turn_originals
                .as_ref()
                .is_some_and(|scope| Arc::ptr_eq(
                    scope,
                    parent.turn_originals.as_ref().expect("root turn scope")
                )),
            "a foreground child writes into the parent's turn summary"
        );

        let mut detached = parent.detached_child();
        assert!(
            detached.turn_originals.is_none(),
            "a detached child must not allocate an unused turn map"
        );
        assert!(
            Arc::ptr_eq(&detached.originals, &parent.originals)
                && Arc::ptr_eq(&detached.dirty, &parent.dirty),
            "session baselines and the dirty queue stay shared"
        );
        assert!(
            detached.take_turn_changes(Path::new("/tmp")).is_empty(),
            "a detached child has no current-turn summary"
        );
    }
}
