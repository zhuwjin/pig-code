use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{GitDiffNote, GitFileChange};

/// One daemon-managed Git worktree created under `{data_dir}/worktrees/...`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedWorktree {
    pub id: String,
    pub repo_root: PathBuf,
    pub repo_name: String,
    pub worktree_path: PathBuf,
    pub branch: String,
    pub base_branch: String,
    pub base_sha: String,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
}

/// Live Git inspection snapshot of a [`ManagedWorktree`] relative to its `base_sha`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorktreeStatus {
    pub worktree: ManagedWorktree,
    pub exists: bool,
    pub commits_ahead: usize,
    pub dirty_files: usize,
    #[serde(default)]
    pub diff_files: Vec<GitFileChange>,
}

/// Outcome of merging a [`ManagedWorktree`] branch back into its source repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeMergeResult {
    pub id: String,
    pub merged_branch: String,
    pub target_branch: String,
    pub removed_worktree: bool,
    pub summary: String,
}

/// Single-file diff payload inside a [`ManagedWorktree`] relative to its `base_sha`.
///
/// For normal text files within the inline size budget, `old_content` and `new_content`
/// are populated so the UI can render full-context diffs with real 1-based line numbers
/// and expandable unchanged sections. For oversized files, `diff` carries a truncated
/// unified diff fallback and `note` explains the limitation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeFileDiff {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_content: Option<String>,
    #[serde(default)]
    pub diff: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<GitDiffNote>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_worktree_roundtrips_json() {
        let wt = ManagedWorktree {
            id: "wt-123-fix-bug".into(),
            repo_root: PathBuf::from("/work/pig-code"),
            repo_name: "pig-code".into(),
            worktree_path: PathBuf::from("/data/worktrees/pig-code/wt-123-fix-bug"),
            branch: "pig/fix-bug".into(),
            base_branch: "main".into(),
            base_sha: "abc1234".into(),
            created_at_ms: 1_700_000_000_000,
            session_id: Some("s1".into()),
            bot_id: Some("pig-coder".into()),
        };
        let raw = serde_json::to_string(&wt).expect("serialize worktree");
        let parsed: ManagedWorktree = serde_json::from_str(&raw).expect("deserialize worktree");
        assert_eq!(parsed, wt);
    }
}
