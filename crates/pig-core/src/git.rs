use crate::NoConsoleExt as _;
use std::path::Path;

use pig_protocol::{CoreError, GitDiffNote, GitFileChange};
use serde::{Deserialize, Serialize};

/// Line-count cap for untracked files (same value as ZCode's GIT_UNTRACKED_STAT_MAX_BYTES)
const UNTRACKED_STAT_MAX_BYTES: u64 = 1024 * 1024;
/// Cap for a single file's raw diff (same value as ZCode's DEFAULT_GIT_DIFF_BYTES)
const DIFF_MAX_BYTES: usize = 1024 * 1024;
/// Cap for one read-only plugin Git response.
const READ_MAX_BYTES: usize = 1024 * 1024;
const MAX_LOG_LIMIT: u32 = 100;
const DEFAULT_LOG_LIMIT: u32 = 20;

/// A commit row for `git_log` and `git_commit_with_env`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommit {
    pub sha: String,
    pub subject: String,
    pub timestamp: u64,
}

/// Detailed file diff including optional full old/new text snapshots for
/// line-level diff annotations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitDiffDetail {
    pub diff: String,
    pub note: Option<GitDiffNote>,
    pub old_content: Option<String>,
    pub new_content: Option<String>,
}

/// Result of pushing the current branch to its remote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushResult {
    pub branch: String,
    pub upstream: String,
    pub summary: String,
}

/// Upstream tracking & divergence counts for the current branch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncStatus {
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

/// Result of `git fetch` or `git pull`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSyncResult {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub summary: String,
}

/// Synthesized pull request draft and branch metadata for the Create PR dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPrDraft {
    pub head_branch: String,
    pub base_branch: String,
    pub title: String,
    pub body: String,
    pub has_upstream: bool,
    pub ahead_of_base: u32,
    pub base_branches: Vec<String>,
}

/// Lightweight PR and CI check rollup status for the current branch (when `gh`
/// CLI is available and authenticated).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPrStatus {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub is_draft: bool,
    pub checks_passed: u32,
    pub checks_failed: u32,
    pub checks_pending: u32,
    pub checks_total: u32,
}

/// One failing CI check attached to the current branch's pull request, along
/// with an optional bounded tail excerpt of its failure log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPrFailedCheck {
    pub name: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub log_tail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_error: Option<String>,
}

/// Bounded bundle of failed CI checks and failure log tails for the current PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPrFailedLogs {
    pub pr_number: u64,
    pub pr_title: String,
    pub pr_url: String,
    pub failed_checks: Vec<GitPrFailedCheck>,
    pub truncated: bool,
}

/// One hardened read-only Git command. Hooks, fsmonitor and external diff
/// helpers are disabled so repository configuration cannot execute code while
/// the host is only reading.
fn git_command(cwd: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command
        .no_console()
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .args([
            "-c",
            if cfg!(windows) {
                "core.hooksPath=NUL"
            } else {
                "core.hooksPath=/dev/null"
            },
            "-c",
            "core.fsmonitor=false",
        ]);
    command
}

fn run_git(cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git_command(cwd)
        .args(args)
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_git_checked(cwd: &Path, args: &[&str]) -> Result<String, CoreError> {
    let out = git_command(cwd)
        .args(args)
        .output()
        .map_err(|error| CoreError::GitSpawn {
            detail: error.to_string(),
        })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(CoreError::Internal {
        detail: if stderr.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or_default())
        } else {
            stderr
        },
    })
}

fn ensure_repository(cwd: &Path) -> Result<(), CoreError> {
    run_git_checked(cwd, &["rev-parse", "--git-dir"])
        .map(|_| ())
        .map_err(|_| CoreError::PluginInvalidInput {
            detail: "the session workspace is not a Git repository".into(),
        })
}

fn cap_text(mut text: String) -> (String, bool) {
    if text.len() <= READ_MAX_BYTES {
        return (text, false);
    }
    let mut end = READ_MAX_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

/// Query a directory's git info: current branch + local branch list. Non-git directories return (None, vec![]).
pub fn git_info(cwd: &Path) -> (Option<String>, Vec<String>) {
    git_info_with_env(&crate::job::ExecutionEnvironment::local(), cwd)
}

/// Environment-aware version of [`git_info`] that runs hardened read-only `git`
/// inside any local or remote [`crate::job::ExecutionEnvironment`].
pub fn git_info_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> (Option<String>, Vec<String>) {
    let hooks_null = match env.capabilities().path_style {
        crate::job::PathStyle::Windows => "core.hooksPath=NUL",
        crate::job::PathStyle::Posix => "core.hooksPath=/dev/null",
    };
    let git_env = [
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_PAGER", "cat"),
    ];
    let timeout = std::time::Duration::from_secs(10);
    let current = env
        .process
        .run_captured(
            cwd,
            "git",
            &[
                "-c",
                hooks_null,
                "-c",
                "core.fsmonitor=false",
                "rev-parse",
                "--abbrev-ref",
                "HEAD",
            ],
            &git_env,
            timeout,
        )
        .ok()
        .filter(|out| out.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|name| !name.is_empty());

    let branches = env
        .process
        .run_captured(
            cwd,
            "git",
            &[
                "-c",
                hooks_null,
                "-c",
                "core.fsmonitor=false",
                "branch",
                "--format=%(refname:short)",
            ],
            &git_env,
            timeout,
        )
        .ok()
        .filter(|out| out.success())
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect()
        })
        .unwrap_or_default();

    (current, branches)
}

fn run_git_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    args: &[&str],
) -> Option<String> {
    let hooks_null = match env.capabilities().path_style {
        crate::job::PathStyle::Windows => "core.hooksPath=NUL",
        crate::job::PathStyle::Posix => "core.hooksPath=/dev/null",
    };
    let git_env = [
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_PAGER", "cat"),
    ];
    let mut full_args = Vec::with_capacity(args.len() + 4);
    full_args.extend_from_slice(&["-c", hooks_null, "-c", "core.fsmonitor=false"]);
    full_args.extend_from_slice(args);
    let out = env
        .process
        .run_captured(
            cwd,
            "git",
            &full_args,
            &git_env,
            std::time::Duration::from_secs(15),
        )
        .ok()
        .filter(|out| out.success())?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn join_env_path(
    env: &crate::job::ExecutionEnvironment,
    base: &Path,
    rel: &str,
) -> std::path::PathBuf {
    match env.capabilities().path_style {
        crate::job::PathStyle::Posix => {
            let base_str = base.to_string_lossy();
            let base_trimmed = base_str.trim_end_matches('/');
            let rel_trimmed = rel.trim_start_matches('/');
            if base_trimmed.is_empty() {
                std::path::PathBuf::from(format!("/{rel_trimmed}"))
            } else {
                std::path::PathBuf::from(format!("{base_trimmed}/{rel_trimmed}"))
            }
        }
        crate::job::PathStyle::Windows => base.join(rel),
    }
}

/// Switch branches; failure forwards git stderr.
pub fn checkout(cwd: &Path, branch: &str) -> Result<(), CoreError> {
    checkout_with_env(&crate::job::ExecutionEnvironment::local(), cwd, branch)
}

/// Environment-aware version of [`checkout`].
pub fn checkout_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    branch: &str,
) -> Result<(), CoreError> {
    let git_env = [("GIT_TERMINAL_PROMPT", "0")];
    let output = env
        .process
        .run_captured(
            cwd,
            "git",
            &["checkout", branch],
            &git_env,
            std::time::Duration::from_secs(15),
        )
        .map_err(|e| CoreError::GitSpawn {
            detail: e.to_string(),
        })?;
    if output.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(CoreError::GitCheckout { detail: stderr })
    }
}

