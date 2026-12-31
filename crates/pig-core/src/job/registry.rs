use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use pig_protocol::{JobKind, JobStatus, JobSummary};

use crate::rollout::now_secs;
use crate::store::BackgroundJob;
use crate::tool::TodoHandle;

use super::spill;

/// What a Read showed: the hash of the bytes it rendered and the view
/// parameters it used. A later Read with the same parameters and an unchanged
/// hash answers "file unchanged" instead of repeating the text.
#[derive(Debug, Clone)]
pub struct ReadState {
    /// DefaultHasher over the raw bytes
    pub hash: u64,
    /// View parameters of that Read (offset, limit, column_offset)
    pub view: (usize, usize, usize),
}

/// Rolling cap on in-registry output (truncated from the head on append).
const MAX_TASK_OUTPUT: usize = 64 * 1024;
/// Number of tail characters for output_tail in panel snapshots.
const SNAPSHOT_TAIL_CHARS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentRunMetadata {
    pub agent_id: String,
    pub run_id: String,
    pub parent_agent_id: Option<String>,
    pub delegation_depth: u32,
    pub profile: String,
    pub usage: (u64, u64, u64),
}

pub struct JobEntry {
    // Agent-run fields are live/durable projections of AgentRuntime. This entry
    // owns task output, cancellation and artifact paths, not Agent run authority.
    pub id: String,
    pub kind: JobKind,
    pub command: String,
    pub status: JobStatus,
    pub exit_code: Option<i32>,
    pub reason: Option<String>,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub pid: Option<u32>,
    pub(super) process: Option<super::process::ProcessJob>,
    pub output: String,
    /// Full-output spill (lazily created under the session's data-dir tool-results dir)
    pub(super) spill: Option<spill::Spill>,
    /// Driver cancellation token for subagent tasks (always None for shell commands); stop_job prefers it over killing the process tree
    pub cancel: Option<tokio_util::sync::CancellationToken>,
    /// agent_id of subagent tasks (always None for shell commands); used for resume-while-running conflict detection
    pub agent_id: Option<String>,
    pub run: Option<AgentRunMetadata>,
    /// The direct agent that spawned this task; None for the root session.
    /// A running owner receives a steer; an inactive owner falls back to the
    /// root session's durable notification queue.
    pub owner_agent_id: Option<String>,
    pub record_path: Option<PathBuf>,
    pub result_path: Option<PathBuf>,
    pub turns: Option<u32>,
    pub model: Option<String>,
    pub terminal_notification_suppressed: bool,
    /// A plain command running in the foreground: hidden from panel snapshots
    /// (it is not a background task); flipped to false only when a timeout
    /// converts it to a background task, after which it is visible to snapshots
    pub foreground: bool,
}

impl JobEntry {
    pub(crate) fn needs_stop(&self) -> bool {
        matches!(self.status, JobStatus::Running | JobStatus::Queued)
            || self
                .process
                .as_ref()
                .is_some_and(|process| !process.is_quiescent())
    }

    pub fn recovered_agent(
        id: String,
        command: String,
        run: AgentRunMetadata,
        record_path: PathBuf,
        result_path: Option<PathBuf>,
        model: String,
        created_at: u64,
    ) -> Self {
        Self {
            id,
            kind: JobKind::Subagent,
            command,
            status: JobStatus::Lost,
            exit_code: None,
            reason: Some("The previous process ended before this child was registered".to_string()),
            started_at: created_at,
            ended_at: Some(now_secs()),
            pid: None,
            process: None,
            output: String::new(),
            spill: None,
            cancel: None,
            agent_id: Some(run.agent_id.clone()),
            run: Some(run),
            owner_agent_id: None,
            record_path: Some(record_path),
            result_path,
            turns: None,
            model: Some(model),
            terminal_notification_suppressed: false,
            foreground: false,
        }
    }

    /// Spill path reported to the panel even before the file exists (the panel
    /// falls back to `output_tail` until the lazy file appears).
    pub(super) fn spill_path(&self) -> Option<&Path> {
        self.spill.as_ref().map(spill::Spill::path)
    }

    pub fn summary(&self) -> JobSummary {
        JobSummary {
            id: self.id.clone(),
            kind: self.kind,
            command: self.command.clone(),
            status: self.status,
            exit_code: self.exit_code,
            reason: self.reason.clone(),
            started_at_ms: self.started_at.saturating_mul(1_000),
            ended_at_ms: self.ended_at.map(|value| value.saturating_mul(1_000)),
            output_tail: tail_chars(&self.output, SNAPSHOT_TAIL_CHARS),
            agent_id: self.agent_id.clone(),
            spill_path: self.spill_path().map(Path::to_path_buf),
        }
    }

    pub fn background(&self) -> BackgroundJob {
        BackgroundJob {
            summary: self.summary(),
            detached: !self.foreground,
            record_path: self.record_path.clone(),
            result_path: self.result_path.clone(),
            turns: self.turns,
            model: self.model.clone(),
            run: self.run.clone(),
            terminal_notification_suppressed: self.terminal_notification_suppressed,
        }
    }
}

