//! Daemon-managed Git worktrees under `{data_dir}/worktrees/{repo}/{id}`.
//!
//! Used by both Project-mode isolated sessions (`Op::NewSession { worktree: true }`)
//! and Bot/Agent-initiated coding tasks (`Worktree` tool) so parallel sessions and
//! background agents can edit, build, and test a repository without mutating the
//! user's primary checkout until reviewed and merged.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use pig_protocol::{GitFileChange, ManagedWorktree, WorktreeMergeResult, WorktreeStatus};

use crate::NoConsoleExt as _;

static WORKTREE_SEQ: AtomicU64 = AtomicU64::new(1);

fn git_cmd(cwd: &Path, disable_hooks: bool) -> Command {
    let mut cmd = Command::new("git");
    cmd.no_console()
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .args(["-c", "core.fsmonitor=false"]);
    if disable_hooks {
        cmd.args([
            "-c",
            if cfg!(windows) {
                "core.hooksPath=NUL"
            } else {
                "core.hooksPath=/dev/null"
            },
        ]);
    }
    cmd
}

fn run_git_read(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_cmd(cwd, true)
        .args(args)
        .output()
        .map_err(|error| format!("failed to spawn git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or_default())
        } else {
            stderr
        })
    }
}

fn run_git_write(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_cmd(cwd, true)
        .args(args)
        .output()
        .map_err(|error| format!("failed to spawn git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("git {} failed", args.first().copied().unwrap_or_default())
        };
        Err(detail)
    }
}