/// Resolve the current Git branch name for `cwd`, falling back to short HEAD SHA
/// when in detached HEAD state. Returns `None` outside a Git repository.
pub fn git_current_branch_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Option<String> {
    if let Some(branch) = run_git_with_env(env, cwd, &["symbolic-ref", "--short", "HEAD"]) {
        let trimmed = branch.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let head = run_git_with_env(env, cwd, &["rev-parse", "--short", "HEAD"])?;
    let trimmed = head.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Workspace git change list: (unstaged, staged). Non-git directories return None.
/// Same criteria as ZCode's gitCliRepo: porcelain for status, numstat for added/removed lines,
/// untracked files read and line-counted per file (>1MB / binary with NUL counts as 0).
pub fn git_status(cwd: &Path) -> Option<(Vec<GitFileChange>, Vec<GitFileChange>)> {
    git_status_with_env(&crate::job::ExecutionEnvironment::local(), cwd)
}

/// Environment-aware version of [`git_status`].
pub fn git_status_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Option<(Vec<GitFileChange>, Vec<GitFileChange>)> {
    let status_out = run_git_with_env(
        env,
        cwd,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    )?;
    let unstaged_numstat = run_git_with_env(
        env,
        cwd,
        &[
            "diff",
            "--numstat",
            "-z",
            "--find-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--",
        ],
    )
    .unwrap_or_default();
    let staged_numstat = run_git_with_env(
        env,
        cwd,
        &[
            "diff",
            "--cached",
            "--numstat",
            "-z",
            "--find-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--",
        ],
    )
    .unwrap_or_default();
    // porcelain/numstat paths are both relative to the repository root
    let root = run_git_with_env(env, cwd, &["rev-parse", "--show-toplevel"])
        .map(|s| Path::new(s.trim()).to_path_buf())
        .unwrap_or_else(|| cwd.to_path_buf());

    let statuses = parse_porcelain(&status_out);
    let unstaged_stats = parse_numstat(&unstaged_numstat);
    let staged_stats = parse_numstat(&staged_numstat);

    let mut unstaged = Vec::new();
    let mut staged = Vec::new();
    for (x, y, path) in statuses {
        if x == '?' {
            let full = join_env_path(env, &root, &path);
            unstaged.push(GitFileChange {
                additions: count_file_lines_with_env(env, &full),
                deletions: 0,
                path,
                status: "?".to_string(),
            });
            continue;
        }
        if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
            // Conflict (UU/AA/DD): line counts via git diff are unreliable; shown as 0
            unstaged.push(GitFileChange {
                path,
                additions: 0,
                deletions: 0,
                status: "C".to_string(),
            });
            continue;
        }
        if y != ' ' {
            let (additions, deletions) = unstaged_stats.get(&path).copied().unwrap_or((0, 0));
            unstaged.push(GitFileChange {
                path: path.clone(),
                additions,
                deletions,
                status: y.to_string(),
            });
        }
        if x != ' ' {
            let (additions, deletions) = staged_stats.get(&path).copied().unwrap_or((0, 0));
            staged.push(GitFileChange {
                path,
                additions,
                deletions,
                status: x.to_string(),
            });
        }
    }
    Some((unstaged, staged))
}

/// Single-file raw git diff + structured placeholder note. staged=false means unstaged (untracked files
/// get a hand-built /dev/null all-added diff), true means staged (git diff --cached).
/// note = Some: diff unavailable/truncated (the UI localizes the placeholder text by kind); the diff field is truncated text or empty.
pub fn git_diff(cwd: &Path, path: &str, staged: bool) -> (String, Option<GitDiffNote>) {
    git_diff_with_env(&crate::job::ExecutionEnvironment::local(), cwd, path, staged)
}

fn is_binary_git_diff(diff: &str) -> bool {
    if diff.contains("\n@@ ") || diff.starts_with("@@ ") {
        return false;
    }
    diff.lines().any(|line| {
        (line.starts_with("Binary files ") && line.ends_with(" differ"))
            || line == "GIT binary patch"
    })
}

fn staged_rename_old_path(
    env: &crate::job::ExecutionEnvironment,
    root: &Path,
    path: &str,
) -> Option<String> {
    let out = run_git_with_env(
        env,
        root,
        &["diff", "--cached", "--name-status", "-z", "--find-renames"],
    )?;
    let mut fields = out.split('\0');
    while let Some(status) = fields.next() {
        if status.is_empty() {
            break;
        }
        if status.starts_with('R') || status.starts_with('C') {
            let old_path = fields.next()?;
            let new_path = fields.next()?;
            if new_path == path {
                return Some(old_path.to_string());
            }
        } else {
            fields.next()?;
        }
    }
    None
}

fn is_unmerged_path(env: &crate::job::ExecutionEnvironment, root: &Path, path: &str) -> bool {
    run_git_with_env(env, root, &["ls-files", "-u", "--", path])
        .map(|out| !out.trim().is_empty())
        .unwrap_or(false)
}

/// Environment-aware version of [`git_diff`].
pub fn git_diff_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    path: &str,
    staged: bool,
) -> (String, Option<GitDiffNote>) {
    let root = run_git_with_env(env, cwd, &["rev-parse", "--show-toplevel"])
        .map(|s| Path::new(s.trim()).to_path_buf())
        .unwrap_or_else(|| cwd.to_path_buf());
    if staged {
        let renamed_from = staged_rename_old_path(env, &root, path);
        let out = if let Some(ref old_path) = renamed_from {
            run_git_with_env(
                env,
                &root,
                &[
                    "diff",
                    "--cached",
                    "--find-renames",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                    old_path.as_str(),
                    path,
                ],
            )
        } else {
            run_git_with_env(
                env,
                &root,
                &[
                    "diff",
                    "--cached",
                    "--find-renames",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                    path,
                ],
            )
        }
        .unwrap_or_default();
        if is_binary_git_diff(&out) {
            return (String::new(), Some(GitDiffNote::Binary));
        }
        return truncate_diff(out);
    }
    let out = run_git_with_env(
        env,
        &root,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--",
            path,
        ],
    )
    .unwrap_or_default();
    if is_binary_git_diff(&out) {
        return (String::new(), Some(GitDiffNote::Binary));
    }
    if !out.trim().is_empty() {
        return truncate_diff(out);
    }
    // Empty git diff output = untracked file (or unchanged): build it as /dev/null -> all-added
    untracked_diff_at_with_env(env, &root, &join_env_path(env, &root, path)).unwrap_or_default()
}

/// Environment-aware detailed diff returning both the unified diff and optional
/// full old/new text snapshots (when text and within size cap) for line-level
/// review annotations.
pub fn git_diff_detailed_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    path: &str,
    staged: bool,
) -> GitDiffDetail {
    let (diff, note) = git_diff_with_env(env, cwd, path, staged);
    let mut detail = GitDiffDetail {
        diff,
        note,
        old_content: None,
        new_content: None,
    };
    if detail.note.is_some() || validate_relative_path(path).is_err() {
        return detail;
    }
    let root = run_git_with_env(env, cwd, &["rev-parse", "--show-toplevel"])
        .map(|s| std::path::PathBuf::from(s.trim()))
        .unwrap_or_else(|| cwd.to_path_buf());
    enum ObjectRead {
        Text(String),
        Binary,
        TooLarge,
        Error,
    }
    let read_git_object = |spec: &str| -> ObjectRead {
        let hooks_null = match env.capabilities().path_style {
            crate::job::PathStyle::Windows => "core.hooksPath=NUL",
            crate::job::PathStyle::Posix => "core.hooksPath=/dev/null",
        };
        let git_env = [
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_PAGER", "cat"),
        ];
        let Ok(out) = env.process.run_captured(
            &root,
            "git",
            &["-c", hooks_null, "-c", "core.fsmonitor=false", "show", spec],
            &git_env,
            std::time::Duration::from_secs(10),
        ) else {
            return ObjectRead::Error;
        };
        if !out.success() {
            // Missing blob in HEAD or index means added/untracked/deleted side.
            return ObjectRead::Text(String::new());
        }
        if out.stdout.contains(&0) {
            return ObjectRead::Binary;
        }
        if out.stdout.len() > DIFF_MAX_BYTES {
            return ObjectRead::TooLarge;
        }
        ObjectRead::Text(String::from_utf8_lossy(&out.stdout).into_owned())
    };

    if staged {
        let old_path = staged_rename_old_path(env, &root, path).unwrap_or_else(|| path.to_string());
        let old_spec = format!("HEAD:{old_path}");
        let new_spec = format!(":{path}");
        match (read_git_object(&old_spec), read_git_object(&new_spec)) {
            (ObjectRead::Binary, _) | (_, ObjectRead::Binary) => {
                detail.diff.clear();
                detail.note = Some(GitDiffNote::Binary);
            }
            (ObjectRead::Text(old_text), ObjectRead::Text(new_text)) => {
                detail.old_content = Some(old_text);
                detail.new_content = Some(new_text);
            }
            _ => {}
        }
    } else {
        // Conflicted files have no stage-0 index entry; keep unified conflict diff
        // instead of synthesizing an all-added diff against an empty old_content.
        if is_unmerged_path(env, &root, path) {
            return detail;
        }
        let index_spec = format!(":{path}");
        let old_read = read_git_object(&index_spec);
        let full = join_env_path(env, &root, path);
        let new_read = match env.fs.metadata(&full) {
            Ok(meta) if meta.len > DIFF_MAX_BYTES as u64 => ObjectRead::TooLarge,
            Ok(_) => match env.fs.read_all(&full) {
                Ok(bytes) if bytes.contains(&0) => ObjectRead::Binary,
                Ok(bytes) if bytes.len() > DIFF_MAX_BYTES => ObjectRead::TooLarge,
                Ok(bytes) => ObjectRead::Text(String::from_utf8_lossy(&bytes).into_owned()),
                Err(_) => ObjectRead::Error,
            },
            Err(_) => ObjectRead::Text(String::new()),
        };
        match (old_read, new_read) {
            (ObjectRead::Binary, _) | (_, ObjectRead::Binary) => {
                detail.diff.clear();
                detail.note = Some(GitDiffNote::Binary);
            }
            (ObjectRead::Text(old_text), ObjectRead::Text(new_text)) => {
                detail.old_content = Some(old_text);
                detail.new_content = Some(new_text);
            }
            _ => {}
        }
    }
    detail
}

fn resolve_repo_root_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Result<std::path::PathBuf, CoreError> {
    let raw = run_git_with_env(env, cwd, &["rev-parse", "--show-toplevel"]).ok_or_else(|| {
        CoreError::PluginInvalidInput {
            detail: "the session workspace is not a Git repository".into(),
        }
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "the session workspace is not a Git repository".into(),
        });
    }
    Ok(std::path::PathBuf::from(trimmed))
}

/// Run a write-capable `git` command in `env` WITHOUT disabling repository hooks
/// so user `pre-commit` / `commit-msg` / `pre-push` hooks are honored.
fn run_git_write_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, CoreError> {
    let git_env = [("GIT_TERMINAL_PROMPT", "0"), ("GIT_PAGER", "cat")];
    let out = env
        .process
        .run_captured(cwd, "git", args, &git_env, timeout)
        .map_err(|error| CoreError::GitSpawn {
            detail: error.to_string(),
        })?;
    if out.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("git {} failed", args.first().copied().unwrap_or_default())
    };
    Err(CoreError::Internal { detail })
}