#[derive(Clone)]
pub struct JobRegistry {
    entries: Arc<Mutex<Vec<JobEntry>>>,
    revision: tokio::sync::watch::Sender<u64>,
}

impl Default for JobRegistry {
    fn default() -> Self {
        let (revision, _) = tokio::sync::watch::channel(0);
        Self {
            entries: Arc::new(Mutex::new(Vec::new())),
            revision,
        }
    }
}

impl JobRegistry {
    pub fn lock(&self) -> Result<RegistryGuard<'_>, std::sync::PoisonError<RegistryGuard<'_>>> {
        self.entries
            .lock()
            .map(|guard| RegistryGuard {
                guard,
                revision: &self.revision,
                changed: false,
            })
            .map_err(|poisoned| {
                std::sync::PoisonError::new(RegistryGuard {
                    guard: poisoned.into_inner(),
                    revision: &self.revision,
                    changed: false,
                })
            })
    }

    #[cfg(test)]
    pub(crate) fn try_lock(&self) -> Option<RegistryGuard<'_>> {
        let guard = self.entries.try_lock().ok()?;
        Some(RegistryGuard {
            guard,
            revision: &self.revision,
            changed: false,
        })
    }

    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.revision.subscribe()
    }
}

pub struct RegistryGuard<'a> {
    guard: std::sync::MutexGuard<'a, Vec<JobEntry>>,
    revision: &'a tokio::sync::watch::Sender<u64>,
    changed: bool,
}

impl Drop for RegistryGuard<'_> {
    fn drop(&mut self) {
        if self.changed {
            self.revision.send_modify(|revision| *revision += 1);
        }
    }
}

impl std::ops::Deref for RegistryGuard<'_> {
    type Target = Vec<JobEntry>;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl std::ops::DerefMut for RegistryGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.changed = true;
        &mut self.guard
    }
}

/// Registration of a root or delegated agent's explicit TaskWait interest.
/// Successfully delivered ids stay registered to prevent duplicate delivery;
/// timeout, cancellation and errors release the pending registration.
pub(crate) struct JobWaitInterest {
    waits: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    state: SessionToolState,
    owner: String,
    task_ids: Vec<String>,
    delivered: bool,
}

impl JobWaitInterest {
    pub(crate) fn register(
        state: &SessionToolState,
        owner: &str,
        task_ids: &HashSet<String>,
    ) -> Self {
        let mut task_ids: Vec<String> = task_ids.iter().cloned().collect();
        if task_ids.is_empty() {
            task_ids.push("*".to_string());
        }
        state
            .agent_task_waits
            .lock()
            .expect("agent task waits lock")
            .entry(owner.to_string())
            .or_default()
            .extend(task_ids.iter().cloned());
        Self {
            waits: state.agent_task_waits.clone(),
            state: state.clone(),
            owner: owner.to_string(),
            task_ids,
            delivered: false,
        }
    }

    /// The wait returned these terminal notifications: keep suppression for
    /// exactly those tasks. Tasks still running lose their registration so a
    /// later terminal notification can still reach the child as a steer.
    pub(crate) fn delivered(&mut self, notifications: &[pig_protocol::SessionNotification]) {
        let delivered: HashSet<String> = notifications
            .iter()
            .filter_map(|notification| notification.background_job_task_id().map(str::to_string))
            .collect();
        let mut waits = self.waits.lock().expect("agent task waits lock");
        if let Some(ids) = waits.get_mut(&self.owner) {
            ids.retain(|id| delivered.contains(id));
            if ids.is_empty() {
                waits.remove(&self.owner);
            }
        }
        drop(waits);
        // A terminal notification may already have been queued before this
        // wait registered. It is the same fact the TaskWait result now
        // carries, so remove that queued steer instead of delivering twice.
        if !notifications.is_empty() {
            self.state.agents.retain_mailbox(&self.owner, |steer| {
                !notifications
                    .iter()
                    .any(|notification| steer.text.contains(&notification.id))
            });
        }
        for notification in notifications {
            if let Some(task_id) = notification.background_job_task_id() {
                mark_agent_notification_delivered(
                    &self.state,
                    task_id,
                    Some(&notification.id),
                );
            }
        }
        self.delivered = true;
    }
}

impl Drop for JobWaitInterest {
    fn drop(&mut self) {
        if self.delivered {
            return;
        }
        let mut waits = self.waits.lock().expect("agent task waits lock");
        if let Some(ids) = waits.get_mut(&self.owner) {
            for id in &self.task_ids {
                ids.remove(id);
            }
            if ids.is_empty() {
                waits.remove(&self.owner);
            }
        }
        drop(waits);
        let changes: Vec<super::notification::JobChange> = {
            let tasks = self.state.tasks.lock().expect("task registry lock");
            tasks
                .iter()
                .filter(|entry| {
                    entry.status.is_terminal()
                        && !entry.terminal_notification_suppressed
                        && (self.task_ids.contains(&entry.id)
                            || self.task_ids.iter().any(|id| id == "*"))
                })
                .map(|entry| super::notification::terminal_change(&self.state.session_id, entry))
                .collect()
        };
        for change in changes {
            super::notification::publish_change(&self.state.task_notify, change);
        }
    }
}

