//! Daemon-managed Git worktrees under `{data_dir}/worktrees/{repo}/{id}`.
//!
//! Used by both Project-mode isolated sessions (`Op::NewSession { worktree: true }`)
//! and Bot/Agent-initiated coding tasks (`Worktree` tool) so parallel sessions and
//! background agents can edit, build, and test a repository without mutating the
//! user's primary checkout until reviewed and merged.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use pig_protocol::{
    GitDiffNote, GitFileChange, ManagedWorktree, WorktreeFileDiff, WorktreeIncludeReport,
    WorktreeMergeResult, WorktreePruneResult, WorktreeStatus,
};

use crate::NoConsoleExt as _;

pub const WORKTREE_INCLUDE_FILE: &str = ".worktreeinclude";
pub const DEFAULT_MAX_INCLUDE_COPY_BYTES: u64 = 256 * 1024 * 1024;
pub const DEFAULT_MAX_INCLUDE_COPY_FILES: usize = 5_000;
const MAX_DISK_WALK_ENTRIES: usize = 50_000;

static WORKTREE_SEQ: AtomicU64 = AtomicU64::new(1);

fn canonicalize_existing(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    {
        dunce::canonicalize(path)
    }
    #[cfg(not(windows))]
    {
        std::fs::canonicalize(path)
    }
}

fn validate_include_rel_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Err("empty include path".into());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(format!("absolute path `{trimmed}` is not allowed in {WORKTREE_INCLUDE_FILE}"));
    }
    let rel = PathBuf::from(trimmed);
    if rel.is_absolute() {
        return Err(format!("absolute path `{trimmed}` is not allowed in {WORKTREE_INCLUDE_FILE}"));
    }
    let mut cleaned = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                if seg == ".git" {
                    return Err(format!("`.git` path `{trimmed}` is not allowed in {WORKTREE_INCLUDE_FILE}"));
                }
                cleaned.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "path traversal or rooted path `{trimmed}` is not allowed in {WORKTREE_INCLUDE_FILE}"
                ));
            }
        }
    }
    if cleaned.as_os_str().is_empty() {
        return Err("empty include path".into());
    }
    Ok(cleaned)
}

fn create_zero_copy_link(src: &Path, dst: &Path, is_dir: bool) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create parent directory {}: {e}", parent.display()))?;
    }
    #[cfg(unix)]
    {
        let _ = is_dir;
        std::os::unix::fs::symlink(src, dst)
            .map_err(|e| format!("symlink {} -> {} failed: {e}", dst.display(), src.display()))
    }
    #[cfg(windows)]
    {
        if is_dir {
            // Directory junctions on Windows do not require admin privileges or Developer Mode.
            // Reject paths with cmd.exe metacharacters before invoking `cmd /C mklink /J`.
            let dst_str = dst.to_string_lossy();
            let src_str = src.to_string_lossy();
            let has_cmd_meta = |s: &str| {
                s.chars()
                    .any(|c| matches!(c, '&' | '%' | '^' | '|' | '<' | '>' | '"' | '\r' | '\n'))
            };
            if !has_cmd_meta(&dst_str) && !has_cmd_meta(&src_str) {
                if let Ok(out) = Command::new("cmd")
                    .no_console()
                    .args(["/C", "mklink", "/J"])
                    .arg(dst)
                    .arg(src)
                    .output()
                {
                    if out.status.success() {
                        return Ok(());
                    }
                }
            }
            std::os::windows::fs::symlink_dir(src, dst).map_err(|e| {
                format!(
                    "junction/symlink_dir {} -> {} failed: {e}",
                    dst.display(),
                    src.display(),
                )
            })
        } else {
            std::fs::hard_link(src, dst)
                .or_else(|_| std::os::windows::fs::symlink_file(src, dst))
                .map_err(|e| {
                    format!(
                        "hard_link/symlink_file {} -> {} failed: {e}",
                        dst.display(),
                        src.display()
                    )
                })
        }
    }
}

fn copy_entry_bounded(
    src: &Path,
    dst: &Path,
    max_bytes: u64,
    max_files: usize,
    report: &mut WorktreeIncludeReport,
) {
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
    let mut byte_budget_warned = false;
    while let Some((cur_src, cur_dst)) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&cur_src) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            report.warnings.push(format!(
                "Skipped symlink `{}` during bounded copy; prefix with `link:` to share links explicitly.",
                cur_src.display()
            ));
            continue;
        }
        if meta.is_dir() {
            if let Err(err) = std::fs::create_dir_all(&cur_dst) {
                report.warnings.push(format!(
                    "Failed to create directory `{}`: {err}",
                    cur_dst.display()
                ));
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&cur_src) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name == ".git" {
                    continue;
                }
                stack.push((entry.path(), cur_dst.join(name)));
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        if cur_dst.exists() {
            continue;
        }
        let file_len = meta.len();
        if report.copied_files + 1 > max_files {
            report.warnings.push(format!(
                "Reached {WORKTREE_INCLUDE_FILE} file count cap ({max_files}); skipped `{}`.",
                cur_src.display()
            ));
            return;
        }
        if report.copied_bytes.saturating_add(file_len) > max_bytes {
            if !byte_budget_warned {
                byte_budget_warned = true;
                report.warnings.push(format!(
                    "Reached {WORKTREE_INCLUDE_FILE} byte budget ({max_bytes} B); skipped `{}` and any larger remaining files.",
                    cur_src.display()
                ));
            }
            continue;
        }
        if let Some(parent) = cur_dst.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            report.warnings.push(format!(
                "Failed to create parent `{}`: {err}",
                parent.display()
            ));
            continue;
        }
        match std::fs::copy(&cur_src, &cur_dst) {
            Ok(copied) => {
                report.copied_files += 1;
                report.copied_bytes = report.copied_bytes.saturating_add(copied);
            }
            Err(err) => {
                report.warnings.push(format!(
                    "Failed to copy `{}`: {err}",
                    cur_src.display()
                ));
            }
        }
    }
}

