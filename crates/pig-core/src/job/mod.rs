//! Session-scoped shell and subagent tasks share one registry and JobChange
//! channel. Task facts and the notification outbox live in SQLite; watchers
//! publish terminal snapshots only after output is drained. Foreground commands
//! that time out continue in the background, and their spill file
//! ({data_dir}/sessions/{session_id}/tool-results/{id}.log) keeps the full
//! output. Entries still running in the foreground are hidden
//! from snapshots (a plain command is not a background task); foreground is
//! flipped only when a timeout converts it to a background task, making it
//! visible on screen.

use crate::NoConsoleExt as _;
use std::path::{Path, PathBuf};

mod access;
mod env;
pub mod notification;
mod output;
mod process;
mod pty;
mod registry;
mod sandbox;
mod shell;
mod spill;
#[cfg(test)]
mod tests;

pub use access::{
    CredentialGrant, SandboxDenialView, credential_grant, credential_write_is_high_risk,
    metadata_carve_outs, sandbox_read_denial,
};
pub use env::{
    CapturedOutput, EnvCapabilities, EnvOs, EnvironmentKind, EnvironmentResolver,
    EnvironmentResolverHandle, ExecutionEnvironment, ExecutorFileSystem, FsDirEntry, FsMetadata,
    LocalFileSystem, LocalProcessService, PathStyle, ProcessBackgroundRequest, ProcessRunRequest,
    ProcessService,
};
pub use notification::JobChange;
pub use output::OutputDeltaSink;
pub(crate) use output::with_tool_output_stream;
pub use process::{ForegroundOutcome, run_foreground, spawn_background, stop_job};
pub use pty::{
    DEFAULT_PTY_START_YIELD_MS, DEFAULT_PTY_WRITE_YIELD_MS, MAX_PTY_SESSIONS, PtyOutcome,
    PtySessionManager, PtyStartRequest,
};
pub(crate) use process::{
    ManagedChild, ProcessJob, request_job_stop_with_agents, spawn as spawn_managed,
    stop_job_with_agents,
};
pub use registry::{
    AgentRunMetadata, ReadState, SessionToolState, JobEntry, JobRegistry,
    mark_agent_job_started, note_output, register_agent_run_queued, register_agent_job,
    register_agent_job_queued, snapshot, tail_chars,
};

pub(crate) use registry::{
    JobWaitInterest, mark_agent_notification_delivered, release_agent_mailbox,
    job_wait_is_pending, job_wait_pending,
};

pub use sandbox::AdditionalPermissions;
pub use sandbox::MissingPathBehavior;
pub use sandbox::PlatformSandboxStatus;
pub use sandbox::SandboxAccess;
pub use sandbox::SandboxCapabilities;
pub use sandbox::SandboxEnforcement;
pub use sandbox::SandboxEntry;
pub use sandbox::SandboxKind;
pub use sandbox::SandboxOverride;
pub use sandbox::SandboxPath;
pub use sandbox::SandboxProfile;
pub use sandbox::SandboxSettings;
pub use sandbox::SandboxSpecialPath;
#[cfg(target_os = "windows")]
pub(crate) use sandbox::helper_main;
#[cfg(target_os = "linux")]
pub(crate) use sandbox::linux_helper_main;
/// User-level sandbox settings: platform-neutral, because the read-deny table is
/// enforced by every backend (Seatbelt, Linux bwrap, and Windows PSEC).
pub use sandbox::init_sandbox_network;
pub use sandbox::init_sandbox_settings;
pub use sandbox::platform_sandbox_status;
#[cfg(target_os = "windows")]
pub use sandbox::{
    SandboxDenyRuleKind, SandboxReadiness, sandbox_classify_deny_rule, sandbox_readiness,
    validate_deny_rule,
};
pub(crate) use sandbox::{
    DomainApprovalHandler, DomainApprovalOutcome, canonical_root, check_outbound_url_policy,
    denial_summary, network_blocked_for, sandbox_profile_for, session_write_roots,
    validate_project_filesystem_entry, within as sandbox_within,
};
pub(crate) use shell::*;
pub use shell::{
    ModelShell, ShellKind, WindowsSandboxShell, WindowsShell, available_hook_shells,
    default_model_shell, shell_label, windows_sandbox_shell, windows_shell,
};