/// Stage specific repo-relative paths, or all workspace changes when `paths` is empty.
pub fn git_stage_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    paths: &[String],
) -> Result<(), CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    for path in paths {
        validate_relative_path(path)?;
    }
    let timeout = std::time::Duration::from_secs(30);
    if paths.is_empty() {
        run_git_write_with_env(env, &root, &["add", "-A"], timeout)?;
        return Ok(());
    }
    let mut args = Vec::with_capacity(paths.len() + 2);
    args.push("add");
    args.push("--");
    for path in paths {
        args.push(path.as_str());
    }
    run_git_write_with_env(env, &root, &args, timeout)?;
    Ok(())
}

/// Unstage specific repo-relative paths, or all staged changes when `paths` is empty.
/// Handles both normal repositories and unborn `HEAD` repositories cleanly.
pub fn git_unstage_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    paths: &[String],
) -> Result<(), CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    for path in paths {
        validate_relative_path(path)?;
    }
    let timeout = std::time::Duration::from_secs(30);
    let has_head = run_git_with_env(env, &root, &["rev-parse", "--verify", "HEAD"]).is_some();
    if has_head {
        let mut args = Vec::with_capacity(paths.len() + 3);
        args.push("reset");
        args.push("HEAD");
        args.push("--");
        for path in paths {
            args.push(path.as_str());
        }
        run_git_write_with_env(env, &root, &args, timeout)?;
    } else {
        let mut args = Vec::with_capacity(paths.len() + 4);
        args.push("rm");
        args.push("-r");
        args.push("--cached");
        args.push("--");
        if paths.is_empty() {
            args.push(".");
        } else {
            for path in paths {
                args.push(path.as_str());
            }
        }
        run_git_write_with_env(env, &root, &args, timeout)?;
    }
    Ok(())
}

/// Discard working-tree modifications for explicit repo-relative paths.
/// Requires a non-empty validated path list so callers cannot accidentally wipe an entire repo.
pub fn git_discard_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    paths: &[String],
) -> Result<(), CoreError> {
    if paths.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "at least one path is required to discard changes".into(),
        });
    }
    let root = resolve_repo_root_with_env(env, cwd)?;
    for path in paths {
        validate_relative_path(path)?;
    }
    let mut ls_args = Vec::with_capacity(paths.len() + 4);
    ls_args.extend_from_slice(&["ls-files", "--others", "--exclude-standard", "-z", "--"]);
    for path in paths {
        ls_args.push(path.as_str());
    }
    let untracked_raw = run_git_with_env(env, &root, &ls_args).unwrap_or_default();
    let untracked_set: std::collections::HashSet<String> = untracked_raw
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    for path in paths {
        if untracked_set.contains(path) {
            untracked.push(path.as_str());
        } else {
            tracked.push(path.as_str());
        }
    }
    let timeout = std::time::Duration::from_secs(30);
    if !tracked.is_empty() {
        let mut args = Vec::with_capacity(tracked.len() + 2);
        args.push("checkout");
        args.push("--");
        args.extend(tracked);
        run_git_write_with_env(env, &root, &args, timeout)?;
    }
    if !untracked.is_empty() {
        let mut args = Vec::with_capacity(untracked.len() + 3);
        args.push("clean");
        args.push("-fd");
        args.push("--");
        args.extend(untracked);
        run_git_write_with_env(env, &root, &args, timeout)?;
    }
    Ok(())
}

/// Commit staged changes with `message`, preserving repository `pre-commit` hooks.
pub fn git_commit_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    message: &str,
) -> Result<GitCommit, CoreError> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "commit message cannot be empty".into(),
        });
    }
    let root = resolve_repo_root_with_env(env, cwd)?;
    run_git_write_with_env(
        env,
        &root,
        &["commit", "-m", trimmed],
        std::time::Duration::from_secs(60),
    )?;
    let log_out = run_git_with_env(env, &root, &["log", "-n", "1", "--format=%H%x1f%s%x1f%ct"])
        .ok_or_else(|| CoreError::Internal {
            detail: "failed to read created commit metadata".into(),
        })?;
    let mut parts = log_out.trim_end_matches(['\r', '\n']).split('\x1f');
    let sha = parts.next().unwrap_or_default().to_string();
    let subject = parts.next().unwrap_or_default().to_string();
    let timestamp = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    Ok(GitCommit {
        sha,
        subject,
        timestamp,
    })
}

/// Push the current branch without ever force-pushing. Automatically sets
/// upstream (`-u origin <branch>`) when no upstream tracking branch exists yet.
pub fn git_push_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Result<GitPushResult, CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    let branch = run_git_with_env(env, &root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "HEAD")
        .ok_or_else(|| CoreError::PluginInvalidInput {
            detail: "cannot push from detached HEAD".into(),
        })?;
    let existing_upstream = run_git_with_env(
        env,
        &root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());

    let timeout = std::time::Duration::from_secs(60);
    let (upstream, summary) = if let Some(upstream) = existing_upstream {
        let out = run_git_write_with_env(env, &root, &["push"], timeout)?;
        (upstream, out.trim().to_string())
    } else {
        let remotes: Vec<String> = run_git_with_env(env, &root, &["remote"])
            .unwrap_or_default()
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        let remote = if remotes.iter().any(|r| r == "origin") {
            "origin".to_string()
        } else if let Some(first) = remotes.into_iter().next() {
            first
        } else {
            return Err(CoreError::PluginInvalidInput {
                detail: "no Git remote is configured for this repository".into(),
            });
        };
        let out = run_git_write_with_env(env, &root, &["push", "-u", &remote, &branch], timeout)?;
        (format!("{remote}/{branch}"), out.trim().to_string())
    };
    Ok(GitPushResult {
        branch,
        upstream,
        summary,
    })
}

/// Query upstream tracking branch and ahead/behind counts for the current branch.
pub fn git_sync_status_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> GitSyncStatus {
    let Ok(root) = resolve_repo_root_with_env(env, cwd) else {
        return GitSyncStatus::default();
    };
    let upstream = run_git_with_env(
        env,
        &root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
    let Some(upstream_name) = upstream else {
        return GitSyncStatus::default();
    };
    let counts = run_git_with_env(
        env,
        &root,
        &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
    )
    .unwrap_or_default();
    let mut parts = counts.split_whitespace();
    let behind = parts
        .next()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    let ahead = parts
        .next()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    GitSyncStatus {
        upstream: Some(upstream_name),
        ahead,
        behind,
    }
}

/// Fetch remote updates (`git fetch --prune`) and return refreshed sync counts.
pub fn git_fetch_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Result<GitSyncResult, CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    let out = run_git_write_with_env(
        env,
        &root,
        &["fetch", "--prune"],
        std::time::Duration::from_secs(60),
    )?;
    let branch = git_current_branch_with_env(env, &root);
    let sync = git_sync_status_with_env(env, &root);
    Ok(GitSyncResult {
        branch,
        upstream: sync.upstream,
        ahead: sync.ahead,
        behind: sync.behind,
        summary: out.trim().to_string(),
    })
}

/// Pull updates into the current branch. Uses `--ff-only` by default so
/// diverged branches never silently create merge commits; pass `rebase = true`
/// to rebase local commits onto upstream.
pub fn git_pull_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    rebase: bool,
) -> Result<GitSyncResult, CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    let branch = run_git_with_env(env, &root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "HEAD")
        .ok_or_else(|| CoreError::PluginInvalidInput {
            detail: "cannot pull on detached HEAD".into(),
        })?;
    let args: &[&str] = if rebase {
        &["pull", "--rebase"]
    } else {
        &["pull", "--ff-only"]
    };
    let out = run_git_write_with_env(env, &root, args, std::time::Duration::from_secs(60))?;
    let sync = git_sync_status_with_env(env, &root);
    Ok(GitSyncResult {
        branch: Some(branch),
        upstream: sync.upstream,
        ahead: sync.ahead,
        behind: sync.behind,
        summary: out.trim().to_string(),
    })
}

/// Create and switch to a new local branch (`git checkout -b <name> [start_point]`).
pub fn git_create_branch_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    name: &str,
    start_point: Option<&str>,
) -> Result<String, CoreError> {
    let branch = name.trim();
    if branch.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "branch name cannot be empty".into(),
        });
    }
    let root = resolve_repo_root_with_env(env, cwd)?;
    run_git_write_with_env(
        env,
        &root,
        &["check-ref-format", "--branch", branch],
        std::time::Duration::from_secs(10),
    )
    .map_err(|_| CoreError::PluginInvalidInput {
        detail: format!("invalid Git branch name: {branch}"),
    })?;
    let start = start_point.map(str::trim).filter(|s| !s.is_empty());
    let mut args = vec!["checkout", "-b", branch];
    if let Some(base) = start {
        args.push(base);
    }
    run_git_write_with_env(env, &root, &args, std::time::Duration::from_secs(20))?;
    Ok(branch.to_string())
}

/// Safely delete a merged local branch (`git branch -d <name>`). Refuses to
/// delete the currently checked-out branch.
pub fn git_delete_branch_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    name: &str,
) -> Result<(), CoreError> {
    let branch = name.trim();
    if branch.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "branch name cannot be empty".into(),
        });
    }
    let root = resolve_repo_root_with_env(env, cwd)?;
    let current = run_git_with_env(env, &root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if current == branch {
        return Err(CoreError::PluginInvalidInput {
            detail: format!("cannot delete the currently checked-out branch '{branch}'"),
        });
    }
    run_git_write_with_env(
        env,
        &root,
        &["branch", "-d", branch],
        std::time::Duration::from_secs(15),
    )?;
    Ok(())
}