/// Whether `owner` has an active or delivered TaskWait claim for `task_id`.
pub(crate) fn job_wait_pending(state: &SessionToolState, owner: &str, task_id: &str) -> bool {
    state
        .agent_task_waits
        .lock()
        .expect("agent task waits lock")
        .get(owner)
        .is_some_and(|ids| ids.contains(task_id) || ids.contains("*"))
}

pub(crate) fn job_wait_is_pending(state: &SessionToolState, task_id: &str) -> bool {
    state
        .agent_task_waits
        .lock()
        .expect("agent task waits lock")
        .values()
        .any(|ids| ids.contains(task_id) || ids.contains("*"))
}

pub(crate) fn mark_agent_notification_delivered(
    state: &SessionToolState,
    task_id: &str,
    notification_id: Option<&str>,
) {
    let changed = {
        let mut tasks = state.tasks.lock().expect("task registry lock");
        if let Some(entry) = tasks.iter_mut().find(|entry| entry.id == task_id) {
            let changed = !entry.terminal_notification_suppressed;
            entry.terminal_notification_suppressed = true;
            changed
        } else {
            false
        }
    };
    if changed {
        state.notify_task(task_id);
    }
    if state.owner_agent_id.is_some()
        && let Some(notification_id) = notification_id
        && let Err(error) = state.agents.consume_notification(notification_id)
    {
        tracing::warn!(%task_id, %notification_id, %error, "notification mailbox consumption failed");
    }
}

/// Drain a settled agent's mailbox. Notifications that never reached its
/// durable context are re-emitted after the lifecycle transition, so the
/// manager routes them to the root fallback instead of dropping them.
pub(crate) fn release_agent_mailbox(state: &SessionToolState, owner: &str) {
    let pending = state.agents.drain_notifications(owner);
    let task_ids: HashSet<String> = pending
        .into_iter()
        .filter_map(|steer| {
            steer
                .notification
                .and_then(|notification| notification.background_job_task_id().map(str::to_string))
        })
        .collect();
    if task_ids.is_empty() {
        return;
    }
    let changes: Vec<super::notification::JobChange> = {
        let tasks = state.tasks.lock().expect("task registry lock");
        tasks
            .iter()
            .filter(|entry| task_ids.contains(&entry.id) && !entry.terminal_notification_suppressed)
            .map(|entry| super::notification::terminal_change(&state.session_id, entry))
            .collect()
    };
    for change in changes {
        super::notification::publish_change(&state.task_notify, change);
    }
}