fn sanitize_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        let lowered = ch.to_ascii_lowercase();
        if lowered.is_ascii_alphanumeric() {
            out.push(lowered);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 36 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

/// Resolve the canonical primary Git repository directory containing `path`.
///
/// Works identically whether `path` is inside the primary checkout or inside a
/// linked worktree (so `worktree.list` invoked from an isolated worktree
/// session still matches the parent repository's managed worktrees).
pub fn resolve_repo_root(path: &Path) -> Result<PathBuf, String> {
    if !path.is_dir() {
        return Err(format!("Directory does not exist: {}", path.display()));
    }
    if let Ok(common) = run_git_read(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        let common_path = PathBuf::from(common.trim());
        if common_path.file_name().and_then(|n| n.to_str()) == Some(".git") {
            if let Some(parent) = common_path.parent() {
                if parent.is_dir() {
                    return Ok(pig_utils::paths::normalize_workspace_path(parent));
                }
            }
        }
    }
    let top = run_git_read(path, &["rev-parse", "--show-toplevel"])
        .map_err(|_| format!("{} is not inside a Git repository", path.display()))?;
    let trimmed = top.trim();
    if trimmed.is_empty() {
        return Err(format!("{} is not inside a Git repository", path.display()));
    }
    Ok(pig_utils::paths::normalize_workspace_path(Path::new(
        trimmed,
    )))
}

fn branch_exists(repo_root: &Path, branch: &str) -> bool {
    let ref_name = format!("refs/heads/{branch}");
    git_cmd(repo_root, true)
        .args(["show-ref", "--verify", "--quiet", &ref_name])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn pick_unique_branch(repo_root: &Path, slug: &str) -> String {
    let base = format!("pig/{slug}");
    if !branch_exists(repo_root, &base) {
        return base;
    }
    for n in 2..=999 {
        let candidate = format!("pig/{slug}-{n}");
        if !branch_exists(repo_root, &candidate) {
            return candidate;
        }
    }
    format!("pig/{slug}-{}", crate::bots::now_ms())
}

/// Create a new daemon-managed Git worktree under `{data_dir}/worktrees/{repo}/{id}`.
pub fn create_worktree(
    data_dir: &Path,
    repo_path: &Path,
    task_hint: Option<&str>,
    base_ref: Option<&str>,
    session_id: Option<&str>,
    bot_id: Option<&str>,
) -> Result<ManagedWorktree, String> {
    let repo_root = resolve_repo_root(repo_path)?;
    let repo_name = repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "repo".to_string());
    let repo_slug = sanitize_slug(&repo_name, "repo");

    let base_ref_trimmed = base_ref.map(str::trim).filter(|s| !s.is_empty());
    let base_branch = if let Some(explicit) = base_ref_trimmed {
        explicit.to_string()
    } else {
        run_git_read(&repo_root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "HEAD".to_string())
    };
    let rev_spec = format!("{}^{{commit}}", base_ref_trimmed.unwrap_or("HEAD"));
    let base_sha = run_git_read(
        &repo_root,
        &["rev-parse", "--verify", "--end-of-options", &rev_spec],
    )
    .map_err(|error| {
        format!(
            "Cannot create worktree for {}: repository has no resolvable commit ({error})",
            repo_root.display()
        )
    })?
    .trim()
    .to_string();

    let now_ms = crate::bots::now_ms();
    let seq = WORKTREE_SEQ.fetch_add(1, Ordering::Relaxed);
    let slug = sanitize_slug(task_hint.unwrap_or("task"), "task");
    let id = format!("wt-{}-{seq}-{slug}", now_ms / 1000);
    let branch = pick_unique_branch(&repo_root, &slug);

    let parent_dir = data_dir.join("worktrees").join(&repo_slug);
    std::fs::create_dir_all(&parent_dir).map_err(|error| {
        format!(
            "Failed to create worktrees directory {}: {error}",
            parent_dir.display()
        )
    })?;
    let raw_worktree_path = parent_dir.join(&id);
    let worktree_str = raw_worktree_path.to_string_lossy().to_string();

    if let Err(error) = run_git_write(
        &repo_root,
        &["worktree", "add", "-b", &branch, &worktree_str, &base_sha],
    ) {
        let _ = std::fs::remove_dir_all(&raw_worktree_path);
        return Err(format!("Failed to create Git worktree: {error}"));
    }

    let worktree_path = pig_utils::paths::normalize_workspace_path(&raw_worktree_path);
    Ok(ManagedWorktree {
        id,
        repo_root,
        repo_name,
        worktree_path,
        branch,
        base_branch,
        base_sha,
        created_at_ms: now_ms,
        session_id: session_id.map(str::to_string),
        bot_id: bot_id.map(str::to_string),
    })
}

/// Inspect live status of a [`ManagedWorktree`]: commits ahead, dirty count,
/// and combined file diff summary against `base_sha`.
pub fn inspect_worktree(wt: &ManagedWorktree) -> WorktreeStatus {
    if !wt.worktree_path.is_dir() {
        return WorktreeStatus {
            worktree: wt.clone(),
            exists: false,
            commits_ahead: 0,
            dirty_files: 0,
            diff_files: Vec::new(),
        };
    }

    let range = format!("{}..HEAD", wt.base_sha);
    let commits_ahead = run_git_read(&wt.worktree_path, &["rev-list", "--count", &range])
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);

    let porcelain = run_git_read(&wt.worktree_path, &["status", "--porcelain"]).unwrap_or_default();
    let dirty_files = porcelain.lines().filter(|l| !l.trim().is_empty()).count();

    let mut diff_files = Vec::new();
    if let Ok(numstat) = run_git_read(&wt.worktree_path, &["diff", "--numstat", &wt.base_sha]) {
        let statuses = run_git_read(&wt.worktree_path, &["diff", "--name-status", &wt.base_sha])
            .unwrap_or_default();
        let status_map: std::collections::HashMap<String, String> = statuses
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let code = parts.next()?.trim();
                let path = parts.next_back()?.trim();
                Some((
                    path.to_string(),
                    code.chars().next().unwrap_or('M').to_string(),
                ))
            })
            .collect();
        for line in numstat.lines() {
            let mut parts = line.split('\t');
            let Some(add_raw) = parts.next() else {
                continue;
            };
            let Some(del_raw) = parts.next() else {
                continue;
            };
            let Some(path) = parts.next_back() else {
                continue;
            };
            let additions = add_raw.parse::<u32>().unwrap_or(0);
            let deletions = del_raw.parse::<u32>().unwrap_or(0);
            let status = status_map
                .get(path)
                .cloned()
                .unwrap_or_else(|| "M".to_string());
            diff_files.push(GitFileChange {
                path: path.to_string(),
                additions,
                deletions,
                status,
            });
        }
    }

    if let Ok(untracked) = run_git_read(
        &wt.worktree_path,
        &["ls-files", "--others", "--exclude-standard"],
    ) {
        for rel in untracked.lines().map(str::trim).filter(|s| !s.is_empty()) {
            if diff_files.iter().any(|item| item.path == rel) {
                continue;
            }
            let full = wt.worktree_path.join(rel);
            let additions = std::fs::read_to_string(&full)
                .map(|content| content.lines().count() as u32)
                .unwrap_or(0);
            diff_files.push(GitFileChange {
                path: rel.to_string(),
                additions,
                deletions: 0,
                status: "?".to_string(),
            });
        }
    }

    WorktreeStatus {
        worktree: wt.clone(),
        exists: true,
        commits_ahead,
        dirty_files,
        diff_files,
    }
}