/// Apply repository-level `.worktreeinclude` rules to a freshly created worktree.
///
/// Each non-comment line specifies a repository-relative path:
/// - `<rel-path>` copies the file or directory subject to `max_copy_bytes` / `max_copy_files`.
/// - `link:<rel-path>` creates a zero-copy symlink (Unix) or directory junction / hard link (Windows).
pub fn apply_worktree_include(
    repo_root: &Path,
    worktree_path: &Path,
    max_copy_bytes: u64,
    max_copy_files: usize,
) -> WorktreeIncludeReport {
    let mut report = WorktreeIncludeReport::default();
    let include_file = repo_root.join(WORKTREE_INCLUDE_FILE);
    let Ok(raw) = std::fs::read_to_string(&include_file) else {
        return report;
    };
    let Ok(canon_repo) = canonicalize_existing(repo_root) else {
        return report;
    };

    let mut applied_paths: Vec<PathBuf> = Vec::new();
    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (is_link, path_spec) = if let Some(rest) = trimmed.strip_prefix("link:") {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        let rel = match validate_include_rel_path(path_spec) {
            Ok(rel) => rel,
            Err(err) => {
                report.warnings.push(err);
                continue;
            }
        };
        let src = repo_root.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&src) else {
            continue;
        };
        if let Ok(canon_src) = canonicalize_existing(&src)
            && !canon_src.starts_with(&canon_repo)
        {
            report.warnings.push(format!(
                "Skipped `{}` because its resolved target escapes the repository root.",
                rel.display()
            ));
            continue;
        }
        let dst = worktree_path.join(&rel);
        if dst.exists() || std::fs::symlink_metadata(&dst).is_ok() {
            continue;
        }
        if is_link {
            let target_is_dir = std::fs::metadata(&src).map(|m| m.is_dir()).unwrap_or(meta.is_dir());
            match create_zero_copy_link(&src, &dst, target_is_dir) {
                Ok(()) => {
                    report.linked_entries += 1;
                    applied_paths.push(rel);
                }
                Err(err) => {
                    // On Windows cross-drive files (or without Developer Mode), fall back
                    // cleanly to a bounded copy instead of failing to materialize the entry.
                    if !target_is_dir {
                        let before_files = report.copied_files;
                        copy_entry_bounded(&src, &dst, max_copy_bytes, max_copy_files, &mut report);
                        if report.copied_files > before_files || dst.exists() {
                            applied_paths.push(rel);
                        } else {
                            report.warnings.push(err);
                        }
                    } else {
                        report.warnings.push(err);
                    }
                }
            }
        } else {
            let before_files = report.copied_files;
            copy_entry_bounded(&src, &dst, max_copy_bytes, max_copy_files, &mut report);
            if report.copied_files > before_files || dst.exists() {
                applied_paths.push(rel);
            }
        }
    }
    exclude_included_paths_from_git(worktree_path, &applied_paths);
    report
}

/// Ensure untracked, non-ignored paths copied or linked via `.worktreeinclude`
/// (such as `.env.local`) are excluded from Git so `git add -A` during worktree
/// merge never accidentally commits local secrets or build caches.
fn exclude_included_paths_from_git(worktree_path: &Path, applied_paths: &[PathBuf]) {
    if applied_paths.is_empty() || !worktree_path.join(".git").exists() {
        return;
    }
    let Ok(exclude_raw) = run_git_read(worktree_path, &["rev-parse", "--git-path", "info/exclude"])
    else {
        return;
    };
    let trimmed = exclude_raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let exclude_path = {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else {
            worktree_path.join(p)
        }
    };
    let existing = std::fs::read_to_string(&exclude_path).unwrap_or_default();
    let mut existing_lines: HashSet<String> = existing
        .lines()
        .map(|line| line.trim().to_string())
        .collect();
    let mut additions = Vec::new();
    for rel in applied_paths {
        let posix = rel.to_string_lossy().replace('\\', "/");
        if posix.is_empty() {
            continue;
        }
        let tracked = git_cmd(worktree_path, true)
            .args(["ls-files", "--error-unmatch", "--", &posix])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if tracked {
            continue;
        }
        let ignored = git_cmd(worktree_path, true)
            .args(["check-ignore", "-q", "--", &posix])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ignored {
            continue;
        }
        let pattern = format!("/{posix}");
        if existing_lines.insert(pattern.clone()) {
            additions.push(pattern);
        }
    }
    if additions.is_empty() {
        return;
    }
    if let Some(parent) = exclude_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    if !updated.contains("# pig-code .worktreeinclude") {
        updated.push_str("# pig-code .worktreeinclude\n");
    }
    for pattern in additions {
        updated.push_str(&pattern);
        updated.push('\n');
    }
    let _ = std::fs::write(&exclude_path, updated);
}