/// Session-scoped shared tool state: todo list + task registry + JobChange
/// channel + task sequence + file read views. All fields are
/// Clone-able (Arc/atomic/sender); Session and agent_loop's SessionEntry each
/// hold one shared copy.
pub struct SessionToolState {
    pub todos: TodoHandle,
    pub tasks: JobRegistry,
    /// Task snapshots and terminal notifications share one channel to the manager.
    pub task_notify: async_channel::Sender<super::notification::JobChange>,
    pub session_id: String,
    /// The subagent that owns tasks spawned through this state; None for the
    /// root session (its background tasks notify it directly).
    pub owner_agent_id: Option<String>,
    /// Live and recovered agents in this root conversation.
    pub(crate) agents: crate::agent::AgentExecutionRegistry,
    pub(crate) scheduler: Arc<crate::agent::AgentScheduler>,
    pub(crate) backends: Arc<crate::agent::AgentBackendRegistry>,
    /// Only the root session may acknowledge delivery into its own rollout.
    pub task_store: Option<Arc<Mutex<crate::store::Store>>>,
    pub delivery_receipts: Arc<Mutex<HashMap<String, super::notification::DeliveryReceipt>>>,
    /// Session data directory: task spills live under
    /// `{data_dir}/sessions/{session_id}/tool-results`. `None` disables spills
    /// (bare test states); sessions attach it during assembly.
    data_dir: Option<PathBuf>,
    /// Task sequence generator (b1, b2... monotonically increasing; not reused after foreground tasks are removed on completion)
    pub task_seq: Arc<AtomicUsize>,
    /// What each Read showed, keyed by full path after resolve_checked: lets
    /// an identical later Read answer "file unchanged" instead of the text
    pub read_states: Arc<Mutex<HashMap<PathBuf, ReadState>>>,
    /// Extra always-readable roots (canonicalized when possible at
    /// construction): the data_dir/sessions subtree (subagent result.md/context
    /// jsonl), exempted for Read alongside tmp; read-only, never writable
    pub extra_read_roots: Vec<PathBuf>,
    /// Always-readable-AND-writable memory directories (strictly `{data_dir}/memories/...`).
    /// Kept separate from general workspace/mounted roots so `post_write_memory_guard`
    /// and global-session memory-only gates never apply to user files in `shared/` or
    /// mounted folders.
    pub memory_rw_roots: Vec<PathBuf>,
    /// Extra always-readable-AND-writable roots (canonicalized when possible
    /// at construction): `memory_rw_roots` plus any local Bot private workspace,
    /// team shared directory, and mounted `allowed_folders`.
    pub extra_rw_roots: Vec<PathBuf>,
    /// Session-scoped dynamically granted RW roots (for example, managed Git
    /// worktrees created mid-session by the `Worktree` tool). Shared across
    /// state clones so subsequent tools and the OS sandbox see them immediately.
    pub dynamic_rw_roots: Arc<Mutex<Vec<PathBuf>>>,
    /// Serializes admission with ID/writer reservation, including swarm prep.
    /// Exclusive writer guards and budget reservations live in AgentExecutionRegistry.
    pub agent_spawn_lock: Arc<Mutex<()>>,
    /// Tasks a subagent is waiting for, keyed by owner agent id. A successful
    /// TaskWait keeps the id so the terminal notification is not also queued
    /// as a steer; a timeout or error removes it.
    pub agent_task_waits: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    /// The workspace's own sandbox layer (`<workspace>/.pigcode/config.toml`),
    /// applied over the user-level settings at launch time. Shared rather than
    /// copied, so a trust decision made mid-session reaches every clone of the
    /// state (the tool path holds its own).
    pub sandbox_project: Arc<std::sync::RwLock<crate::config::ProjectSandboxLayer>>,
    /// Execution environment boundary (`ExecutorFileSystem` + `ProcessService`),
    /// defaulting to the local host and replaceable for remote or mock execution.
    pub env: super::env::ExecutionEnvironment,
    /// Session-scoped persistent PTY manager for interactive `ExecCommand(tty=true)`
    /// / `WriteStdin` sessions.
    pub pty: Arc<super::pty::PtySessionManager>,
    /// Session-scoped lazily-launched headless CDP browser controller (`Browser` tool).
    pub browser: Arc<pig_browser::BrowserSession>,
    /// Session-scoped local OS Desktop / Computer Use controller (`Desktop` tool).
    pub desktop: Arc<pig_desktop::DesktopSession>,
    /// Session-scoped lazily-managed stdio LSP client pool (`Lsp` tool).
    pub lsp: Arc<crate::lsp::LspSessionManager>,
    /// Live KV-cache-aligned snapshot of the parent session's `(history, schemas)`
    /// so `/btw` side questions can fork concurrently even while a turn is running.
    pub(crate) side_snapshot: Arc<Mutex<crate::session::side_question::SideChatSnapshot>>,
    /// Session-scoped pool of ephemeral forked `/btw` side-channel conversations.
    pub(crate) side_chats: Arc<crate::session::side_question::SideChatPool>,
    /// Session-scoped deferred runtime tool catalog and append-only activation
    /// set (model-agnostic `ToolSearch`).
    pub deferred_tools: Arc<Mutex<crate::tool::DeferredToolRegistry>>,
    /// Canonical paths of `AGENTS.md` files already visible to the model
    /// (baseline global/ancestor files seeded at session start, plus any
    /// subdirectory `AGENTS.md` lazily discovered or read directly).
    pub known_agents_md: Arc<Mutex<HashSet<PathBuf>>>,
    /// Lazily-started session-scoped embedded domain egress proxy (used when
    /// `[sandbox] network_mode = "allowlist"`). Dropped automatically with the session.
    pub(crate) domain_proxy: Arc<Mutex<Option<Arc<super::sandbox::DomainProxyHandle>>>>,
    /// Shared per-session domain allowlist & unknown-domain approval gate used
    /// by both the embedded proxy (`ExecCommand`) and built-in tools (`FetchURL`, `Browser`).
    pub(crate) domain_gate: Arc<super::sandbox::DomainPolicyGate>,
}

impl Clone for SessionToolState {
    fn clone(&self) -> Self {
        Self {
            todos: self.todos.clone(),
            tasks: self.tasks.clone(),
            task_notify: self.task_notify.clone(),
            session_id: self.session_id.clone(),
            owner_agent_id: self.owner_agent_id.clone(),
            agents: self.agents.clone(),
            scheduler: self.scheduler.clone(),
            backends: self.backends.clone(),
            task_store: self.task_store.clone(),
            delivery_receipts: self.delivery_receipts.clone(),
            data_dir: self.data_dir.clone(),
            task_seq: self.task_seq.clone(),
            read_states: self.read_states.clone(),
            agent_spawn_lock: self.agent_spawn_lock.clone(),
            agent_task_waits: self.agent_task_waits.clone(),
            extra_read_roots: self.extra_read_roots.clone(),
            memory_rw_roots: self.memory_rw_roots.clone(),
            extra_rw_roots: self.extra_rw_roots.clone(),
            dynamic_rw_roots: self.dynamic_rw_roots.clone(),
            sandbox_project: self.sandbox_project.clone(),
            env: self.env.clone(),
            pty: self.pty.clone(),
            browser: self.browser.clone(),
            desktop: self.desktop.clone(),
            lsp: self.lsp.clone(),
            side_snapshot: self.side_snapshot.clone(),
            side_chats: self.side_chats.clone(),
            deferred_tools: self.deferred_tools.clone(),
            known_agents_md: self.known_agents_md.clone(),
            domain_proxy: self.domain_proxy.clone(),
            domain_gate: self.domain_gate.clone(),
        }
    }
}

