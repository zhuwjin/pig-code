use super::*;

use std::sync::{Arc, Mutex};

type BaselineMap = HashMap<PathBuf, Option<Vec<u8>>>;

/// In-memory session change tracking for diff summaries (`+additions / -deletions`):
///
/// - `originals` is the session-wide first-seen baseline, shared by the parent
///   session and every foreground/background child driver.
/// - `turn_originals` is the per-turn summary scope. Foreground children share
///   the parent's scope (their writes belong to the parent turn summary);
///   detached background children have no turn scope.
pub struct ChangeTracker {
    originals: Arc<Mutex<BaselineMap>>,
    turn_originals: Option<Arc<Mutex<BaselineMap>>>,
}

impl Default for ChangeTracker {
    fn default() -> Self {
        Self {
            originals: Arc::default(),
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
    /// A foreground child driver: shares the session baselines and the parent's
    /// current-turn summary.
    pub fn foreground_child(&self) -> Self {
        Self {
            originals: Arc::clone(&self.originals),
            turn_originals: self.turn_originals.clone(),
        }
    }

    /// A detached background child driver: shares the session baselines only.
    pub fn detached_child(&self) -> Self {
        Self {
            originals: Arc::clone(&self.originals),
            turn_originals: None,
        }
    }
}

/// Read a file's raw bytes through an `ExecutorFileSystem` (None = file does not exist).
fn read_original_bytes_with_fs(
    fs: &dyn crate::job::ExecutorFileSystem,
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

impl ChangeTracker {
    /// Snapshot raw bytes before modification (None = the file did not exist).
    pub fn snapshot(&mut self, path: &Path) -> Result<(), String> {
        self.snapshot_with_fs(&crate::job::LocalFileSystem, path)
    }

    /// Snapshot raw bytes before modification through an [`ExecutorFileSystem`].
    pub fn snapshot_with_fs(
        &mut self,
        fs: &dyn crate::job::ExecutorFileSystem,
        path: &Path,
    ) -> Result<(), String> {
        let path_buf = path.to_path_buf();
        {
            let mut originals = lock(&self.originals);
            if let std::collections::hash_map::Entry::Vacant(entry) =
                originals.entry(path_buf.clone())
            {
                entry.insert(read_original_bytes_with_fs(fs, path)?);
            }
        }
        if let Some(turn_scope) = &self.turn_originals {
            let mut turn = lock(turn_scope);
            if let std::collections::hash_map::Entry::Vacant(entry) = turn.entry(path_buf) {
                entry.insert(read_original_bytes_with_fs(fs, path)?);
            }
        }
        Ok(())
    }

    /// Produce the "original → current" unified diff and added/removed line counts (both sides decoded to the LF view first).
    pub fn diff(&mut self, cwd: &Path, path: &Path) -> Result<FileChange, String> {
        self.diff_with_fs(&crate::job::LocalFileSystem, cwd, path)
    }

    /// Produce the "original → current" unified diff through an [`ExecutorFileSystem`].
    pub fn diff_with_fs(
        &mut self,
        fs: &dyn crate::job::ExecutorFileSystem,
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
        self.take_turn_changes_with_fs(&crate::job::LocalFileSystem, cwd)
    }

    pub fn take_turn_changes_with_fs(
        &mut self,
        fs: &dyn crate::job::ExecutorFileSystem,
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

    /// The session baselines stay shared, foreground children share the
    /// parent's turn scope, and detached children allocate none.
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
            Arc::ptr_eq(&detached.originals, &parent.originals),
            "session baselines stay shared"
        );
        assert!(
            detached.take_turn_changes(Path::new("/tmp")).is_empty(),
            "a detached child has no current-turn summary"
        );
    }
}