/// Compute approximate disk usage of a worktree directory in bytes without
/// following symlinks or directory junctions.
pub fn compute_dir_disk_bytes(root: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut visited: usize = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_DISK_WALK_ENTRIES {
                return total;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if entry.file_name() == ".git" {
                    continue;
                }
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn is_merged_into_base(wt: &ManagedWorktree, commits_ahead: usize) -> bool {
    if commits_ahead == 0 {
        return true;
    }
    let target = wt.base_branch.trim();
    if target.is_empty() || target == "HEAD" {
        return false;
    }
    let Ok(out) = git_cmd(&wt.worktree_path, true)
        .args(["merge-base", "--is-ancestor", "HEAD", target])
        .output()
    else {
        return false;
    };
    out.status.success()
}

/// Safely prune managed worktrees that are either already missing on disk or
/// cleanly merged back into their base branch (`dirty_files == 0 && merged_into_base`).
/// Worktrees owned by active (non-archived) sessions, unmerged worktrees, and dirty
/// worktrees are never deleted and are reported separately.
pub fn prune_worktrees(
    worktrees: &[ManagedWorktree],
    delete_branches: bool,
) -> WorktreePruneResult {
    prune_worktrees_excluding(worktrees, delete_branches, &HashSet::new())
}

/// Like [`prune_worktrees`], but protects any existing worktree whose `session_id`
/// appears in `active_session_ids` (for example, a freshly created isolated session
/// that has 0 commits ahead and 0 dirty files so far).
pub fn prune_worktrees_excluding(
    worktrees: &[ManagedWorktree],
    delete_branches: bool,
    active_session_ids: &HashSet<String>,
) -> WorktreePruneResult {
    let mut result = WorktreePruneResult::default();
    for wt in worktrees {
        let status = inspect_worktree(wt);
        if !status.exists {
            match discard_worktree(wt, delete_branches) {
                Ok(()) => result.removed_ids.push(wt.id.clone()),
                Err(err) => result.skipped_errors.push(format!("{}: {err}", wt.branch)),
            }
            continue;
        }
        if wt
            .session_id
            .as_deref()
            .is_some_and(|sid| active_session_ids.contains(sid))
        {
            result.skipped_active_ids.push(wt.id.clone());
            continue;
        }
        if status.dirty_files > 0 {
            result.skipped_dirty_ids.push(wt.id.clone());
            continue;
        }
        if !status.merged_into_base {
            result.skipped_unmerged_ids.push(wt.id.clone());
            continue;
        }
        match discard_worktree(wt, delete_branches) {
            Ok(()) => {
                result.reclaimed_bytes = result.reclaimed_bytes.saturating_add(status.disk_bytes);
                result.removed_ids.push(wt.id.clone());
            }
            Err(err) => {
                result.skipped_errors.push(format!("{}: {err}", wt.branch));
            }
        }
    }
    result
}

fn git_cmd(cwd: &Path, disable_hooks: bool) -> Command {
    let mut cmd = Command::new("git");
    cmd.no_console()
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .args(["-c", "core.fsmonitor=false", "-c", "core.longpaths=true"]);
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

fn run_git_read_bytes(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_cmd(cwd, true)
        .args(args)
        .output()
        .map_err(|error| format!("failed to spawn git: {error}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or_default())
        } else {
            stderr
        })
    }
}

fn run_git_read(cwd: &Path, args: &[&str]) -> Result<String, String> {
    run_git_read_bytes(cwd, args).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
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

fn prune_stale_worktrees(repo_root: &Path) {
    let _ = run_git_write(repo_root, &["worktree", "prune"]);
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

    prune_stale_worktrees(&repo_root);
    if let Err(error) = run_git_write(
        &repo_root,
        &["worktree", "add", "-b", &branch, &worktree_str, &base_sha],
    ) {
        let _ = std::fs::remove_dir_all(&raw_worktree_path);
        return Err(format!("Failed to create Git worktree: {error}"));
    }

    let worktree_path = pig_utils::paths::normalize_workspace_path(&raw_worktree_path);
    let include_report = apply_worktree_include(
        &repo_root,
        &worktree_path,
        DEFAULT_MAX_INCLUDE_COPY_BYTES,
        DEFAULT_MAX_INCLUDE_COPY_FILES,
    );
    for warning in &include_report.warnings {
        tracing::warn!(worktree = %worktree_path.display(), "{warning}");
    }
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
            disk_bytes: 0,
            merged_into_base: false,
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

    let disk_bytes = compute_dir_disk_bytes(&wt.worktree_path);
    let merged_into_base = is_merged_into_base(wt, commits_ahead);

    WorktreeStatus {
        worktree: wt.clone(),
        exists: true,
        commits_ahead,
        dirty_files,
        diff_files,
        disk_bytes,
        merged_into_base,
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
        .map_err(|error| format!("Failed to inspect source repository branch: {error}"))?;
    if target_branch == "HEAD" {
        return Err(format!(
            "Source repository is in detached HEAD state; check out `{}` before merging `{}`.",
            wt.base_branch, wt.branch
        ));
    }
    let expected_base = wt.base_branch.trim();
    if !expected_base.is_empty() && expected_base != "HEAD" && target_branch != expected_base {
        return Err(format!(
            "Source repository is currently on branch `{target_branch}`, expected `{expected_base}`. Switch back to `{expected_base}` before merging `{}`.",
            wt.branch
        ));
    }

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

/// Return `true` when `path` is inside a Git working tree.
pub fn is_git_repo(path: &Path) -> bool {
    resolve_repo_root(path).is_ok()
}

/// Result of preparing or reusing a deterministic task-scoped Git worktree.
#[derive(Clone, Debug)]
pub struct PreparedTaskWorktree {
    pub worktree: ManagedWorktree,
    /// Effective working directory inside the worktree (preserving monorepo subdirectory if `repo_path` was a subdir).
    pub cwd: PathBuf,
    /// `true` when an existing worktree directory for this task was reused.
    pub reused: bool,
}

/// Resolve the effective working directory inside `worktree_path`, preserving
/// any monorepo subdirectory offset of `requested_path` relative to `repo_root`.
pub fn resolve_worktree_subdir_path(
    repo_root: &Path,
    requested_path: &Path,
    worktree_path: &Path,
) -> PathBuf {
    let subdir = resolve_worktree_subdir(repo_root, requested_path);
    if subdir.as_os_str().is_empty() {
        worktree_path.to_path_buf()
    } else {
        let candidate = worktree_path.join(&subdir);
        if candidate.is_dir() {
            candidate
        } else {
            worktree_path.to_path_buf()
        }
    }
}

fn resolve_worktree_subdir(repo_root: &Path, requested_path: &Path) -> PathBuf {
    let normalized_req = pig_utils::paths::normalize_workspace_path(requested_path);
    if let Ok(rel) = normalized_req.strip_prefix(repo_root) {
        if !rel.as_os_str().is_empty() {
            return rel.to_path_buf();
        }
    }
    if let Ok(prefix) = run_git_read(requested_path, &["rev-parse", "--show-prefix"]) {
        let trimmed = prefix.trim().trim_matches('/');
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    PathBuf::new()
}

fn task_worktree_slug(task_number: u32, task_id: &str) -> String {
    if task_number > 0 {
        format!("task-{task_number}")
    } else {
        let short = sanitize_slug(task_id, "task");
        let clipped: String = short.chars().take(16).collect();
        format!("task-{}", if clipped.is_empty() { "item" } else { &clipped })
    }
}

/// Prepare (or reuse) a deterministic Git worktree for a specific task (`pig/task-<number>`).
///
/// - If `existing_worktree` still exists on disk inside the same repository, reuses it so reruns and
///   review send-backs continue in the exact same directory and branch.
/// - If the branch `pig/task-<number>` already exists (e.g. retained after a previous clean cleanup),
///   attaches the worktree to that existing branch instead of failing or overwriting commits.
/// - Preserves any monorepo subdirectory offset when computing the returned `cwd`.
pub fn prepare_task_worktree(
    data_dir: &Path,
    repo_path: &Path,
    task_number: u32,
    task_id: &str,
    existing_worktree: Option<&ManagedWorktree>,
    base_ref: Option<&str>,
    session_id: Option<&str>,
    bot_id: Option<&str>,
) -> Result<PreparedTaskWorktree, String> {
    let repo_root = resolve_repo_root(repo_path)?;
    let subdir = resolve_worktree_subdir(&repo_root, repo_path);

    if let Some(existing) = existing_worktree {
        if existing.worktree_path.is_dir() && existing.repo_root == repo_root {
            let mut updated = existing.clone();
            if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
                updated.session_id = Some(sid.to_string());
            }
            if let Some(bid) = bot_id.map(str::trim).filter(|s| !s.is_empty()) {
                updated.bot_id = Some(bid.to_string());
            }
            let candidate_cwd = if subdir.as_os_str().is_empty() {
                updated.worktree_path.clone()
            } else {
                let joined = updated.worktree_path.join(&subdir);
                if joined.is_dir() {
                    joined
                } else {
                    updated.worktree_path.clone()
                }
            };
            return Ok(PreparedTaskWorktree {
                worktree: updated,
                cwd: pig_utils::paths::normalize_workspace_path(&candidate_cwd),
                reused: true,
            });
        }
    }

    let repo_name = repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "repo".to_string());
    let repo_slug = sanitize_slug(&repo_name, "repo");
    let slug = task_worktree_slug(task_number, task_id);
    let branch = format!("pig/{slug}");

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
            "Cannot prepare task worktree for {}: base ref `{}` is not a resolvable commit ({error})",
            repo_root.display(),
            base_branch
        )
    })?
    .trim()
    .to_string();

    let parent_dir = data_dir.join("worktrees").join(&repo_slug);
    std::fs::create_dir_all(&parent_dir).map_err(|error| {
        format!(
            "Failed to create worktrees directory {}: {error}",
            parent_dir.display()
        )
    })?;
    let raw_worktree_path = parent_dir.join(&slug);
    let worktree_str = raw_worktree_path.to_string_lossy().to_string();
    let now_ms = crate::bots::now_ms();
    let reused;

    prune_stale_worktrees(&repo_root);
    if raw_worktree_path.is_dir() {
        reused = true;
    } else if branch_exists(&repo_root, &branch) {
        reused = false;
        if let Err(error) = run_git_write(&repo_root, &["worktree", "add", &worktree_str, &branch]) {
            let _ = std::fs::remove_dir_all(&raw_worktree_path);
            return Err(format!(
                "Failed to attach existing branch `{branch}` to task worktree: {error}"
            ));
        }
    } else {
        reused = false;
        if let Err(error) = run_git_write(
            &repo_root,
            &["worktree", "add", "-b", &branch, &worktree_str, &base_sha],
        ) {
            let _ = std::fs::remove_dir_all(&raw_worktree_path);
            return Err(format!("Failed to create task Git worktree: {error}"));
        }
    }

    let worktree_path = pig_utils::paths::normalize_workspace_path(&raw_worktree_path);
    if !reused {
        let include_report = apply_worktree_include(
            &repo_root,
            &worktree_path,
            DEFAULT_MAX_INCLUDE_COPY_BYTES,
            DEFAULT_MAX_INCLUDE_COPY_FILES,
        );
        for warning in &include_report.warnings {
            tracing::warn!(worktree = %worktree_path.display(), "{warning}");
        }
    }
    let effective_cwd = if subdir.as_os_str().is_empty() {
        worktree_path.clone()
    } else {
        let joined = worktree_path.join(&subdir);
        if joined.is_dir() {
            pig_utils::paths::normalize_workspace_path(&joined)
        } else {
            worktree_path.clone()
        }
    };
    let id = existing_worktree
        .map(|wt| wt.id.clone())
        .unwrap_or_else(|| format!("wt-{repo_slug}-{slug}"));

    let wt = ManagedWorktree {
        id,
        repo_root,
        repo_name,
        worktree_path,
        branch,
        base_branch,
        base_sha,
        created_at_ms: existing_worktree.map(|w| w.created_at_ms).unwrap_or(now_ms),
        session_id: session_id.map(str::to_string),
        bot_id: bot_id.map(str::to_string),
    };
    Ok(PreparedTaskWorktree {
        worktree: wt,
        cwd: effective_cwd,
        reused,
    })
}

const MAX_INLINE_DIFF_FILE_BYTES: usize = 512 * 1024;
const MAX_FALLBACK_PATCH_BYTES: usize = 200 * 1024;

fn validate_worktree_rel_path(raw: &str) -> Result<(String, PathBuf), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("File path must not be empty.".to_string());
    }
    let normalized = trimmed.replace('\\', "/");
    let mut rel = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            std::path::Component::Normal(seg) => rel.push(seg),
            _ => {
                return Err(format!(
                    "Invalid worktree file path `{raw}`: must be a relative path inside the worktree."
                ));
            }
        }
    }
    if rel.as_os_str().is_empty() {
        return Err("File path must not be empty.".to_string());
    }
    Ok((normalized, rel))
}