impl SessionToolState {
    pub fn new(
        session_id: String,
        task_notify: async_channel::Sender<super::notification::JobChange>,
        extra_read_roots: Vec<PathBuf>,
        extra_rw_roots: Vec<PathBuf>,
    ) -> Self {
        let canon = |roots: Vec<PathBuf>| {
            // Canonicalize when possible (fall back to the original path if the directory does not exist): allowlist comparison is done in canonical terms
            roots
                .into_iter()
                .map(|root| root.canonicalize().unwrap_or(root))
                .collect()
        };
        let scheduler = Arc::new(crate::agent::AgentScheduler::new(
            crate::agent::MAX_CONCURRENT_AGENT_RUNS,
        ));
        let backends = Arc::new(crate::agent::AgentBackendRegistry::with_default());
        backends.attach_scheduler(scheduler.clone());
        Self {
            todos: TodoHandle::default(),
            tasks: JobRegistry::default(),
            task_notify,
            session_id: session_id.clone(),
            owner_agent_id: None,
            agents: crate::agent::AgentExecutionRegistry::with_backends(
                session_id.clone(),
                backends.clone(),
            ),
            scheduler,
            backends,
            task_store: None,
            delivery_receipts: Arc::new(Mutex::new(HashMap::new())),
            data_dir: None,
            task_seq: Arc::new(AtomicUsize::new(0)),
            agent_spawn_lock: Arc::new(Mutex::new(())),
            agent_task_waits: Arc::new(Mutex::new(HashMap::new())),
            read_states: Arc::new(Mutex::new(HashMap::new())),
            extra_read_roots: canon(extra_read_roots),
            memory_rw_roots: canon(extra_rw_roots.clone()),
            extra_rw_roots: canon(extra_rw_roots),
            dynamic_rw_roots: Arc::new(Mutex::new(Vec::new())),
            sandbox_project: Arc::new(std::sync::RwLock::new(Default::default())),
            env: super::env::ExecutionEnvironment::local(),
            pty: Arc::new(super::pty::PtySessionManager::new()),
            browser: Arc::new(pig_browser::BrowserSession::new()),
            desktop: Arc::new(pig_desktop::DesktopSession::new()),
            lsp: Arc::new(crate::lsp::LspSessionManager::new()),
            side_snapshot: Arc::new(Mutex::new(Default::default())),
            side_chats: Arc::new(crate::session::side_question::SideChatPool::new()),
            deferred_tools: Arc::new(Mutex::new(crate::tool::DeferredToolRegistry::default())),
            known_agents_md: Arc::new(Mutex::new(HashSet::new())),
            domain_proxy: Arc::new(Mutex::new(None)),
            domain_gate: Arc::new(super::sandbox::DomainPolicyGate::default()),
        }
    }

    /// Attach or replace the interactive unknown-domain approval callback used
    /// by this session's embedded domain proxy and built-in network tools.
    pub(crate) fn set_domain_approver(
        &self,
        approver: Option<Arc<dyn super::sandbox::DomainApprovalHandler>>,
    ) {
        self.domain_gate.set_approver(approver);
    }

    /// Lazily start (or refresh the policy of) this session's embedded domain
    /// egress proxy for `[sandbox] network_mode = "allowlist"`.
    pub(crate) fn ensure_domain_proxy(
        &self,
        allowed_domains: &[String],
        unknown_policy: pig_protocol::SandboxUnknownDomainPolicy,
    ) -> std::io::Result<Arc<super::sandbox::DomainProxyHandle>> {
        self.domain_gate.update_policy(allowed_domains, unknown_policy);
        let mut guard = self
            .domain_proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = guard.as_ref() {
            existing.update_policy(allowed_domains, unknown_policy);
            return Ok(existing.clone());
        }
        let handle = super::sandbox::DomainProxyHandle::start_with_gate(self.domain_gate.clone())?;
        *guard = Some(handle.clone());
        Ok(handle)
    }

    /// Replace the execution environment (e.g. a remote SSH/Docker executor or
    /// an in-memory test double).
    pub fn with_environment(mut self, env: super::env::ExecutionEnvironment) -> Self {
        self.env = env;
        self
    }

    /// Append additional non-memory writable roots (Bot private workspace,
    /// team shared workspace, mounted external folders) to `extra_rw_roots`
    /// without marking them as `memory_rw_roots`.
    pub fn with_workspace_rw_roots(mut self, workspace_roots: Vec<PathBuf>) -> Self {
        let memory = self.memory_rw_roots.clone();
        self.set_rw_roots(memory, workspace_roots);
        self
    }

    /// Update both `memory_rw_roots` and the combined `extra_rw_roots`
    /// (canonicalized and deduplicated).
    pub fn set_rw_roots(&mut self, memory_roots: Vec<PathBuf>, workspace_roots: Vec<PathBuf>) {
        let canon = |roots: Vec<PathBuf>| -> Vec<PathBuf> {
            let mut out = Vec::new();
            for root in roots {
                let c = root.canonicalize().unwrap_or(root);
                if !out.contains(&c) {
                    out.push(c);
                }
            }
            out
        };
        let mem = canon(memory_roots);
        let mut combined = mem.clone();
        for root in canon(workspace_roots) {
            if !combined.contains(&root) {
                combined.push(root);
            }
        }
        self.memory_rw_roots = mem;
        self.extra_rw_roots = combined;
    }