fn detect_default_base_branch(
    env: &crate::job::ExecutionEnvironment,
    root: &Path,
    branches: &[String],
) -> String {
    if let Some(sym) = run_git_with_env(
        env,
        root,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        let trimmed = sym.trim();
        let stripped = trimmed.strip_prefix("origin/").unwrap_or(trimmed);
        if !stripped.is_empty() {
            return stripped.to_string();
        }
    }
    for candidate in ["main", "master", "develop"] {
        if branches.iter().any(|b| b == candidate) {
            return candidate.to_string();
        }
    }
    branches
        .first()
        .cloned()
        .unwrap_or_else(|| "main".to_string())
}

fn humanize_branch_title(branch: &str) -> String {
    let trimmed = branch.trim();
    if let Some((prefix, rest)) = trimmed.split_once('/') {
        let words = rest.replace(['-', '_'], " ");
        if matches!(
            prefix,
            "feat" | "fix" | "chore" | "docs" | "refactor" | "test" | "perf" | "ci"
        ) {
            return format!("{prefix}: {words}");
        }
        return words;
    }
    trimmed.replace(['-', '_'], " ")
}

/// Synthesize a pull request draft (title, markdown body, default base branch,
/// and upstream status) for the current branch.
pub fn git_draft_pr_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Result<GitPrDraft, CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    let head_branch = run_git_with_env(env, &root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "HEAD")
        .ok_or_else(|| CoreError::PluginInvalidInput {
            detail: "cannot draft a pull request from detached HEAD".into(),
        })?;
    let (_, branches) = git_info_with_env(env, &root);
    let base_branch = detect_default_base_branch(env, &root, &branches);
    let mut base_branches: Vec<String> = branches
        .into_iter()
        .filter(|b| b != &head_branch)
        .collect();
    if !base_branches.iter().any(|b| b == &base_branch) && base_branch != head_branch {
        base_branches.insert(0, base_branch.clone());
    }
    let sync = git_sync_status_with_env(env, &root);
    let base_ref = if run_git_with_env(
        env,
        &root,
        &["rev-parse", "--verify", &format!("origin/{base_branch}")],
    )
    .is_some()
    {
        format!("origin/{base_branch}")
    } else {
        base_branch.clone()
    };
    let range = format!("{base_ref}..HEAD");
    let commits: Vec<String> = run_git_with_env(
        env,
        &root,
        &["log", "--format=%s", "--max-count=30", &range],
    )
    .unwrap_or_default()
    .lines()
    .map(str::trim)
    .filter(|line| !line.is_empty())
    .map(str::to_string)
    .collect();
    let ahead_of_base = commits.len() as u32;
    let title = if commits.len() == 1 {
        commits[0].clone()
    } else {
        humanize_branch_title(&head_branch)
    };
    let stat = run_git_with_env(
        env,
        &root,
        &["diff", "--stat", &format!("{base_ref}...HEAD")],
    )
    .unwrap_or_default();
    let mut body = String::from("## Summary\n");
    if commits.is_empty() {
        body.push_str("- Describe the changes in this pull request.\n");
    } else {
        for subject in &commits {
            body.push_str("- ");
            body.push_str(subject);
            body.push('\n');
        }
    }
    let stat_trimmed = stat.trim();
    if !stat_trimmed.is_empty() {
        body.push_str("\n## Diff Stat\n```\n");
        body.push_str(stat_trimmed);
        body.push_str("\n```\n");
    }
    Ok(GitPrDraft {
        head_branch,
        base_branch,
        title,
        body,
        has_upstream: sync.upstream.is_some(),
        ahead_of_base,
        base_branches,
    })
}

/// Create a GitHub Pull Request via `gh pr create`. Optionally pushes the
/// current branch first when no upstream exists or local commits are unpushed.
pub fn git_create_pr_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
    title: &str,
    body: &str,
    base: Option<&str>,
    draft: bool,
    push_if_needed: bool,
) -> Result<GitPrStatus, CoreError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "pull request title cannot be empty".into(),
        });
    }
    let root = resolve_repo_root_with_env(env, cwd)?;
    let _head = run_git_with_env(env, &root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "HEAD")
        .ok_or_else(|| CoreError::PluginInvalidInput {
            detail: "cannot create a pull request from detached HEAD".into(),
        })?;
    if push_if_needed {
        let sync = git_sync_status_with_env(env, &root);
        if sync.upstream.is_none() || sync.ahead > 0 {
            git_push_with_env(env, &root)?;
        }
    }
    let mut args = vec![
        "pr".to_string(),
        "create".to_string(),
        "--title".to_string(),
        title.to_string(),
        "--body".to_string(),
        body.to_string(),
    ];
    if let Some(base_branch) = base.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--base".to_string());
        args.push(base_branch.to_string());
    }
    if draft {
        args.push("--draft".to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = env
        .process
        .run_captured(
            &root,
            "gh",
            &arg_refs,
            &[("GH_PROMPT_DISABLED", "1")],
            std::time::Duration::from_secs(30),
        )
        .map_err(|detail| CoreError::Internal {
            detail: format!("failed to invoke gh pr create: {detail}"),
        })?;
    if !out.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(CoreError::Internal {
            detail: if msg.is_empty() {
                "gh pr create failed".into()
            } else {
                msg
            },
        });
    }
    if let Some(status) = git_pr_status_with_env(env, &root) {
        return Ok(status);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let url = stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("http://") || line.starts_with("https://"))
        .unwrap_or("")
        .to_string();
    let number = url
        .rsplit('/')
        .next()
        .and_then(|seg| seg.parse::<u64>().ok())
        .unwrap_or(0);
    Ok(GitPrStatus {
        number,
        title: title.to_string(),
        url,
        state: "OPEN".to_string(),
        is_draft: draft,
        checks_passed: 0,
        checks_failed: 0,
        checks_pending: 0,
        checks_total: 0,
    })
}

/// Synthesize a concise Conventional Commit message draft from staged changes.
pub fn git_draft_commit_message_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Result<String, CoreError> {
    let root = resolve_repo_root_with_env(env, cwd)?;
    let raw = run_git_with_env(
        env,
        &root,
        &[
            "diff",
            "--cached",
            "--name-status",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
        ],
    )
    .unwrap_or_default();
    let mut entries: Vec<(char, String)> = Vec::new();
    let mut parts = raw.split('\0').filter(|s| !s.is_empty());
    while let Some(status_raw) = parts.next() {
        let status = status_raw.chars().next().unwrap_or('M');
        if matches!(status, 'R' | 'C') {
            let _old = parts.next();
            if let Some(new_path) = parts.next() {
                entries.push((status, new_path.to_string()));
            }
        } else if let Some(path) = parts.next() {
            entries.push((status, path.to_string()));
        }
    }
    if entries.is_empty() {
        return Err(CoreError::PluginInvalidInput {
            detail: "no staged changes to draft a commit message from".into(),
        });
    }

    let all_docs = entries
        .iter()
        .all(|(_, p)| p.ends_with(".md") || p.starts_with("docs/"));
    let all_tests = entries
        .iter()
        .all(|(_, p)| p.contains("test") || p.contains("spec"));
    let all_added = entries.iter().all(|(s, _)| *s == 'A');
    let all_deleted = entries.iter().all(|(s, _)| *s == 'D');
    let kind = if all_docs {
        "docs"
    } else if all_tests {
        "test"
    } else if all_added {
        "feat"
    } else {
        "chore"
    };

    let scope = entries
        .first()
        .and_then(|(_, p)| {
            let mut segs = p.split('/');
            let first = segs.next()?;
            if matches!(first, "apps" | "crates" | "packages" | "sdk") {
                segs.next()
            } else if entries.iter().all(|(_, other)| other.starts_with(&format!("{first}/"))) {
                Some(first)
            } else {
                None
            }
        })
        .filter(|s| !s.is_empty() && s.len() <= 24);

    let verb = if all_added {
        "add"
    } else if all_deleted {
        "remove"
    } else {
        "update"
    };

    let file_names: Vec<&str> = entries
        .iter()
        .map(|(_, p)| p.rsplit('/').next().unwrap_or(p.as_str()))
        .collect();
    let target = if file_names.len() == 1 {
        file_names[0].to_string()
    } else if file_names.len() == 2 {
        format!("{} and {}", file_names[0], file_names[1])
    } else {
        format!("{} and {} other files", file_names[0], file_names.len() - 1)
    };

    Ok(match scope {
        Some(sc) => format!("{kind}({sc}): {verb} {target}"),
        None => format!("{kind}: {verb} {target}"),
    })
}

/// Query PR and CI check status for the current branch via `gh` CLI.
/// Returns `None` silently if `gh` is unavailable, unauthenticated, or no PR exists.
pub fn git_pr_status_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Option<GitPrStatus> {
    let root = resolve_repo_root_with_env(env, cwd).ok()?;
    let out = env
        .process
        .run_captured(
            &root,
            "gh",
            &[
                "pr",
                "view",
                "--json",
                "number,title,url,state,isDraft,statusCheckRollup",
            ],
            &[("GH_PROMPT_DISABLED", "1")],
            std::time::Duration::from_secs(6),
        )
        .ok()
        .filter(|res| res.success())?;
    parse_gh_pr_status(&out.stdout)
}