fn looks_binary(bytes: &[u8]) -> bool {
    let sample_len = bytes.len().min(8192);
    bytes[..sample_len].contains(&0)
}

fn find_rename_source(wt: &ManagedWorktree, git_rel_path: &str) -> Option<String> {
    let out = run_git_read(
        &wt.worktree_path,
        &["diff", "--name-status", "--find-renames", &wt.base_sha],
    )
    .ok()?;
    for line in out.lines() {
        let mut parts = line.split('\t');
        let code = parts.next()?.trim();
        if !code.starts_with('R') && !code.starts_with('C') {
            continue;
        }
        let old_path = parts.next()?.trim();
        let new_path = parts.next()?.trim();
        if new_path == git_rel_path && !old_path.is_empty() {
            return Some(old_path.to_string());
        }
    }
    None
}

fn truncate_patch_utf8(patch: String) -> (String, Option<GitDiffNote>) {
    if patch.len() <= MAX_FALLBACK_PATCH_BYTES {
        return (patch, None);
    }
    let mut end = MAX_FALLBACK_PATCH_BYTES;
    while end > 0 && !patch.is_char_boundary(end) {
        end -= 1;
    }
    (patch[..end].to_string(), Some(GitDiffNote::Truncated))
}

/// Read the diff payload for a single file inside a [`ManagedWorktree`] relative
/// to its `base_sha` (covering committed, staged, unstaged, and untracked edits).
pub fn read_worktree_file_diff(
    wt: &ManagedWorktree,
    rel_path: &str,
) -> Result<WorktreeFileDiff, String> {
    if !wt.worktree_path.is_dir() {
        return Err(format!(
            "Worktree directory no longer exists: {}",
            wt.worktree_path.display()
        ));
    }
    let (git_rel_path, local_rel) = validate_worktree_rel_path(rel_path)?;

    let old_spec = format!("{}:{}", wt.base_sha, git_rel_path);
    let old_bytes = match run_git_read_bytes(&wt.worktree_path, &["show", &old_spec]) {
        Ok(bytes) => Some(bytes),
        Err(_) => find_rename_source(wt, &git_rel_path)
            .and_then(|old_path| {
                let renamed_spec = format!("{}:{}", wt.base_sha, old_path);
                run_git_read_bytes(&wt.worktree_path, &["show", &renamed_spec]).ok()
            }),
    };

    let full_path = wt.worktree_path.join(&local_rel);
    let mut new_too_large = false;
    let new_bytes = match std::fs::metadata(&full_path) {
        Ok(meta) if meta.is_file() => {
            if meta.len() as usize > MAX_INLINE_DIFF_FILE_BYTES {
                new_too_large = true;
                None
            } else {
                Some(std::fs::read(&full_path).map_err(|error| {
                    format!("Failed to read `{}`: {error}", full_path.display())
                })?)
            }
        }
        Ok(_) => None,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(format!(
                "Failed to inspect `{}`: {err}",
                full_path.display()
            ));
        }
    };

    let old_too_large = old_bytes
        .as_ref()
        .map(|b| b.len() > MAX_INLINE_DIFF_FILE_BYTES)
        .unwrap_or(false);

    if old_bytes.as_deref().is_some_and(looks_binary)
        || new_bytes.as_deref().is_some_and(looks_binary)
    {
        return Ok(WorktreeFileDiff {
            path: git_rel_path,
            old_content: None,
            new_content: None,
            diff: String::new(),
            note: Some(GitDiffNote::Binary),
        });
    }

    if old_too_large || new_too_large {
        let patch = run_git_read(
            &wt.worktree_path,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                &wt.base_sha,
                "--",
                &git_rel_path,
            ],
        )
        .unwrap_or_default();
        if patch.trim().is_empty() {
            return Ok(WorktreeFileDiff {
                path: git_rel_path,
                old_content: None,
                new_content: None,
                diff: String::new(),
                note: Some(GitDiffNote::TooLarge),
            });
        }
        let (diff, note) = truncate_patch_utf8(patch);
        return Ok(WorktreeFileDiff {
            path: git_rel_path,
            old_content: None,
            new_content: None,
            diff,
            note: note.or(Some(GitDiffNote::Truncated)),
        });
    }

    let old_content = old_bytes
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let new_content = new_bytes
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();

    Ok(WorktreeFileDiff {
        path: git_rel_path,
        old_content: Some(old_content),
        new_content: Some(new_content),
        diff: String::new(),
        note: None,
    })
}