    /// Grant read/write access to an additional local directory for the
    /// remainder of this session (used when `Worktree(create)` spins up an
    /// isolated worktree mid-session).
    pub fn add_dynamic_rw_root(&self, root: PathBuf) {
        let canonical = root.canonicalize().unwrap_or(root);
        let mut guard = self
            .dynamic_rw_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !guard.contains(&canonical) {
            guard.push(canonical);
        }
    }

    /// Snapshot of all extra RW roots (`extra_rw_roots` + `dynamic_rw_roots`).
    pub fn all_rw_roots(&self) -> Vec<PathBuf> {
        let mut out = self.extra_rw_roots.clone();
        let guard = self
            .dynamic_rw_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for root in guard.iter() {
            if !out.contains(root) {
                out.push(root.clone());
            }
        }
        out
    }

    pub fn with_notification_store(
        mut self,
        store: Arc<Mutex<crate::store::Store>>,
        receipts: HashMap<String, pig_protocol::DeliveryChannel>,
    ) -> Self {
        self.delivery_receipts = Arc::new(Mutex::new(
            receipts
                .into_iter()
                .map(|(id, channel)| {
                    (
                        id,
                        super::notification::DeliveryReceipt {
                            channel,
                            confirmed: true,
                        },
                    )
                })
                .collect(),
        ));
        self.agents.attach_store(store.clone());
        self.task_store = Some(store);
        self
    }

    pub fn restore_tasks(&self, tasks: Vec<BackgroundJob>) {
        for task in &tasks {
            if let Some(run) = &task.run {
                let status = match task.summary.status {
                    JobStatus::Queued | JobStatus::Running => pig_protocol::AgentRunStatus::Lost,
                    JobStatus::Completed => pig_protocol::AgentRunStatus::Completed,
                    JobStatus::Killed => pig_protocol::AgentRunStatus::Cancelled,
                    JobStatus::Failed | JobStatus::TimedOut => {
                        pig_protocol::AgentRunStatus::Failed
                    }
                    JobStatus::Lost => pig_protocol::AgentRunStatus::Lost,
                };
                let lifecycle = match task.summary.status {
                    JobStatus::Lost | JobStatus::Queued | JobStatus::Running => {
                        crate::agent::AgentLifecycle::Lost
                    }
                    _ => crate::agent::AgentLifecycle::Idle,
                };
                self.agents.restore(crate::agent::AgentNode::restored(
                    run.agent_id.clone(),
                    run.parent_agent_id.clone(),
                    run.delegation_depth,
                    lifecycle,
                    Some(crate::agent::AgentRunState::new(
                        run.run_id.clone(),
                        status,
                        run.parent_agent_id.clone(),
                        run.delegation_depth,
                    )),
                ));
            }
            if let Some(sequence) = task
                .summary
                .id
                .strip_prefix('b')
                .and_then(|suffix| suffix.parse::<usize>().ok())
            {
                self.task_seq.fetch_max(sequence, Ordering::Relaxed);
            }
        }
        self.tasks.restore(tasks);
    }

    pub fn has_active_background_work(&self) -> bool {
        if self.pty.active_count() > 0 {
            return true;
        }
        if self
            .task_snapshot()
            .iter()
            .any(|task| matches!(task.status, pig_protocol::JobStatus::Running))
        {
            return true;
        }
        if let Some(runtime) = self.agents.runtime_snapshot()
            && runtime.runs.iter().any(|run| run.status.is_active())
        {
            return true;
        }
        false
    }

    pub fn task_snapshot(&self) -> Vec<pig_protocol::JobSummary> {
        let mut summaries = crate::job::snapshot(&self.tasks);
        let Some(runtime) = self.agents.runtime_snapshot() else {
            return summaries;
        };
        let runs: std::collections::HashMap<String, crate::agent::runtime::RuntimeRun> = runtime
            .runs
            .into_iter()
            .map(|run| (run.run_id.clone(), run))
            .collect();
        let task_runs: std::collections::HashMap<String, String> = self
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter_map(|task| {
                task.run
                    .as_ref()
                    .map(|run| (task.id.clone(), run.run_id.clone()))
            })
            .collect();
        for summary in &mut summaries {
            let Some(run) = task_runs
                .get(&summary.id)
                .and_then(|run_id| runs.get(run_id))
            else {
                continue;
            };
            match run.status {
                crate::agent::runtime::RuntimeRunStatus::Queued => {
                    summary.status = pig_protocol::JobStatus::Queued
                }
                crate::agent::runtime::RuntimeRunStatus::Running => {
                    summary.status = pig_protocol::JobStatus::Running
                }
                crate::agent::runtime::RuntimeRunStatus::Stopping => {}
                crate::agent::runtime::RuntimeRunStatus::Completed => {
                    summary.status = pig_protocol::JobStatus::Completed
                }
                crate::agent::runtime::RuntimeRunStatus::Cancelled => {
                    summary.status = pig_protocol::JobStatus::Killed
                }
                crate::agent::runtime::RuntimeRunStatus::Failed => {
                    summary.status = pig_protocol::JobStatus::Failed
                }
                crate::agent::runtime::RuntimeRunStatus::Lost => {
                    summary.status = pig_protocol::JobStatus::Lost
                }
            }
            if let Some(reason) = &run.stop_reason {
                summary.reason = Some(reason.clone());
            }
            if let Some(ended_at_ms) = run.ended_at_ms {
                summary.ended_at_ms = Some(ended_at_ms);
            }
        }
        summaries
    }