fn parse_gh_pr_status(stdout: &[u8]) -> Option<GitPrStatus> {
    let value: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    let number = value.get("number")?.as_u64()?;
    let title = value.get("title")?.as_str()?.to_string();
    let url = value.get("url")?.as_str()?.to_string();
    let state = value
        .get("state")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("OPEN")
        .to_string();
    let is_draft = value
        .get("isDraft")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let mut passed = 0_u32;
    let mut failed = 0_u32;
    let mut pending = 0_u32;
    if let Some(items) = value
        .get("statusCheckRollup")
        .and_then(serde_json::Value::as_array)
    {
        for item in items {
            let conclusion = item
                .get("conclusion")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let status = item
                .get("status")
                .and_then(serde_json::Value::as_str)
                .or_else(|| item.get("state").and_then(serde_json::Value::as_str))
                .unwrap_or("");
            match conclusion.to_ascii_uppercase().as_str() {
                "SUCCESS" | "NEUTRAL" | "SKIPPED" => passed += 1,
                "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
                | "STALE" => failed += 1,
                _ => match status.to_ascii_uppercase().as_str() {
                    "SUCCESS" => passed += 1,
                    "FAILURE" | "ERROR" => failed += 1,
                    _ => pending += 1,
                },
            }
        }
    }
    let total = passed + failed + pending;
    Some(GitPrStatus {
        number,
        title,
        url,
        state,
        is_draft,
        checks_passed: passed,
        checks_failed: failed,
        checks_pending: pending,
        checks_total: total,
    })
}

const PR_LOG_PER_CHECK_MAX_BYTES: usize = 8 * 1024;
const PR_LOG_PER_CHECK_MAX_LINES: usize = 100;
const PR_LOG_TOTAL_MAX_BYTES: usize = 24 * 1024;
const PR_LOG_MAX_CHECKS: usize = 4;

fn parse_gh_actions_ids(link: &str) -> (Option<String>, Option<String>) {
    let mut run_id = None;
    let mut job_id = None;
    let segments: Vec<&str> = link.split('/').collect();
    for pair in segments.windows(2) {
        match pair[0] {
            "runs" => {
                let candidate = pair[1].split(['?', '#']).next().unwrap_or("");
                if !candidate.is_empty() && candidate.chars().all(|c| c.is_ascii_digit()) {
                    run_id = Some(candidate.to_string());
                }
            }
            "job" | "jobs" => {
                let candidate = pair[1].split(['?', '#']).next().unwrap_or("");
                if !candidate.is_empty() && candidate.chars().all(|c| c.is_ascii_digit()) {
                    job_id = Some(candidate.to_string());
                }
            }
            _ => {}
        }
    }
    (run_id, job_id)
}

fn strip_ansi_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if matches!(chars.peek(), Some('[')) {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

fn tail_log_excerpt(raw: &str, max_bytes: usize, max_lines: usize) -> (String, bool) {
    let cleaned = strip_ansi_escapes(raw);
    let lines: Vec<&str> = cleaned.lines().collect();
    let mut truncated = false;
    let slice = if lines.len() > max_lines {
        truncated = true;
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..]
    };
    let joined = slice.join("\n");
    if joined.len() <= max_bytes {
        return (joined.trim().to_string(), truncated);
    }
    let mut start = joined.len() - max_bytes;
    while start < joined.len() && !joined.is_char_boundary(start) {
        start += 1;
    }
    let tail = joined[start..].trim_start_matches('\n').trim().to_string();
    (tail, true)
}