/// Remove a managed worktree directory ONLY when it has no uncommitted changes,
/// while always retaining its Git branch (so commits stay available for PRs or reopening).
/// Returns `Ok(true)` if the worktree directory was removed (or already absent),
/// or `Ok(false)` if uncommitted changes were detected and the directory was preserved.
pub fn cleanup_clean_worktree(wt: &ManagedWorktree) -> Result<bool, String> {
    if !wt.worktree_path.is_dir() {
        if wt.repo_root.is_dir() {
            let _ = run_git_write(&wt.repo_root, &["worktree", "prune"]);
        }
        return Ok(true);
    }
    let porcelain = run_git_read(&wt.worktree_path, &["status", "--porcelain"]).unwrap_or_default();
    if !porcelain.trim().is_empty() {
        return Ok(false);
    }
    let wt_str = wt.worktree_path.to_string_lossy().to_string();
    if wt.repo_root.is_dir() {
        run_git_write(&wt.repo_root, &["worktree", "remove", &wt_str])?;
        let _ = run_git_write(&wt.repo_root, &["worktree", "prune"]);
    }
    Ok(true)
}

/// Remove a managed worktree from disk and prune Git metadata, optionally
/// force-deleting its branch as well.
pub fn discard_worktree(wt: &ManagedWorktree, delete_branch: bool) -> Result<(), String> {
    let wt_str = wt.worktree_path.to_string_lossy().to_string();
    if wt.repo_root.is_dir() {
        let _ = run_git_write(&wt.repo_root, &["worktree", "remove", "--force", &wt_str]);
        if wt.worktree_path.exists() {
            std::fs::remove_dir_all(&wt.worktree_path).map_err(|fs_err| {
                format!(
                    "Failed to remove worktree directory `{}` (files may be locked by another process): {fs_err}",
                    wt.worktree_path.display()
                )
            })?;
        }
        if wt.worktree_path.exists() {
            return Err(format!(
                "Worktree directory still exists after removal: {}",
                wt.worktree_path.display()
            ));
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

    #[test]
    fn prepare_task_worktree_preserves_subdir_reuses_and_reattaches_retained_branch() {
        let (root, repo, data) = init_temp_repo("task-wt");
        let sub = repo.join("apps").join("web");
        std::fs::create_dir_all(&sub).expect("create subdir");
        std::fs::write(sub.join("index.ts"), "export const x = 1;\n").expect("write subdir file");
        run_git_write(&repo, &["add", "."]).expect("git add");
        run_git_write(&repo, &["commit", "-m", "add subdir"]).expect("git commit");

        let prepared = prepare_task_worktree(
            &data,
            &sub,
            7,
            "task-7",
            None,
            None,
            Some("sess-1"),
            Some("pig-coder"),
        )
        .expect("prepare task #7");
        assert!(!prepared.reused);
        assert_eq!(prepared.worktree.branch, "pig/task-7");
        assert!(prepared.cwd.ends_with(Path::new("apps").join("web")));
        assert!(prepared.cwd.is_dir());

        // Calling prepare again reuses the exact same worktree directory.
        let reused = prepare_task_worktree(
            &data,
            &sub,
            7,
            "task-7",
            Some(&prepared.worktree),
            None,
            Some("sess-2"),
            None,
        )
        .expect("reuse task #7");
        assert!(reused.reused);
        assert_eq!(reused.worktree.worktree_path, prepared.worktree.worktree_path);
        assert_eq!(reused.worktree.session_id.as_deref(), Some("sess-2"));

        // Dirty worktree is preserved by cleanup_clean_worktree.
        std::fs::write(prepared.cwd.join("draft.ts"), "draft\n").expect("write dirty file");
        assert!(
            !cleanup_clean_worktree(&reused.worktree).expect("dirty check"),
            "dirty worktree must not be removed"
        );
        assert!(reused.worktree.worktree_path.is_dir());

        // Once committed, cleanup_clean_worktree removes the directory but retains the branch.
        run_git_write(&reused.worktree.worktree_path, &["add", "."]).expect("stage");
        run_git_write(&reused.worktree.worktree_path, &["commit", "-m", "task 7 work"]).expect("commit");
        assert!(
            cleanup_clean_worktree(&reused.worktree).expect("clean cleanup"),
            "clean worktree should be removed"
        );
        assert!(!reused.worktree.worktree_path.exists());
        assert!(branch_exists(&reused.worktree.repo_root, "pig/task-7"));

        // Re-preparing task #7 re-attaches the retained branch with its previous commit intact.
        let reopened = prepare_task_worktree(
            &data,
            &sub,
            7,
            "task-7",
            None,
            None,
            Some("sess-3"),
            None,
        )
        .expect("reattach task #7");
        assert!(!reopened.reused);
        assert!(reopened.cwd.join("draft.ts").is_file());

        // Downstream task #8 branching from task #7's unmerged branch sees #7's commit.
        let downstream = prepare_task_worktree(
            &data,
            &repo,
            8,
            "task-8",
            None,
            Some(&reopened.worktree.branch),
            None,
            None,
        )
        .expect("prepare downstream #8");
        assert_eq!(downstream.worktree.base_branch, "pig/task-7");
        assert!(downstream.worktree.worktree_path.join("apps/web/draft.ts").is_file());

        discard_worktree(&downstream.worktree, true).expect("discard #8");
        discard_worktree(&reopened.worktree, true).expect("discard #7");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_worktree_file_diff_handles_modified_added_deleted_binary_and_invalid_paths() {
        let (root, repo, data) = init_temp_repo("file-diff");
        let wt = create_worktree(&data, &repo, Some("diff-review"), None, None, None)
            .expect("create worktree");

        // Modified tracked file (committed + dirty edit combined against base_sha).
        std::fs::write(wt.worktree_path.join("README.md"), "initial\nupdated line\n")
            .expect("modify readme");
        let modified = read_worktree_file_diff(&wt, "README.md").expect("modified diff");
        assert_eq!(modified.path, "README.md");
        assert_eq!(modified.old_content.as_deref(), Some("initial\n"));
        assert_eq!(
            modified.new_content.as_deref(),
            Some("initial\nupdated line\n")
        );
        assert!(modified.note.is_none());

        // Untracked new file.
        std::fs::create_dir_all(wt.worktree_path.join("src")).expect("mkdir src");
        std::fs::write(wt.worktree_path.join("src/new.rs"), "pub fn hi() {}\n")
            .expect("write new file");
        let added = read_worktree_file_diff(&wt, "src/new.rs").expect("added diff");
        assert_eq!(added.old_content.as_deref(), Some(""));
        assert_eq!(added.new_content.as_deref(), Some("pub fn hi() {}\n"));
        assert!(added.note.is_none());

        // Binary file.
        std::fs::write(wt.worktree_path.join("blob.bin"), [0u8, 1, 2, 3]).expect("write bin");
        let binary = read_worktree_file_diff(&wt, "blob.bin").expect("binary diff");
        assert_eq!(binary.note, Some(GitDiffNote::Binary));
        assert!(binary.old_content.is_none());
        assert!(binary.new_content.is_none());

        // Deleted file.
        std::fs::remove_file(wt.worktree_path.join("README.md")).expect("delete readme");
        let deleted = read_worktree_file_diff(&wt, "README.md").expect("deleted diff");
        assert_eq!(deleted.old_content.as_deref(), Some("initial\n"));
        assert_eq!(deleted.new_content.as_deref(), Some(""));

        // Path traversal rejected.
        assert!(read_worktree_file_diff(&wt, "../repo/README.md").is_err());
        assert!(read_worktree_file_diff(&wt, "").is_err());

        discard_worktree(&wt, true).expect("discard worktree");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prepare_task_worktree_recovers_after_manual_directory_deletion() {
        let (root, repo, data) = init_temp_repo("stale-prune");
        let first = prepare_task_worktree(
            &data,
            &repo,
            9,
            "task-stale-9",
            None,
            None,
            Some("sess-a"),
            Some("pig-coder"),
        )
        .expect("prepare initial #9");
        assert!(first.worktree.worktree_path.is_dir());

        // Simulate deleting ~/.pigcode or removing the worktree directory manually
        // without running `git worktree remove`, leaving a stale entry in `.git/worktrees/`.
        std::fs::remove_dir_all(&first.worktree.worktree_path).expect("delete worktree dir");
        assert!(!first.worktree.worktree_path.exists());

        // Re-preparing with no stored record must prune the stale registration and reattach cleanly.
        let recreated = prepare_task_worktree(
            &data,
            &repo,
            9,
            "task-stale-9",
            None,
            None,
            Some("sess-b"),
            Some("pig-coder"),
        )
        .expect("re-prepare #9 after manual dir deletion");
        assert_eq!(recreated.worktree.branch, "pig/task-9");
        assert!(recreated.worktree.worktree_path.is_dir());

        // Also test `create_worktree` recovery after manual dir deletion.
        let ad_hoc = create_worktree(&data, &repo, Some("ad-hoc"), None, None, None)
            .expect("create ad-hoc worktree");
        std::fs::remove_dir_all(&ad_hoc.worktree_path).expect("delete ad-hoc dir");
        let ad_hoc_next = create_worktree(&data, &repo, Some("ad-hoc"), None, None, None)
            .expect("create second ad-hoc worktree after prune");
        assert!(ad_hoc_next.worktree_path.is_dir());

        discard_worktree(&recreated.worktree, true).expect("discard #9");
        discard_worktree(&ad_hoc_next, true).expect("discard ad-hoc");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worktree_include_copies_files_links_dirs_blocks_traversal_and_enforces_budget() {
        let (root, repo, data) = init_temp_repo("include-cache");
        std::fs::write(repo.join(".gitignore"), ".env.local\nshared_deps/\nbig.bin\n")
            .expect("write gitignore");
        let _ = run_git_write(&repo, &["add", ".gitignore"]);
        let _ = run_git_write(&repo, &["commit", "-m", "add gitignore"]);

        std::fs::write(repo.join(".env.local"), "API_KEY=local-dev\n").expect("env.local");
        std::fs::create_dir_all(repo.join("shared_deps")).expect("shared_deps");
        std::fs::write(repo.join("shared_deps").join("pkg.txt"), "cached-dep\n")
            .expect("shared dep file");
        std::fs::write(repo.join("big.bin"), vec![b'x'; 2048]).expect("big.bin");
        std::fs::write(
            repo.join(WORKTREE_INCLUDE_FILE),
            "# local env and linked deps\n.env.local\nlink:shared_deps\n../outside.txt\n.git/config\n",
        )
        .expect("write .worktreeinclude");

        let wt = create_worktree(&data, &repo, Some("include-test"), None, Some("s-inc"), None)
            .expect("create worktree");

        assert_eq!(
            std::fs::read_to_string(wt.worktree_path.join(".env.local")).expect("copied env"),
            "API_KEY=local-dev\n"
        );
        assert_eq!(
            std::fs::read_to_string(wt.worktree_path.join("shared_deps").join("pkg.txt"))
                .expect("linked dep readable"),
            "cached-dep\n"
        );

        let capped_dir = root.join("capped-target");
        std::fs::create_dir_all(&capped_dir).expect("capped dir");
        std::fs::write(
            repo.join(WORKTREE_INCLUDE_FILE),
            ".env.local\nbig.bin\n../escape\n",
        )
        .expect("rewrite .worktreeinclude");
        let report = apply_worktree_include(&repo, &capped_dir, 512, 10);
        assert_eq!(report.copied_files, 1, "only .env.local fits in 512B budget: {report:?}");
        assert!(!capped_dir.join("big.bin").exists());
        assert!(
            report.warnings.iter().any(|w| w.contains("byte budget")),
            "expected byte budget warning: {report:?}"
        );
        assert!(
            report.warnings.iter().any(|w| w.contains("path traversal")),
            "expected path traversal warning: {report:?}"
        );

        // Discarding the worktree with a linked directory must preserve the original repo directory!
        discard_worktree(&wt, true).expect("discard worktree");
        assert!(
            repo.join("shared_deps").join("pkg.txt").is_file(),
            "discarding worktree must never delete linked source directory contents"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inspect_reports_disk_bytes_and_merged_status_and_prune_protects_unmerged_and_dirty() {
        let (root, repo, data) = init_temp_repo("prune-safety");

        // 1. Clean worktree with 0 ahead commits -> merged_into_base = true -> pruned!
        let wt_clean = create_worktree(&data, &repo, Some("clean"), None, None, None)
            .expect("create clean");
        let st_clean = inspect_worktree(&wt_clean);
        assert!(st_clean.exists);
        assert!(st_clean.disk_bytes > 0);
        assert!(st_clean.merged_into_base);

        // 2. Dirty worktree -> protected from pruning!
        let wt_dirty = create_worktree(&data, &repo, Some("dirty"), None, None, None)
            .expect("create dirty");
        std::fs::write(wt_dirty.worktree_path.join("wip.txt"), "uncommitted\n").expect("wip");

        // 3. Unmerged committed worktree -> protected from pruning!
        let wt_unmerged = create_worktree(&data, &repo, Some("unmerged"), None, None, None)
            .expect("create unmerged");
        std::fs::write(wt_unmerged.worktree_path.join("feat.txt"), "new feat\n").expect("feat");
        let _ = run_git_write(&wt_unmerged.worktree_path, &["add", "feat.txt"]);
        let _ = run_git_write(&wt_unmerged.worktree_path, &["commit", "-m", "feat commit"]);
        let st_unmerged = inspect_worktree(&wt_unmerged);
        assert_eq!(st_unmerged.commits_ahead, 1);
        assert!(!st_unmerged.merged_into_base);

        let pruned = prune_worktrees(&[wt_clean.clone(), wt_dirty.clone(), wt_unmerged.clone()], true);
        assert_eq!(pruned.removed_ids, vec![wt_clean.id.clone()]);
        assert_eq!(pruned.skipped_dirty_ids, vec![wt_dirty.id.clone()]);
        assert_eq!(pruned.skipped_unmerged_ids, vec![wt_unmerged.id.clone()]);
        assert!(pruned.reclaimed_bytes > 0);
        assert!(!wt_clean.worktree_path.exists());
        assert!(wt_dirty.worktree_path.is_dir());
        assert!(wt_unmerged.worktree_path.is_dir());

        let _ = discard_worktree(&wt_dirty, true);
        let _ = discard_worktree(&wt_unmerged, true);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_protects_active_sessions_and_merge_guards_branch_and_excludes_worktreeinclude() {
        let (root, repo, data) = init_temp_repo("p0-guards");

        // 1. Active session with 0 commits ahead must NOT be pruned.
        let wt_active =
            create_worktree(&data, &repo, Some("fresh-session"), None, Some("sess-live"), None)
                .expect("create active");
        let active_ids: HashSet<String> = ["sess-live".to_string()].into_iter().collect();
        let pruned = prune_worktrees_excluding(&[wt_active.clone()], true, &active_ids);
        assert!(pruned.removed_ids.is_empty());
        assert_eq!(pruned.skipped_active_ids, vec![wt_active.id.clone()]);
        assert!(wt_active.worktree_path.is_dir());

        // 2. Unignored .worktreeinclude file must be excluded from git and never committed on merge.
        std::fs::write(repo.join(".env.secret"), "TOKEN=do-not-commit\n").expect("write secret");
        std::fs::write(repo.join(WORKTREE_INCLUDE_FILE), ".env.secret\n")
            .expect("write .worktreeinclude");
        let wt_inc =
            create_worktree(&data, &repo, Some("inc-secret"), None, None, None).expect("create inc");
        assert!(wt_inc.worktree_path.join(".env.secret").is_file());
        let st_inc = inspect_worktree(&wt_inc);
        assert_eq!(
            st_inc.dirty_files, 0,
            "excluded .worktreeinclude file should not mark worktree dirty"
        );
        std::fs::write(wt_inc.worktree_path.join("real.txt"), "safe change\n").expect("write real");

        // 3. Merging while source repo is checked out on a different branch must fail cleanly.
        run_git_write(&repo, &["checkout", "-b", "other-branch"]).expect("switch branch");
        let wrong_branch_err = merge_worktree(&wt_inc, Some("merge test"), false)
            .expect_err("must refuse merging into wrong branch");
        assert!(
            wrong_branch_err.contains("other-branch") && wrong_branch_err.contains("main"),
            "unexpected branch guard error: {wrong_branch_err}"
        );
        run_git_write(&repo, &["checkout", "main"]).expect("switch back to main");

        let merged = merge_worktree(&wt_inc, Some("merge safe"), true).expect("merge on main");
        assert_eq!(merged.target_branch, "main");
        assert!(repo.join("real.txt").is_file());
        let committed_files =
            run_git_read(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]).expect("ls-tree");
        assert!(
            !committed_files.lines().any(|line| line == ".env.secret"),
            ".env.secret must never be committed: {committed_files}"
        );

        let _ = discard_worktree(&wt_active, true);
        let _ = std::fs::remove_dir_all(&root);
    }
}