    pub fn notify_task(&self, task_id: &str) {
        let change = {
            let tasks = self.tasks.lock().expect("task registry lock");
            tasks
                .iter()
                .find(|entry| entry.id == task_id)
                .map(|entry| super::notification::snapshot_change(&self.session_id, entry))
        };
        if let Some(change) = change {
            super::notification::publish_change(&self.task_notify, change);
        }
    }

    pub fn notify_terminal(&self, task_id: &str) {
        let change = {
            let tasks = self.tasks.lock().expect("task registry lock");
            tasks
                .iter()
                .find(|entry| entry.id == task_id)
                .map(|entry| super::notification::terminal_change(&self.session_id, entry))
        };
        if let Some(change) = change {
            super::notification::publish_change(&self.task_notify, change);
        }
    }

    /// Attach the session data directory; task spills live under
    /// `{data_dir}/sessions/{session_id}/tool-results`. Session assembly calls
    /// this once, keeping the existing constructor signature untouched.
    pub fn with_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    /// Attached session data directory (tests locate spill artifacts through it).
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// Full-output spill path for one task id (`None` when no data directory is
    /// attached: bare test states and subagent entries never spill).
    pub fn spill_path(&self, task_id: &str) -> Option<PathBuf> {
        self.data_dir
            .as_ref()
            .map(|dir| spill::path_for(dir, &self.session_id, task_id))
    }