fn parse_gh_failed_checks_from_pr_view(stdout: &[u8]) -> Option<(u64, String, String, Vec<GitPrFailedCheck>)> {
    let value: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    let number = value.get("number")?.as_u64()?;
    let title = value.get("title")?.as_str()?.to_string();
    let url = value.get("url")?.as_str()?.to_string();
    let mut failed = Vec::new();
    if let Some(items) = value
        .get("statusCheckRollup")
        .and_then(serde_json::Value::as_array)
    {
        for item in items {
            let conclusion = item
                .get("conclusion")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let status = item
                .get("status")
                .and_then(serde_json::Value::as_str)
                .or_else(|| item.get("state").and_then(serde_json::Value::as_str))
                .unwrap_or("");
            let is_failed = matches!(
                conclusion.to_ascii_uppercase().as_str(),
                "FAILURE"
                    | "TIMED_OUT"
                    | "CANCELLED"
                    | "ACTION_REQUIRED"
                    | "STARTUP_FAILURE"
                    | "STALE"
            ) || matches!(status.to_ascii_uppercase().as_str(), "FAILURE" | "ERROR");
            if !is_failed {
                continue;
            }
            let name = item
                .get("name")
                .or_else(|| item.get("context"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("CI check")
                .to_string();
            let workflow = item
                .get("workflowName")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let link = item
                .get("detailsUrl")
                .or_else(|| item.get("targetUrl"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let (run_id, job_id) = link
                .as_deref()
                .map(parse_gh_actions_ids)
                .unwrap_or((None, None));
            let state = if !conclusion.is_empty() {
                conclusion.to_string()
            } else {
                status.to_string()
            };
            failed.push(GitPrFailedCheck {
                name,
                state,
                workflow,
                link,
                run_id,
                job_id,
                log_tail: String::new(),
                log_error: None,
            });
        }
    }
    Some((number, title, url, failed))
}

fn parse_github_owner_repo(pr_url: &str) -> Option<String> {
    let without_scheme = pr_url
        .strip_prefix("https://")
        .or_else(|| pr_url.strip_prefix("http://"))?;
    let (_host, path) = without_scheme.split_once('/')?;
    let mut parts = path.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// Fetch failed CI checks and bounded failure log tails for the current branch's PR via `gh`.
pub fn git_pr_failed_logs_with_env(
    env: &crate::job::ExecutionEnvironment,
    cwd: &Path,
) -> Result<GitPrFailedLogs, String> {
    let root = resolve_repo_root_with_env(env, cwd).map_err(|e| format!("{e:?}"))?;
    let pr_out = env
        .process
        .run_captured(
            &root,
            "gh",
            &[
                "pr",
                "view",
                "--json",
                "number,title,url,statusCheckRollup",
            ],
            &[("GH_PROMPT_DISABLED", "1")],
            std::time::Duration::from_secs(10),
        )
        .map_err(|e| format!("Failed to execute `gh pr view`: {e}"))?;
    if !pr_out.success() {
        let stderr = String::from_utf8_lossy(&pr_out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "No pull request found for the current branch (ensure `gh` is authenticated).".into()
        } else {
            stderr
        });
    }
    let (pr_number, pr_title, pr_url, mut failed_checks) =
        parse_gh_failed_checks_from_pr_view(&pr_out.stdout)
            .ok_or_else(|| "Unable to parse pull request check details from `gh pr view`.".to_string())?;
    let owner_repo = parse_github_owner_repo(&pr_url);
    let mut total_bytes: usize = 0;
    let mut truncated = false;

    for (idx, check) in failed_checks.iter_mut().enumerate() {
        if idx >= PR_LOG_MAX_CHECKS || total_bytes >= PR_LOG_TOTAL_MAX_BYTES {
            truncated = true;
            break;
        }
        let Some(run_id) = check.run_id.as_deref() else {
            check.log_error = Some("External or non-Actions check (no GitHub Actions run ID).".to_string());
            continue;
        };
        let mut raw_log: Option<String> = None;
        if let Some(job_id) = check.job_id.as_deref() {
            if let Ok(out) = env.process.run_captured(
                &root,
                "gh",
                &["run", "view", run_id, "--job", job_id, "--log-failed"],
                &[("GH_PROMPT_DISABLED", "1")],
                std::time::Duration::from_secs(15),
            ) && out.success()
                && !out.stdout.is_empty()
            {
                raw_log = Some(String::from_utf8_lossy(&out.stdout).into_owned());
            } else if let Some(slug) = owner_repo.as_deref() {
                let endpoint = format!("repos/{slug}/actions/jobs/{job_id}/logs");
                if let Ok(out) = env.process.run_captured(
                    &root,
                    "gh",
                    &["api", "--allow-escape-sequences", &endpoint],
                    &[("GH_PROMPT_DISABLED", "1")],
                    std::time::Duration::from_secs(15),
                ) && out.success()
                    && !out.stdout.is_empty()
                {
                    raw_log = Some(String::from_utf8_lossy(&out.stdout).into_owned());
                }
            }
        } else if let Ok(out) = env.process.run_captured(
            &root,
            "gh",
            &["run", "view", run_id, "--log-failed"],
            &[("GH_PROMPT_DISABLED", "1")],
            std::time::Duration::from_secs(15),
        ) && out.success()
            && !out.stdout.is_empty()
        {
            raw_log = Some(String::from_utf8_lossy(&out.stdout).into_owned());
        }

        if let Some(raw) = raw_log {
            let budget = PR_LOG_PER_CHECK_MAX_BYTES
                .min(PR_LOG_TOTAL_MAX_BYTES.saturating_sub(total_bytes));
            let (excerpt, cut) = tail_log_excerpt(&raw, budget, PR_LOG_PER_CHECK_MAX_LINES);
            if cut {
                truncated = true;
            }
            total_bytes = total_bytes.saturating_add(excerpt.len());
            check.log_tail = excerpt;
        } else {
            check.log_error = Some("Unable to fetch failed job log from GitHub Actions.".to_string());
        }
    }

    Ok(GitPrFailedLogs {
        pr_number,
        pr_title,
        pr_url,
        failed_checks,
        truncated,
    })
}

fn truncate_diff(diff: String) -> (String, Option<GitDiffNote>) {
    if diff.len() <= DIFF_MAX_BYTES {
        return (diff, None);
    }
    let mut end = DIFF_MAX_BYTES;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    (diff[..end].to_string(), Some(GitDiffNote::Truncated))
}

fn untracked_diff_at(base: &Path, full: &Path) -> Option<(String, Option<GitDiffNote>)> {
    untracked_diff_at_with_env(&crate::job::ExecutionEnvironment::local(), base, full)
}

fn untracked_diff_at_with_env(
    env: &crate::job::ExecutionEnvironment,
    base: &Path,
    full: &Path,
) -> Option<(String, Option<GitDiffNote>)> {
    let meta = env.fs.metadata(full).ok()?;
    if meta.len > UNTRACKED_STAT_MAX_BYTES {
        return Some((String::new(), Some(GitDiffNote::TooLarge)));
    }
    let bytes = env.fs.read_all(full).ok()?;
    if bytes.contains(&0) {
        return Some((String::new(), Some(GitDiffNote::Binary)));
    }
    let content = String::from_utf8_lossy(&bytes).into_owned();
    Some((
        crate::tool::per_edit_diff(base, full, "", &content).unified_diff,
        None,
    ))
}

/// porcelain v1 -z parsing: (X, Y, path). Renames take the new path and skip the immediately following original-path field.
fn parse_porcelain(out: &str) -> Vec<(char, char, String)> {
    let mut entries = Vec::new();
    let mut fields = out.split('\0');
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        let mut chars = field.chars();
        let (Some(x), Some(y)) = (chars.next(), chars.next()) else {
            continue;
        };
        let path = field[3..].to_string();
        if x == 'R' || y == 'R' || x == 'C' || y == 'C' {
            // Rename/copy: the next NUL field is the original path; skip it
            fields.next();
        }
        if path.is_empty() {
            continue;
        }
        entries.push((x, y, path));
    }
    entries
}

/// numstat -z parsing: path -> (additions, deletions). Binary (- -) counts as (0,0); renames take the new path.
fn parse_numstat(out: &str) -> std::collections::HashMap<String, (u32, u32)> {
    let mut map = std::collections::HashMap::new();
    let mut fields = out.split('\0').peekable();
    while let Some(field) = fields.next() {
        let mut parts = field.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let additions = a.parse().unwrap_or(0);
        let deletions = d.parse().unwrap_or(0);
        let path = if path.is_empty() {
            // Rename: a\td\t\0old\0new\0
            let _old = fields.next();
            fields.next().unwrap_or_default().to_string()
        } else {
            path.to_string()
        };
        if path.is_empty() {
            continue;
        }
        map.insert(path, (additions, deletions));
    }
    map
}

#[cfg(test)]
fn count_file_lines(path: &Path) -> u32 {
    count_file_lines_with_env(&crate::job::ExecutionEnvironment::local(), path)
}

/// Untracked file line count: >1MB or containing NUL (binary) counts as 0; a missing final line ending adds 1 line.
fn count_file_lines_with_env(env: &crate::job::ExecutionEnvironment, path: &Path) -> u32 {
    let Ok(meta) = env.fs.metadata(path) else {
        return 0;
    };
    if !meta.is_file || meta.len > UNTRACKED_STAT_MAX_BYTES {
        return 0;
    }
    let Ok(bytes) = env.fs.read_all(path) else {
        return 0;
    };
    if bytes.contains(&0) {
        return 0;
    }
    let mut lines = bytes.iter().filter(|&&b| b == b'\n').count() as u32;
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        lines += 1;
    }
    lines
}

/// `git status` for a plugin: changed paths are made relative to the session
/// workspace, and entries outside it are dropped. This keeps a plugin session
/// opened in a repository subdirectory from reading the rest of the checkout.
pub fn git_status_read(cwd: &Path) -> Result<(Vec<GitFileChange>, Vec<GitFileChange>), CoreError> {
    ensure_repository(cwd)?;
    let (mut unstaged, mut staged) = git_status(cwd).ok_or_else(|| CoreError::Internal {
        detail: "git status returned no output".into(),
    })?;
    let root = run_git_checked(cwd, &["rev-parse", "--show-toplevel"])?;
    let root = Path::new(root.trim());
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let cwd = cwd.canonicalize().map_err(|error| CoreError::Internal {
        detail: error.to_string(),
    })?;
    let prefix = cwd
        .strip_prefix(&root)
        .ok()
        .map(|prefix| prefix.to_string_lossy().replace('\\', "/"))
        .filter(|prefix| !prefix.is_empty());
    if let Some(prefix) = prefix {
        let prefix = format!("{prefix}/");
        let scope = |changes: Vec<GitFileChange>| {
            changes
                .into_iter()
                .filter_map(|mut change| {
                    let stripped = change.path.strip_prefix(&prefix).map(str::to_owned);
                    stripped.map(|path| {
                        change.path = path;
                        change
                    })
                })
                .collect::<Vec<_>>()
        };
        unstaged = scope(unstaged);
        staged = scope(staged);
    }
    Ok((unstaged, staged))
}

/// `git diff` for one workspace-relative path. Reads are hardened by
/// `run_git` (hooks, fsmonitor and external helpers disabled).
pub fn git_diff_read(
    cwd: &Path,
    path: &str,
    staged: bool,
) -> Result<(String, Option<GitDiffNote>), CoreError> {
    validate_relative_path(path)?;
    ensure_repository(cwd)?;
    let out = if staged {
        run_git(
            cwd,
            &[
                "diff",
                "--cached",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--",
                path,
            ],
        )
    } else {
        run_git(
            cwd,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--",
                path,
            ],
        )
    }
    .unwrap_or_default();
    if !out.trim().is_empty() {
        return Ok(truncate_diff(out));
    }
    if !staged {
        let status = run_git(
            cwd,
            &["status", "--porcelain", "--untracked-files=all", "--", path],
        )
        .unwrap_or_default();
        if status.lines().any(|line| line.starts_with("??")) {
            let full = cwd.join(path);
            if let Some(diff) = untracked_diff_at(cwd, &full) {
                return Ok(diff);
            }
        }
    }
    Ok((String::new(), None))
}

pub fn git_log_read(
    cwd: &Path,
    limit: Option<u32>,
    path: Option<&str>,
) -> Result<Vec<GitCommit>, CoreError> {
    ensure_repository(cwd)?;
    if let Some(path) = path {
        validate_relative_path(path)?;
    }
    let limit = limit.unwrap_or(DEFAULT_LOG_LIMIT).clamp(1, MAX_LOG_LIMIT);
    let mut args = vec![
        "log".to_string(),
        format!("-{limit}"),
        "--no-color".to_string(),
        "--format=%H%x1f%s%x1f%ct%x1e".to_string(),
    ];
    // `.` keeps a session opened in a repository subdirectory from reading
    // history that only touches files outside its workspace.
    args.push("--".into());
    args.push(path.unwrap_or(".").to_owned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_git_checked(cwd, &refs)?;
    let mut commits = Vec::new();
    for record in output.split('\x1e') {
        let record = record.trim_matches(['\n', '\r']);
        if record.is_empty() {
            continue;
        }
        let mut fields = record.splitn(3, '\x1f');
        let (Some(sha), Some(subject), Some(timestamp)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        commits.push(GitCommit {
            sha: sha.to_owned(),
            subject: subject.chars().take(4096).collect(),
            timestamp: timestamp.trim().parse().unwrap_or(0),
        });
    }
    Ok(commits)
}

pub fn git_show_read(
    cwd: &Path,
    rev: &str,
    path: Option<&str>,
) -> Result<(String, bool), CoreError> {
    validate_rev(rev)?;
    ensure_repository(cwd)?;
    if let Some(path) = path {
        validate_relative_path(path)?;
    }
    let mut args = vec![
        "show".to_string(),
        "--no-color".to_string(),
        "--no-ext-diff".to_string(),
        "--no-textconv".to_string(),
        rev.to_owned(),
    ];
    // A commit patch is repo-wide by default; `-- .` scopes it to the session
    // workspace when the session cwd is a subdirectory.
    args.push("--".into());
    args.push(path.unwrap_or(".").to_owned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_git_checked(cwd, &refs)?;
    Ok(cap_text(output))
}

pub fn git_branches_read(cwd: &Path) -> Result<(Option<String>, Vec<String>), CoreError> {
    ensure_repository(cwd)?;
    let current = run_git_checked(cwd, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_owned();
    let current = (!current.is_empty() && current != "HEAD").then_some(current);
    let branches = run_git_checked(
        cwd,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )?
    .lines()
    .map(str::trim)
    .filter(|line| !line.is_empty())
    .map(str::to_owned)
    .collect();
    Ok((current, branches))
}

/// The plugin API accepts only workspace-relative paths: no absolute path, no
/// `.`/`..` component, no repository metadata.
pub fn validate_relative_path(path: &str) -> Result<(), CoreError> {
    let path = Path::new(path.trim());
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || !path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        || path.components().any(|part| match part {
            std::path::Component::Normal(name) => name
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(".git")),
            _ => false,
        })
    {
        return Err(CoreError::PluginInvalidInput {
            detail: "the Git path must be a workspace-relative path without `.git`".into(),
        });
    }
    Ok(())
}

fn validate_rev(rev: &str) -> Result<(), CoreError> {
    let valid = !rev.is_empty()
        && rev.len() <= 200
        && !rev.starts_with('-')
        && rev
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._/@{}^~-".contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(CoreError::PluginInvalidInput {
            detail: "the Git revision is invalid".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_porcelain_handles_rename_untracked_and_modified() {
        let out = "R  new.txt\0old.txt\0?? untracked.txt\0 M mod.txt\0M  staged.txt\0";
        let entries = parse_porcelain(out);
        assert_eq!(
            entries,
            vec![
                ('R', ' ', "new.txt".to_string()),
                ('?', '?', "untracked.txt".to_string()),
                (' ', 'M', "mod.txt".to_string()),
                ('M', ' ', "staged.txt".to_string()),
            ]
        );
    }

    #[test]
    fn parse_numstat_handles_rename_binary_and_normal() {
        let out = "3\t1\t\0old.txt\0new.txt\0-\t-\tbin.png\x0010\t2\tplain.txt\0";
        let map = parse_numstat(out);
        assert_eq!(map.get("new.txt"), Some(&(3, 1)));
        assert_eq!(map.get("bin.png"), Some(&(0, 0)));
        assert_eq!(map.get("plain.txt"), Some(&(10, 2)));
        assert_eq!(map.get("old.txt"), None, "renames map to the new path");
    }

    #[test]
    fn read_only_helpers_return_status_log_show_and_branches() {
        let dir = std::env::temp_dir().join(format!(
            "pig-git-read-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create repo");
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_AUTHOR_NAME", "Pig Test")
                .env("GIT_AUTHOR_EMAIL", "pig@example.test")
                .env("GIT_COMMITTER_NAME", "Pig Test")
                .env("GIT_COMMITTER_EMAIL", "pig@example.test")
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q"]);
        std::fs::write(dir.join("file.txt"), "one\ntwo\n").expect("write file");
        run(&["add", "file.txt"]);
        run(&["commit", "-q", "-m", "initial commit"]);
        std::fs::write(dir.join("file.txt"), "one\ntwo\nthree\n").expect("modify file");

        let (unstaged, staged) = git_status_read(&dir).expect("status");
        assert!(staged.is_empty());
        assert!(unstaged.iter().any(|change| change.path == "file.txt"));
        let (tracked_diff, _) = git_diff_read(&dir, "file.txt", false).expect("tracked diff");
        assert!(tracked_diff.contains("+three"));
        std::fs::write(dir.join("new.txt"), "new\n").expect("untracked file");
        let (untracked_diff, _) = git_diff_read(&dir, "new.txt", false).expect("untracked diff");
        assert!(untracked_diff.contains("+new"), "{untracked_diff}");
        let commits = git_log_read(&dir, Some(5), None).expect("log");
        assert_eq!(commits[0].subject, "initial commit");
        let (show, truncated) = git_show_read(&dir, "HEAD", None).expect("show");
        assert!(!truncated);
        assert!(show.contains("initial commit"));
        let (current, branches) = git_branches_read(&dir).expect("branches");
        assert!(current.is_some());
        assert!(!branches.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_scopes_changes_to_a_subdirectory_workspace() {
        let dir = std::env::temp_dir().join(format!(
            "pig-git-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("sub")).expect("create repo");
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_AUTHOR_NAME", "Pig Test")
                .env("GIT_AUTHOR_EMAIL", "pig@example.test")
                .env("GIT_COMMITTER_NAME", "Pig Test")
                .env("GIT_COMMITTER_EMAIL", "pig@example.test")
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        std::fs::write(dir.join("outside.txt"), "outside\n").expect("outside");
        std::fs::write(dir.join("sub/inside.txt"), "inside\n").expect("inside");
        run(&["init", "-q"]);
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "initial"]);
        std::fs::write(dir.join("outside.txt"), "outside changed\n").expect("outside");
        std::fs::write(dir.join("sub/inside.txt"), "inside changed\n").expect("inside");
        let (unstaged, _) = git_status_read(&dir.join("sub")).expect("status");
        assert_eq!(unstaged.len(), 1, "{unstaged:?}");
        assert_eq!(unstaged[0].path, "inside.txt");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn count_file_lines_counts_partial_last_line() {
        let dir = std::env::temp_dir().join(format!("pig-git-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("f.txt");
        std::fs::write(&file, "a\nb\nc").unwrap();
        assert_eq!(count_file_lines(&file), 3);
        std::fs::write(&file, "a\nb\n").unwrap();
        assert_eq!(count_file_lines(&file), 2);
        std::fs::write(&file, [b'a', 0, b'b']).unwrap();
        assert_eq!(count_file_lines(&file), 0, "NUL bytes mean binary");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_ops_stage_unstage_discard_commit_and_detailed_diff() {
        let dir = std::env::temp_dir().join(format!(
            "pig-git-write-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create repo");
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_AUTHOR_NAME", "Pig Test")
                .env("GIT_AUTHOR_EMAIL", "pig@example.test")
                .env("GIT_COMMITTER_NAME", "Pig Test")
                .env("GIT_COMMITTER_EMAIL", "pig@example.test")
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q"]);
        run(&["config", "core.autocrlf", "false"]);
        run(&["config", "user.name", "Pig Test"]);
        run(&["config", "user.email", "pig@example.test"]);

        let env = crate::job::ExecutionEnvironment::local();
        // Unborn HEAD stage & unstage
        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        git_stage_with_env(&env, &dir, &["a.txt".to_string()]).expect("stage unborn");
        let (unstaged, staged) = git_status_with_env(&env, &dir).expect("status");
        assert!(unstaged.is_empty());
        assert_eq!(staged.len(), 1);
        git_unstage_with_env(&env, &dir, &["a.txt".to_string()]).expect("unstage unborn");
        let (unstaged, staged) = git_status_with_env(&env, &dir).expect("status");
        assert_eq!(unstaged.len(), 1);
        assert!(staged.is_empty());

        // Commit initial file
        git_stage_with_env(&env, &dir, &["a.txt".to_string()]).expect("stage a");
        let first = git_commit_with_env(&env, &dir, "initial commit").expect("commit initial");
        assert_eq!(first.subject, "initial commit");
        assert!(!first.sha.is_empty());

        // Detailed diff includes old_content & new_content
        std::fs::write(dir.join("a.txt"), "hello\nworld\n").unwrap();
        let detail = git_diff_detailed_with_env(&env, &dir, "a.txt", false);
        assert!(detail.diff.contains("+world"));
        assert_eq!(detail.old_content.as_deref(), Some("hello\n"));
        assert_eq!(detail.new_content.as_deref(), Some("hello\nworld\n"));

        // Discard tracked + untracked changes
        std::fs::write(dir.join("junk.txt"), "temp\n").unwrap();
        git_discard_with_env(&env, &dir, &["a.txt".to_string(), "junk.txt".to_string()])
            .expect("discard");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "hello\n");
        assert!(!dir.join("junk.txt").exists());

        // Empty discard & path traversal rejected
        assert!(git_discard_with_env(&env, &dir, &[]).is_err());
        assert!(git_stage_with_env(&env, &dir, &["../escape.txt".to_string()]).is_err());
        assert!(git_commit_with_env(&env, &dir, "   ").is_err());

        // Draft commit message from staged changes
        std::fs::write(dir.join("a.txt"), "hello\nsecond\n").unwrap();
        git_stage_with_env(&env, &dir, &["a.txt".to_string()]).expect("stage second");
        let draft = git_draft_commit_message_with_env(&env, &dir).expect("draft");
        assert!(draft.contains("a.txt"), "{draft}");

        // Reject commit when repository pre-commit hook fails (verifies hooks are NOT disabled)
        let hooks_dir = dir.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks_dir).unwrap();
        let hook_path = hooks_dir.join("pre-commit");
        std::fs::write(&hook_path, "#!/bin/sh\necho 'hook blocked commit' >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&hook_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&hook_path, perms).unwrap();
        }
        let hook_err = git_commit_with_env(&env, &dir, "should be blocked by hook")
            .expect_err("pre-commit hook must run and block commit");
        let hook_detail = format!("{hook_err:?}");
        assert!(
            hook_detail.contains("hook blocked commit"),
            "unexpected hook error: {hook_detail}"
        );
        std::fs::remove_file(&hook_path).unwrap();

        let second = git_commit_with_env(&env, &dir, &draft).expect("commit after removing hook");
        assert_eq!(second.subject, draft);

        // Subdirectory workspace: repo-root-relative path must resolve correctly for both unstaged and staged diffs
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        let initial_sub = "alpha\nbeta\ngamma\ndelta\n";
        std::fs::write(sub.join("sub.txt"), initial_sub).unwrap();
        git_stage_with_env(&env, &sub, &["nested/sub.txt".to_string()]).expect("stage sub");
        let sub_staged = git_diff_detailed_with_env(&env, &sub, "nested/sub.txt", true);
        assert!(sub_staged.diff.contains("+alpha"), "staged subdir diff: {}", sub_staged.diff);
        assert_eq!(sub_staged.new_content.as_deref(), Some(initial_sub));
        git_commit_with_env(&env, &sub, "add sub").expect("commit sub");
        std::fs::write(sub.join("sub.txt"), format!("{initial_sub}two\n")).unwrap();
        let sub_unstaged = git_diff_detailed_with_env(&env, &sub, "nested/sub.txt", false);
        assert!(sub_unstaged.diff.contains("+two"), "unstaged subdir diff: {}", sub_unstaged.diff);
        assert_eq!(sub_unstaged.old_content.as_deref(), Some(initial_sub));
        assert_eq!(sub_unstaged.new_content.as_deref(), Some("alpha\nbeta\ngamma\ndelta\ntwo\n"));
        git_discard_with_env(&env, &sub, &["nested/sub.txt".to_string()]).expect("discard sub");

        // Tracked binary file returns GitDiffNote::Binary with empty patch
        std::fs::write(dir.join("img.bin"), [0u8, 1, 2, 3, 255]).unwrap();
        git_stage_with_env(&env, &dir, &["img.bin".to_string()]).expect("stage bin");
        git_commit_with_env(&env, &dir, "add bin").expect("commit bin");
        std::fs::write(dir.join("img.bin"), [0u8, 9, 8, 7, 255]).unwrap();
        let bin_detail = git_diff_detailed_with_env(&env, &dir, "img.bin", false);
        assert_eq!(bin_detail.note, Some(GitDiffNote::Binary));
        assert!(bin_detail.diff.is_empty());
        assert!(bin_detail.old_content.is_none());
        git_discard_with_env(&env, &dir, &["img.bin".to_string()]).expect("discard bin");

        // Staged rename resolves old_content from HEAD:{old_path} instead of empty string
        run(&["mv", "nested/sub.txt", "nested/renamed.txt"]);
        let renamed_sub = format!("{initial_sub}renamed\n");
        std::fs::write(sub.join("renamed.txt"), &renamed_sub).unwrap();
        git_stage_with_env(&env, &dir, &["nested/renamed.txt".to_string()]).expect("stage rename");
        let rename_detail = git_diff_detailed_with_env(&env, &dir, "nested/renamed.txt", true);
        assert_eq!(rename_detail.old_content.as_deref(), Some(initial_sub));
        assert_eq!(rename_detail.new_content.as_deref(), Some(renamed_sub.as_str()));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn git_pr_failed_logs_serializes_expected_camel_case_keys() {
        let payload = GitPrFailedLogs {
            pr_number: 34,
            pr_title: "feat: review".to_string(),
            pr_url: "https://github.com/example/repo/pull/34".to_string(),
            failed_checks: vec![GitPrFailedCheck {
                name: "ci".to_string(),
                state: "FAILURE".to_string(),
                workflow: Some("CI".to_string()),
                link: None,
                run_id: Some("100".to_string()),
                job_id: Some("200".to_string()),
                log_tail: "boom".to_string(),
                log_error: None,
            }],
            truncated: false,
        };
        let value = serde_json::to_value(&payload).expect("serialize");
        assert_eq!(value["prNumber"], 34);
        assert_eq!(value["prTitle"], "feat: review");
        assert_eq!(value["prUrl"], "https://github.com/example/repo/pull/34");
        assert_eq!(value["failedChecks"][0]["runId"], "100");
        assert_eq!(value["failedChecks"][0]["jobId"], "200");
        assert_eq!(value["failedChecks"][0]["logTail"], "boom");
    }

    #[test]
    fn parse_gh_pr_status_counts_check_rollup() {
        let sample = br#"{
            "number": 34,
            "title": "feat: diff review",
            "url": "https://github.com/example/repo/pull/34",
            "state": "OPEN",
            "isDraft": false,
            "statusCheckRollup": [
                {"conclusion": "SUCCESS", "status": "COMPLETED"},
                {"conclusion": "FAILURE", "status": "COMPLETED"},
                {"conclusion": "", "status": "IN_PROGRESS"}
            ]
        }"#;
        let parsed = parse_gh_pr_status(sample).expect("parse pr");
        assert_eq!(parsed.number, 34);
        assert_eq!(parsed.checks_passed, 1);
        assert_eq!(parsed.checks_failed, 1);
        assert_eq!(parsed.checks_pending, 1);
        assert_eq!(parsed.checks_total, 3);
    }

    #[test]
    fn parse_gh_actions_ids_extracts_run_and_job_ids() {
        assert_eq!(
            parse_gh_actions_ids(
                "https://github.com/zhuwjin/pig-code/actions/runs/48823029784/job/150116735355"
            ),
            (
                Some("48823029784".to_string()),
                Some("150116735355".to_string())
            )
        );
        assert_eq!(
            parse_gh_actions_ids("https://github.com/zhuwjin/pig-code/actions/runs/9911?pr=44"),
            (Some("9911".to_string()), None)
        );
        assert_eq!(
            parse_github_owner_repo("https://github.com/zhuwjin/pig-code/pull/44"),
            Some("zhuwjin/pig-code".to_string())
        );
    }

    #[test]
    fn parse_gh_failed_checks_filters_failures_and_tails_ansi_logs() {
        let sample = br#"{
            "number": 44,
            "title": "feat: bot capabilities",
            "url": "https://github.com/zhuwjin/pig-code/pull/44",
            "statusCheckRollup": [
                {
                    "name": "check (ubuntu-latest)",
                    "workflowName": "CI",
                    "conclusion": "SUCCESS",
                    "status": "COMPLETED",
                    "detailsUrl": "https://github.com/zhuwjin/pig-code/actions/runs/100/job/200"
                },
                {
                    "name": "check (macos-latest)",
                    "workflowName": "CI",
                    "conclusion": "FAILURE",
                    "status": "COMPLETED",
                    "detailsUrl": "https://github.com/zhuwjin/pig-code/actions/runs/100/job/201"
                }
            ]
        }"#;
        let (num, title, url, failed) =
            parse_gh_failed_checks_from_pr_view(sample).expect("parse failed checks");
        assert_eq!(num, 44);
        assert_eq!(title, "feat: bot capabilities");
        assert_eq!(url, "https://github.com/zhuwjin/pig-code/pull/44");
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].name, "check (macos-latest)");
        assert_eq!(failed[0].workflow.as_deref(), Some("CI"));
        assert_eq!(failed[0].run_id.as_deref(), Some("100"));
        assert_eq!(failed[0].job_id.as_deref(), Some("201"));

        let noisy = "line1\n\x1b[31merror[E0433]\x1b[0m: missing crate\nline3\nline4";
        let (tail, truncated) = tail_log_excerpt(noisy, 256, 3);
        assert!(truncated);
        assert_eq!(tail, "error[E0433]: missing crate\nline3\nline4");
    }

    #[test]
    fn create_delete_branch_fetch_pull_and_draft_pr_work_against_local_bare_remote() {
        let env = crate::job::ExecutionEnvironment::local();
        let base = std::env::temp_dir().join(format!(
            "pig-git-flow-{}-{}",
            std::process::id(),
            crate::model_io::now_ms()
        ));
        let remote_dir = base.join("remote.git");
        let work_dir = base.join("work");
        let peer_dir = base.join("peer");
        std::fs::create_dir_all(&remote_dir).unwrap();
        std::fs::create_dir_all(&work_dir).unwrap();

        let git = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .status()
                .expect("run git");
            assert!(status.success(), "git {:?} failed in {}", args, dir.display());
        };

        git(&remote_dir, &["init", "--bare", "-b", "main"]);
        git(&work_dir, &["init", "-b", "main"]);
        git(&work_dir, &["config", "user.email", "test@example.com"]);
        git(&work_dir, &["config", "user.name", "Test"]);
        std::fs::write(work_dir.join("README.md"), "hello\n").unwrap();
        git(&work_dir, &["add", "README.md"]);
        git(&work_dir, &["commit", "-m", "initial commit"]);
        git(
            &work_dir,
            &["remote", "add", "origin", remote_dir.to_str().unwrap()],
        );
        git(&work_dir, &["push", "-u", "origin", "main"]);

        // Clone peer and push one commit so work_dir is behind by 1
        git(
            &base,
            &["clone", remote_dir.to_str().unwrap(), peer_dir.to_str().unwrap()],
        );
        git(&peer_dir, &["config", "user.email", "peer@example.com"]);
        git(&peer_dir, &["config", "user.name", "Peer"]);
        std::fs::write(peer_dir.join("README.md"), "hello\nfrom peer\n").unwrap();
        git(&peer_dir, &["add", "README.md"]);
        git(&peer_dir, &["commit", "-m", "peer update"]);
        git(&peer_dir, &["push"]);

        let fetched = git_fetch_with_env(&env, &work_dir).expect("fetch");
        assert_eq!(fetched.upstream.as_deref(), Some("origin/main"));
        assert_eq!(fetched.ahead, 0);
        assert_eq!(fetched.behind, 1);

        let pulled = git_pull_with_env(&env, &work_dir, false).expect("ff-only pull");
        assert_eq!(pulled.behind, 0);
        assert_eq!(
            std::fs::read_to_string(work_dir.join("README.md"))
                .unwrap()
                .replace("\r\n", "\n"),
            "hello\nfrom peer\n"
        );

        // Create a feature branch, commit on it, and draft a PR
        let created = git_create_branch_with_env(&env, &work_dir, "feat/add-usage", None)
            .expect("create branch");
        assert_eq!(created, "feat/add-usage");
        std::fs::write(work_dir.join("usage.rs"), "pub fn report() {}\n").unwrap();
        git(&work_dir, &["add", "usage.rs"]);
        git(&work_dir, &["commit", "-m", "feat(usage): add report"]);

        let draft = git_draft_pr_with_env(&env, &work_dir).expect("draft pr");
        assert_eq!(draft.head_branch, "feat/add-usage");
        assert_eq!(draft.base_branch, "main");
        assert_eq!(draft.title, "feat(usage): add report");
        assert!(!draft.has_upstream);
        assert_eq!(draft.ahead_of_base, 1);
        assert!(draft.body.contains("feat(usage): add report"));

        // Switch back to main and reject invalid branch name
        checkout_with_env(&env, &work_dir, "main").expect("checkout main");
        assert!(git_create_branch_with_env(&env, &work_dir, "bad..name", None).is_err());
        // Cannot delete unmerged feature branch with safe -d
        assert!(git_delete_branch_with_env(&env, &work_dir, "feat/add-usage").is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