fn ensure_worktree_committed(wt: &ManagedWorktree, commit_message: Option<&str>) -> Result<(), String> {
    let status = run_git_read(&wt.worktree_path, &["status", "--porcelain"])?;
    if status.trim().is_empty() {
        return Ok(());
    }
    run_git_write(&wt.worktree_path, &["add", "-A"])?;
    let message = commit_message
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("chore(worktree): apply changes from {}", wt.branch));

    let has_name = run_git_read(&wt.worktree_path, &["config", "--get", "user.name"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_email = run_git_read(&wt.worktree_path, &["config", "--get", "user.email"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    let mut args: Vec<&str> = Vec::new();
    if !has_name {
        args.extend(["-c", "user.name=Pig Code"]);
    }
    if !has_email {
        args.extend(["-c", "user.email=pig-code@local"]);
    }
    args.extend(["commit", "-m", &message]);
    run_git_write(&wt.worktree_path, &args)?;
    Ok(())
}

/// Merge a managed worktree's branch back into its source repository's active
/// branch. Automatically commits uncommitted changes inside the worktree first,
/// refuses to merge into a dirty primary checkout, aborts cleanly on merge
/// conflict, and optionally removes the worktree and branch after a clean merge.
pub fn merge_worktree(
    wt: &ManagedWorktree,
    commit_message: Option<&str>,
    cleanup_after_merge: bool,
) -> Result<WorktreeMergeResult, String> {
    if !wt.worktree_path.is_dir() {
        return Err(format!(
            "Worktree directory no longer exists: {}",
            wt.worktree_path.display()
        ));
    }
    if !wt.repo_root.is_dir() {
        return Err(format!(
            "Source repository directory no longer exists: {}",
            wt.repo_root.display()
        ));
    }

    ensure_worktree_committed(wt, commit_message)?;

    let main_dirty = run_git_read(&wt.repo_root, &["status", "--porcelain", "--untracked-files=no"])?;
    if !main_dirty.trim().is_empty() {
        return Err(
            "Source repository has uncommitted tracked changes; commit or stash them before merging this worktree."
                .to_string(),
        );
    }

    let target_branch = run_git_read(&wt.repo_root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| wt.base_branch.clone());

    let has_name = run_git_read(&wt.repo_root, &["config", "--get", "user.name"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_email = run_git_read(&wt.repo_root, &["config", "--get", "user.email"])
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let mut merge_args: Vec<&str> = Vec::new();
    if !has_name {
        merge_args.extend(["-c", "user.name=Pig Code"]);
    }
    if !has_email {
        merge_args.extend(["-c", "user.email=pig-code@local"]);
    }
    merge_args.extend(["merge", "--no-edit", &wt.branch]);

    let summary = match run_git_write(&wt.repo_root, &merge_args) {
        Ok(out) => {
            let trimmed = out.trim();
            if trimmed.is_empty() {
                format!("Merged {} into {}", wt.branch, target_branch)
            } else {
                trimmed.to_string()
            }
        }
        Err(error) => {
            let _ = run_git_write(&wt.repo_root, &["merge", "--abort"]);
            return Err(format!(
                "Merge conflict merging {} into {} (merge aborted cleanly, source repo untouched): {error}",
                wt.branch, target_branch
            ));
        }
    };

    let mut removed_worktree = false;
    if cleanup_after_merge {
        discard_worktree(wt, true)?;
        removed_worktree = true;
    }

    Ok(WorktreeMergeResult {
        id: wt.id.clone(),
        merged_branch: wt.branch.clone(),
        target_branch,
        removed_worktree,
        summary,
    })
}

/// Remove a managed worktree from disk and prune Git metadata, optionally
/// force-deleting its branch as well.
pub fn discard_worktree(wt: &ManagedWorktree, delete_branch: bool) -> Result<(), String> {
    let wt_str = wt.worktree_path.to_string_lossy().to_string();
    if wt.repo_root.is_dir() {
        let remove_res = run_git_write(&wt.repo_root, &["worktree", "remove", "--force", &wt_str]);
        if remove_res.is_err() && wt.worktree_path.exists() {
            let _ = std::fs::remove_dir_all(&wt.worktree_path);
        }
        let _ = run_git_write(&wt.repo_root, &["worktree", "prune"]);
        if delete_branch && branch_exists(&wt.repo_root, &wt.branch) {
            let _ = run_git_write(&wt.repo_root, &["branch", "-D", &wt.branch]);
        }
    } else if wt.worktree_path.exists() {
        std::fs::remove_dir_all(&wt.worktree_path)
            .map_err(|error| format!("Failed to delete worktree directory: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_repo(prefix: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "pig-worktree-{prefix}-{}-{}",
            std::process::id(),
            crate::bots::now_ms()
        ));
        let repo = root.join("repo");
        let data = root.join("data");
        std::fs::create_dir_all(&repo).expect("create repo dir");
        std::fs::create_dir_all(&data).expect("create data dir");
        run_git_write(&repo, &["init", "-b", "main"]).expect("git init");
        run_git_write(&repo, &["config", "user.name", "Test User"]).expect("user.name");
        run_git_write(&repo, &["config", "user.email", "test@example.com"]).expect("user.email");
        run_git_write(&repo, &["config", "core.autocrlf", "false"]).expect("autocrlf");
        std::fs::write(repo.join("README.md"), "initial\n").expect("write readme");
        run_git_write(&repo, &["add", "."]).expect("git add");
        run_git_write(&repo, &["commit", "-m", "init"]).expect("git commit");
        (root, repo, data)
    }

    #[test]
    fn create_inspect_merge_and_cleanup_worktree_end_to_end() {
        let (root, repo, data) = init_temp_repo("merge");
        let wt = create_worktree(&data, &repo, Some("add feature"), None, Some("s1"), Some("pig-coder"))
            .expect("create worktree");
        assert!(wt.worktree_path.is_dir());
        assert_eq!(wt.branch, "pig/add-feature");
        assert_eq!(wt.base_branch, "main");
        assert_eq!(
            resolve_repo_root(&wt.worktree_path).expect("linked worktree resolves to primary repo"),
            wt.repo_root
        );

        // Edit inside the isolated worktree; primary repo must remain untouched.
        std::fs::write(wt.worktree_path.join("feature.txt"), "hello\nworld\n").expect("write file");
        assert!(!repo.join("feature.txt").exists());

        let status = inspect_worktree(&wt);
        assert!(status.exists);
        assert_eq!(status.dirty_files, 1);
        assert!(status.diff_files.iter().any(|f| f.path == "feature.txt" && f.additions == 2));

        // Merge back into main and clean up.
        let merged = merge_worktree(&wt, Some("feat: add feature file"), true).expect("merge");
        assert!(merged.removed_worktree);
        assert_eq!(merged.target_branch, "main");
        assert!(!wt.worktree_path.exists());
        assert_eq!(
            std::fs::read_to_string(repo.join("feature.txt")).expect("merged file"),
            "hello\nworld\n"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_conflict_aborts_cleanly_leaving_source_repo_intact() {
        let (root, repo, data) = init_temp_repo("conflict");
        let wt = create_worktree(&data, &repo, Some("edit readme"), None, None, None)
            .expect("create worktree");

        // Conflicting edits on README.md in both main and worktree.
        std::fs::write(repo.join("README.md"), "main change\n").expect("edit main");
        run_git_write(&repo, &["add", "README.md"]).expect("stage main");
        run_git_write(&repo, &["commit", "-m", "main edit"]).expect("commit main");

        std::fs::write(wt.worktree_path.join("README.md"), "worktree change\n").expect("edit wt");

        let err = merge_worktree(&wt, None, true).expect_err("expected merge conflict");
        assert!(err.contains("Merge conflict"), "unexpected error: {err}");
        // Source repo must stay clean after auto-abort.
        assert_eq!(
            std::fs::read_to_string(repo.join("README.md")).expect("main intact"),
            "main change\n"
        );
        let main_status = run_git_read(&repo, &["status", "--porcelain"]).expect("status");
        assert!(main_status.trim().is_empty(), "main should be clean: {main_status}");

        discard_worktree(&wt, true).expect("discard worktree");
        assert!(!wt.worktree_path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