    /// For tests: session_id = "test"; task-change receivers are dropped
    /// outright (send failures ignored). Each state gets its own temporary data
    /// directory (so parallel tests cannot share spill files) and read roots
    /// include it alongside tmp (tmp is already exempt, so existing test
    /// behavior is unchanged).
    pub fn for_test() -> Self {
        static TEST_SEQ: AtomicUsize = AtomicUsize::new(0);
        let (tx, _rx) = async_channel::bounded(1024);
        let data_dir = std::env::temp_dir().join(format!(
            "pig-task-state-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&data_dir);
        Self::new(
            "test".to_string(),
            tx,
            vec![std::env::temp_dir(), data_dir.clone()],
            vec![],
        )
        .with_data_dir(data_dir)
    }

    /// Claim exclusive write access to one subagent context. `None` means
    /// another driver still owns it (running or shutting down).
    pub(crate) fn try_claim_agent_writer(
        &self,
        agent_id: &str,
    ) -> Option<crate::agent::AgentWriterGuard> {
        self.agents.claim_writer(agent_id)
    }

    pub fn agent_writer_active(&self, agent_id: &str) -> bool {
        self.agents.writer_active(agent_id)
    }

    /// task_id of a still-running registry entry for this subagent, if any.
    pub fn running_agent_task(&self, agent_id: &str) -> Option<String> {
        self.tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|task| {
                task.agent_id.as_deref() == Some(agent_id)
                    && matches!(task.status, JobStatus::Running | JobStatus::Queued)
            })
            .map(|task| task.id.clone())
    }
}

/// The last max characters of the output (truncated at a char boundary).
pub fn tail_chars(text: &str, max: usize) -> String {
    let total = text.chars().count();
    if total <= max {
        return text.to_string();
    }
    text.chars().skip(total - max).collect()
}

/// Panel snapshot: output_tail takes the last 4000 characters; entries still
/// running in the foreground are not shown (a plain command is not a background
/// task; this prevents an arbitrary notify during execution from surfacing it
/// as "Background Bash · Running").
pub fn snapshot(registry: &JobRegistry) -> Vec<JobSummary> {
    registry
        .lock()
        .expect("task registry lock")
        .iter()
        .filter(|entry| !entry.foreground)
        .map(JobEntry::summary)
        .collect()
}

impl JobRegistry {
    pub fn restore(&self, tasks: Vec<BackgroundJob>) {
        let mut entries = self.lock().expect("task registry lock");
        for task in tasks {
            let summary = task.summary;
            entries.push(JobEntry {
                id: summary.id,
                kind: summary.kind,
                command: summary.command,
                status: summary.status,
                exit_code: summary.exit_code,
                reason: summary.reason,
                started_at: summary.started_at_ms / 1_000,
                ended_at: summary.ended_at_ms.map(|value| value / 1_000),
                pid: None,
                process: None,
                output: summary.output_tail,
                spill: summary.spill_path.map(spill::Spill::restored),
                cancel: None,
                agent_id: summary.agent_id,
                run: task.run,
                owner_agent_id: None,
                record_path: task.record_path,
                result_path: task.result_path,
                turns: task.turns,
                model: task.model,
                terminal_notification_suppressed: task.terminal_notification_suppressed,
                foreground: !task.detached,
            });
        }
    }
}

/// Task sequence: b1, b2... monotonically increasing (foreground tasks are removed from the registry on completion, so len+1 risks reuse)
pub(super) fn next_task_id(seq: &AtomicUsize) -> String {
    format!("b{}", seq.fetch_add(1, Ordering::Relaxed) + 1)
}

/// Spill sink for a newly registered task: the path comes from the session's
/// data directory and task id; the file itself appears only once the output
/// crosses the spill threshold.
pub(super) fn spill_for(state: &SessionToolState, task_id: &str) -> Option<spill::Spill> {
    state.spill_path(task_id).map(spill::Spill::new)
}

/// Roll the registry output (unchanged 64KB head truncation); also feed the
/// task's spill. raw goes to the spill (byte-faithful, including incomplete
/// suspended sequences); text is the decoded view (produced by StreamDecoder,
/// falling back to GBK for non-UTF-8 output on Windows).
pub(super) fn append_output(registry: &JobRegistry, task_id: &str, raw: &[u8], text: &str) {
    let mut tasks = registry.lock().expect("task registry lock");
    let Some(entry) = tasks.iter_mut().find(|t| t.id == task_id) else {
        return;
    };
    entry.output.push_str(text);
    if entry.output.len() > MAX_TASK_OUTPUT {
        let mut start = entry.output.len() - MAX_TASK_OUTPUT;
        while start < entry.output.len() && !entry.output.is_char_boundary(start) {
            start += 1;
        }
        entry.output.drain(..start);
    }
    if let Some(spill) = &mut entry.spill
        && let Err(error) = spill.append(raw)
    {
        tracing::warn!(task_id = %entry.id, %error, "task spill persistence failed");
        entry.reason = Some(error);
    }
}

/// Append text to entry.output (same 64KB head truncation; no spill write) — used for subagent progress/results.
pub fn note_output(registry: &JobRegistry, task_id: &str, line: &str) {
    let mut tasks = registry.lock().expect("task registry lock");
    let Some(entry) = tasks.iter_mut().find(|t| t.id == task_id) else {
        return;
    };
    entry.output.push_str(line);
    if entry.output.len() > MAX_TASK_OUTPUT {
        let mut start = entry.output.len() - MAX_TASK_OUTPUT;
        while start < entry.output.len() && !entry.output.is_char_boundary(start) {
            start += 1;
        }
        entry.output.drain(..start);
    }
}

/// Register a subagent task entry (Running, no pid/spill; cancel = the driver
/// cancellation token, agent_id for resume-while-running conflict detection
/// and panel labeling), notify immediately so the panel shows the entry, and
/// return the task_id.
pub fn register_agent_job(
    state: &SessionToolState,
    command: String,
    cancel: tokio_util::sync::CancellationToken,
    agent_id: String,
) -> String {
    register_agent_task_with_status(
        state,
        command,
        cancel,
        agent_id,
        JobStatus::Running,
        None,
        false,
    )
}

fn register_agent_task_with_status(
    state: &SessionToolState,
    command: String,
    cancel: tokio_util::sync::CancellationToken,
    agent_id: String,
    status: JobStatus,
    run: Option<AgentRunMetadata>,
    terminal_notification_suppressed: bool,
) -> String {
    let id = {
        let mut tasks = state.tasks.lock().expect("task registry lock");
        let id = next_task_id(&state.task_seq);
        tasks.push(JobEntry {
            id: id.clone(),
            kind: JobKind::Subagent,
            command,
            status,
            exit_code: None,
            reason: None,
            started_at: now_secs(),
            ended_at: None,
            pid: None,
            process: None,
            output: String::new(),
            spill: None,
            cancel: Some(cancel),
            agent_id: Some(agent_id),
            run,
            owner_agent_id: state.owner_agent_id.clone(),
            record_path: None,
            result_path: None,
            turns: None,
            model: None,
            terminal_notification_suppressed,
            foreground: false,
        });
        id
    };
    state.notify_task(&id);
    id
}

/// Register a subagent task in the queued state and move it to Running once a
/// session-tree concurrency slot has been acquired.
pub fn register_agent_job_queued(
    state: &SessionToolState,
    command: String,
    cancel: tokio_util::sync::CancellationToken,
    agent_id: String,
) -> String {
    register_agent_task_with_status(
        state,
        command,
        cancel,
        agent_id,
        JobStatus::Queued,
        None,
        false,
    )
}

pub fn register_agent_run_queued(
    state: &SessionToolState,
    command: String,
    cancel: tokio_util::sync::CancellationToken,
    run: AgentRunMetadata,
    background: bool,
) -> String {
    register_agent_task_with_status(
        state,
        command,
        cancel,
        run.agent_id.clone(),
        JobStatus::Queued,
        Some(run),
        !background,
    )
}

/// Concurrency slot acquired: move the task to Running and refresh the panel.
pub fn mark_agent_job_started(state: &SessionToolState, task_id: &str) {
    {
        let mut tasks = state.tasks.lock().expect("task registry lock");
        if let Some(entry) = tasks.iter_mut().find(|entry| entry.id == task_id)
            && entry.status == JobStatus::Queued
        {
            entry.status = JobStatus::Running;
        }
    }
    state.notify_task(task_id);
}
