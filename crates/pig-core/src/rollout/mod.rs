//! JSONL session persistence (codex-rollout style): `{data_dir}/sessions/{session_id}.jsonl`
//! with a first meta line, then one line per durable unit; live deltas are not persisted.
//! The session index and panel current state (todos/file changes/raw snapshots) live in
//! store.sqlite (see store.rs). Image bytes referenced by messages live in the adjacent
//! `{session_id}.media/` directory (ImageRef references them by path).
//! `search_sessions_by_content` is the read-only content search behind the UI quick
//! switcher's in-content session group.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use pig_protocol::{CoreError, SessionMeta};
use serde::{Deserialize, Serialize};

use pig_provider::{ChatMsg, ToolCallWire};

mod conversation;
pub(crate) mod jsonl;
mod media;
mod rebuild;
mod recovery;

pub(crate) use conversation::ConversationStore;
pub(crate) use recovery::{tool_execution_recoveries, tool_execution_start_records};

/// Each immutable conversation file has a finite quota. Exhaustion is a typed
/// terminal condition for new execution, never a reason to discard old input.
pub(crate) const DEFAULT_HISTORY_LIMIT_BYTES: u64 = 256 * 1024 * 1024;

/// Prefix of the marked user-role message that hands a compaction summary to
/// the next model request. Replay uses it to distinguish a compaction handoff
/// from a real user message.
pub(crate) const COMPACTION_HANDOFF_MARKER: &str =
    "[compaction handoff | synthetic user message, not a new request]";

/// A compaction note installed in the model context as a synthetic user-role
/// message carrying `COMPACTION_HANDOFF_MARKER`.
pub(crate) fn compaction_note_message(note: String) -> ChatMsg {
    ChatMsg::user(note)
}

/// Whether a note text was produced by compaction.
pub(crate) fn is_compaction_handoff_note(note: &str) -> bool {
    note.starts_with(COMPACTION_HANDOFF_MARKER)
}

/// Whether a message is a compaction summary handoff (never a real request).
pub(crate) fn is_compaction_handoff(message: &ChatMsg) -> bool {
    message.role == "user"
        && message
            .content
            .as_deref()
            .is_some_and(is_compaction_handoff_note)
}

/// Whether a message is a compaction note.
pub(crate) fn is_compaction_note(message: &ChatMsg) -> bool {
    is_compaction_handoff(message)
}

/// Number of leading non-conversation messages: the frozen system prefix and
/// any compaction handoff immediately after it. These are reserved by the
/// budget and never count as compactable user work.
pub(crate) fn fixed_prefix_len(history: &[ChatMsg]) -> usize {
    let mut index = 0;
    while history
        .get(index)
        .is_some_and(|message| message.role == "system" || is_compaction_handoff(message))
    {
        index += 1;
    }
    index
}

/// Whether a user message starts its own run. A compaction handoff before it
/// is a synthetic boundary, not part of the user's run.
pub(crate) fn is_user_run_start(history: &[ChatMsg], index: usize) -> bool {
    history.get(index).is_some_and(|message| {
        message.role == "user"
            && !is_compaction_handoff(message)
            && (index == 0
                || history[index - 1].role != "user"
                || is_compaction_handoff(&history[index - 1]))
    })
}

/// Whether `cut` starts a user run whose first message is the preserved
/// checkpoint installed directly after a compaction note. Such a run may be
/// split at a later message: the checkpoint is summarized with the old note
/// while the remaining requests/instructions stay verbatim.
pub(crate) fn is_compaction_checkpoint_run(history: &[ChatMsg], index: usize) -> bool {
    if !history
        .get(index)
        .is_some_and(|message| message.role == "user")
    {
        return false;
    }
    let mut run_start = index;
    while run_start > 0
        && history[run_start - 1].role == "user"
        && !is_compaction_handoff(&history[run_start - 1])
    {
        run_start -= 1;
    }
    run_start < index
        && run_start == fixed_prefix_len(history)
        && run_start > 0
        && is_compaction_note(&history[run_start - 1])
}

pub(crate) use media::document_token_estimate;
pub use media::{
    DocumentRef, ImageRef, image_nums, next_media_index, persist_chat_documents,
    persist_chat_images, rehydrate_documents, rehydrate_image,
};
#[cfg(test)]
pub(crate) use media::{media_reads, reset_media_reads};
pub use rebuild::{
    notification_delivery_receipts, rebuild_history, rebuild_history_with_media_root,
};

fn default_true() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PromptReminderState {
    pub date: String,
    pub agents: String,
    pub memory: String,
    #[serde(default)]
    pub permissions: Option<(pig_protocol::PermissionSettings, bool, String)>,
    #[serde(default)]
    pub env_key: Option<String>,
    #[serde(default)]
    pub agents_reminded: Option<String>,
    #[serde(default)]
    pub memory_reminded: Option<String>,
    #[serde(default)]
    pub skills_reminded: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptSnapshot {
    pub text: String,
    pub git_snapshot: Option<String>,
    pub agents_prompt: String,
    pub skills_prompt: String,
    #[serde(default)]
    pub skills_state: String,
    pub memory_prompt: String,
    #[serde(default)]
    pub memory_enabled: bool,
    pub profiles_summary: String,
    pub date_frozen: String,
    pub reminders: PromptReminderState,
}

// The persistence format favors readability/evolvability: the ToolCall variant (with the
// batch agent-card list) being several hundred bytes larger than the other variants is
// expected; records are transient serialization units, no Box split just to save memory
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    #[default]
    Root,
    Subagent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildContextMode {
    #[default]
    Fresh,
    Fork,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolExecutionRecovery {
    NotStarted,
    OutcomeUnknown,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RolloutRecord {
    Meta {
        id: String,
        cwd: PathBuf,
        title: String,
        created_at: u64,
        #[serde(default)]
        kind: ConversationKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        /// Direct creator for a child; distinct from the owning root `parent_id`.
        parent_agent_id: Option<String>,
        /// Creation run identity retained for orphan catalog recovery.
        run_id: Option<String>,
        /// Durable lower bound below the root; None on a root session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delegation_depth: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_mode: Option<ChildContextMode>,
        /// Number of inherited message records before the fork notice and new
        /// task. The copied records themselves remain the replay authority.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inherited_record_count: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// The system/developer instructions for a subagent conversation. Root
    /// sessions keep their prompt in `PromptSnapshot`; both rebuild paths use
    /// the latest one.
    System {
        text: String,
    },
    PromptSnapshot {
        snapshot: PromptSnapshot,
    },
    Assistant {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay: Option<pig_provider::AssistantReplay>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCallWire>,
        /// Internal execution ids parallel to `tool_calls`; provider call ids may repeat.
        tool_execution_ids: Vec<String>,
        #[serde(default)]
        ts_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_ms: Option<u64>,
    },
    User {
        text: String,
        files: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skills: Vec<String>,
        /// Clean attachment references used by the UI and legacy replay.
        images: Vec<ImageRef>,
        /// When the message was sent (unix ms; absent in records written
        /// before this field existed → 0). The user bubble's action row prints
        /// it after a reload.
        #[serde(default)]
        sent_at_ms: u64,
        /// Exact model-facing text after reminders, pointers and image projection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_text: Option<String>,
        /// Images actually present in the model-facing message; empty for non-vision projection.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sent_images: Vec<ImageRef>,
        /// Model-facing text before the input_image capability projection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_input_image: Option<bool>,
    },
    SessionNotificationBatch {
        notifications: Vec<pig_protocol::SessionNotification>,
        model_text: String,
        sent_at_ms: u64,
    },
    /// Inline `@Expert` consultation turn persisted append-only into a project
    /// session without mutating the main session's system prompt prefix.
    ExpertTurn {
        bot_id: String,
        bot_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        user_prompt: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        reply_text: String,
        sent_at_ms: u64,
    },
    /// Durable admission marker, synced before the tool body can produce side effects.
    ToolExecutionStart {
        execution_id: String,
        call_id: String,
        call_index: usize,
        tool: String,
        started_at_ms: u64,
    },
    ToolCall {
        execution_id: String,
        tool: String,
        summary: String,
        /// Raw arguments JSON (for history rebuild)
        arguments: String,
        output: String,
        is_error: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        stopped: bool,
        /// Diff of this edit (restores the tool card's inline diff view on replay)
        edit: Option<pig_protocol::EditDiff>,
        /// Agent-card metadata for the Agent tool card (replay rebuilds the agent card)
        agent_card: Option<AgentCardRecord>,
        /// Agent-card metadata for the AgentSwarm tool card (one per subagent; replay
        /// rebuilds all)
        agent_cards: Vec<AgentCardRecord>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageRef>,
        /// PDF references from ReadMediaFile (bytes live in the session media
        /// directory; legacy records read as empty)
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        documents: Vec<DocumentRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        delivered_notification_ids: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        recovery: Option<ToolExecutionRecovery>,
    },
    /// A turn's file changes (replay restores the per-turn changes panel in the message stream)
    TurnChanges {
        files: Vec<pig_protocol::EditDiff>,
    },
    /// Context injected by a Stop-hook continuation (the hook asked the agent
    /// to keep going with extra guidance): rebuilds as a user message so the
    /// conversation continues coherently on resume; replay emits no UI event
    /// for it (it is not a user-visible message)
    HookContext {
        text: String,
    },
    /// A turn's token usage and timing (replay restores footer stats and session totals; the
    /// context usage watermark is restored by StepUsage). duration_ms is the turn's
    /// wall-clock time; api_ms is model time summed over the turn's steps (each step from its
    /// start to the stream's end); ttft_ms is the summed time-to-first-token within it,
    /// `ttft_steps` the steps that recorded one (average first token = ttft_ms / ttft_steps;
    /// decode speed excluding the first token uses api_ms - ttft_ms) and api_steps the
    /// request count
    TurnStats {
        input: u64,
        cache_read: u64,
        output: u64,
        duration_ms: u64,
        /// Wall-clock end of the turn (unix ms). The UI prints it as the turn's end time.
        #[serde(default)]
        ended_at_ms: u64,
        api_ms: u64,
        ttft_ms: u64,
        /// Steps that recorded a first token (the average TTFT divisor)
        #[serde(default)]
        ttft_steps: u64,
        api_steps: u64,
        /// Summed per-call tool spans (gate + approval + execution)
        #[serde(default)]
        tool_ms: u64,
        #[serde(default)]
        user_wait_ms: u64,
        #[serde(default)]
        tool_exec_ms: u64,
        #[serde(default)]
        tool_wall_ms: u64,
        #[serde(default)]
        compact_ms: u64,
        #[serde(default)]
        hook_ms: u64,
        #[serde(default)]
        review_ms: u64,
        #[serde(default)]
        overhead_ms: u64,
        #[serde(default = "default_true")]
        has_usage: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<pig_protocol::FinishReason>,
        /// Durable per-turn identity shared with this turn's StepUsage records.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
    },
    /// Token usage of a single API request (one record per request, persisted immediately
    /// with the Usage event). Replay restores the context usage watermark: applied record by
    /// record in order, the last record's used wins. Session totals live in TurnStats; this
    /// record is not accumulated at replay.
    StepUsage {
        input: u64,
        cache_read: u64,
        output: u64,
        used: u64,
        #[serde(default)]
        api_ms: u64,
        #[serde(default)]
        ttft_ms: u64,
        /// The turn's durable identity (see TurnStats.turn_id).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
    },
    Compact {
        note: String,
        omitted: usize,
        /// true = auto-triggered at the pre-sampling watermark; false = user-initiated /compact (replay display only)
        automatic: bool,
        /// Estimated token usage watermark of the post-compact history (replay restores
        /// last_total_tokens, so that after reopening, the watermark check does not
        /// immediately fire another auto-compact on the stale pre-compact high value)
        used_after: Option<u64>,
        /// Pre-compaction context usage watermark (None on old records / when no Usage
        /// sample existed yet); the UI divider shows it as "before → after tokens"
        used_before: Option<u64>,
        /// Bare model summary (None = truncation fallback / old records); the note embeds
        /// it in model-facing guidance — the UI's summary panel shows the bare text
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tail_len: Option<usize>,
        /// Index of the active real user message in the pre-compaction rebuilt
        /// history when the cut passed it (an assistant-starting tail or a
        /// later hook-only user segment). Replay extracts that already-rebuilt
        /// User (media and capability projection included) instead of storing
        /// a second copy; legacy records and tails that include the user omit
        /// it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preserved_user: Option<usize>,
        /// "watermark" or "overflow" for subagent compaction diagnostics.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<String>,
    },
    MailboxMessage {
        message_id: String,
        notification_id: Option<String>,
        text: String,
        sent_at_ms: u64,
    },
    AgentRun {
        run: pig_protocol::AgentRunEnvelope,
        status: pig_protocol::AgentRunStatus,
        turns: usize,
        usage: (u64, u64, u64),
    },
    /// Recall marker (tombstone, append-only): excludes the last User record and
    /// everything after it — the whole turn that user message triggered — from the
    /// rebuilt context and the replayed transcript. The recalled content records stay
    /// in the file and the turn's TurnStats/StepUsage keep counting toward session
    /// statistics; multiple Recall records stack, each recalling one more preceding
    /// user message
    Recall,
    /// Non-destructive context reset marker (append-only): UI replay renders a
    /// divider while keeping all prior messages visible, and model history
    /// rebuild truncates all conversation messages before this marker so
    /// subsequent turns start from a fresh context (with latest Bot memory).
    ContextReset,
}

impl RolloutRecord {
    pub fn root_meta(meta: &SessionMeta) -> Self {
        Self::Meta {
            id: meta.id.clone(),
            cwd: meta.cwd.clone(),
            title: meta.title.clone(),
            created_at: meta.created_at,
            kind: ConversationKind::Root,
            parent_id: None,
            parent_agent_id: None,
            run_id: None,
            delegation_depth: None,
            context_mode: None,
            inherited_record_count: None,
            profile: None,
            description: None,
            provider: None,
            model: None,
        }
    }

    pub fn subagent_meta(
        id: String,
        parent_id: String,
        cwd: PathBuf,
        description: String,
        profile: String,
        provider: String,
        model: String,
        delegation_depth: u32,
        created_at: u64,
    ) -> Self {
        let parent_agent_id = parent_id.clone();
        let run_id = format!("run-{id}");
        Self::subagent_meta_with_context(
            id,
            parent_id,
            parent_agent_id,
            run_id,
            cwd,
            description,
            profile,
            provider,
            model,
            delegation_depth,
            ChildContextMode::Fresh,
            None,
            created_at,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn subagent_meta_with_context(
        id: String,
        parent_id: String,
        parent_agent_id: String,
        run_id: String,
        cwd: PathBuf,
        description: String,
        profile: String,
        provider: String,
        model: String,
        delegation_depth: u32,
        context_mode: ChildContextMode,
        inherited_record_count: Option<usize>,
        created_at: u64,
    ) -> Self {
        Self::Meta {
            id,
            cwd,
            title: description.clone(),
            created_at,
            kind: ConversationKind::Subagent,
            parent_id: Some(parent_id),
            parent_agent_id: Some(parent_agent_id),
            run_id: Some(run_id),
            delegation_depth: Some(delegation_depth),
            context_mode: Some(context_mode),
            inherited_record_count,
            profile: Some(profile),
            description: Some(description),
            provider: Some(provider),
            model: Some(model),
        }
    }
}

/// Agent-card metadata for the Agent tool card (persisted with RolloutRecord::ToolCall, for replay rebuild)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentCardRecord {
    pub agent_id: String,
    pub run_id: String,
    pub profile: String,
    pub description: String,
    /// "{provider_name} · {model}" (may carry a reasoning-level suffix)
    pub model: String,
    /// This run is background: the background card's running state is driven by the subagent
    /// lifecycle; after replay, core re-emits ConversationStatus to settle the final
    /// state (tasks do not outlive the process)
    pub background: bool,
}

/// A rollout append/sync failure. The caller-visible form is a structured
/// [`CoreError`]; the kind exists so recovery logic and tests can distinguish a
/// failed write (the rollout refuses further appends) from a serialization
/// error (nothing was written) and a sync failure (the line is structurally
/// present but not yet durable).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RolloutFailureKind {
    /// The record could not be serialized; no bytes were written.
    Serialize,
    /// The line was partially written. The rollout is poisoned and refuses
    /// later appends until it is reopened through [`Rollout::load`], which can
    /// recover the last valid prefix.
    Write,
    /// A previous failed append left the file in a state where appending would
    /// corrupt the final line.
    Poisoned,
    /// The file could not be flushed to stable storage. The bytes are present
    /// in the file but a crash may still lose them.
    Sync,
    /// The record was rejected before writing because it would exceed quota.
    HistoryLimit,
}

impl RolloutFailureKind {
    fn label(self) -> &'static str {
        match self {
            Self::Serialize => "serialize",
            Self::Write => "write",
            Self::Poisoned => "poisoned",
            Self::Sync => "sync",
            Self::HistoryLimit => "history_limit",
        }
    }
}

/// One persisted conversation record stream: `{session_id}.jsonl`.
///
/// Appends are fallible by design. A failed append is reported to the caller
/// and the file is poisoned when a partial line may have landed, so no later
/// record can be concatenated onto a broken line. The next `load` recovers a
/// torn final line (backup + warning) while middle corruption stays a hard
/// error. Durability is requested explicitly with [`Rollout::sync`] at turn
/// boundaries — `File::flush` is not an fsync and is not used as one.
pub struct Rollout {
    path: PathBuf,
    file: std::fs::File,
    /// Set after a partial write that could not be rolled back. Every later
    /// append fails immediately instead of corrupting the file further.
    poisoned: Option<String>,
    bytes: u64,
    limit_bytes: u64,
}

/// Summary of a recovered rollout load: the torn final line that was dropped
/// and the backup holding the original bytes.
#[derive(Clone, Debug)]
pub struct RolloutRecovery {
    pub discarded_line: usize,
    pub backup: PathBuf,
}

impl Rollout {
    pub fn create(dir: &Path, meta: &SessionMeta) -> Result<Self, CoreError> {
        Self::create_with_limit(dir, meta, DEFAULT_HISTORY_LIMIT_BYTES)
    }

    pub(crate) fn create_with_limit(
        dir: &Path,
        meta: &SessionMeta,
        limit_bytes: u64,
    ) -> Result<Self, CoreError> {
        std::fs::create_dir_all(dir).map_err(|e| CoreError::SessionsDirCreate {
            detail: e.to_string(),
        })?;
        let path = dir.join(format!("{}.jsonl", meta.id));
        let file = std::fs::File::create(&path).map_err(|e| CoreError::RolloutCreate {
            path: path.display().to_string(),
            detail: e.to_string(),
        })?;
        let record = RolloutRecord::root_meta(meta);
        let mut rollout = Self {
            path,
            file,
            poisoned: None,
            bytes: 0,
            limit_bytes,
        };
        rollout
            .append(&record)
            .map_err(|error| error.into_core(&rollout.path))?;
        // The meta line identifies the file; make it durable before the first
        // turn can append after it.
        rollout
            .sync()
            .map_err(|error| error.into_core(&rollout.path))?;
        Ok(rollout)
    }

    /// resume continuation: opens the existing rollout in append mode (does not overwrite meta or history lines)
    pub fn open_append(dir: &Path, id: &str) -> Result<Self, CoreError> {
        Self::open_append_with_limit(dir, id, DEFAULT_HISTORY_LIMIT_BYTES)
    }

    pub(crate) fn open_append_with_limit(
        dir: &Path,
        id: &str,
        limit_bytes: u64,
    ) -> Result<Self, CoreError> {
        let path = dir.join(format!("{id}.jsonl"));
        // Appending after a torn final line would glue the new record onto the
        // broken bytes. Session::load always recovers first; this guard keeps a
        // direct caller from corrupting the file.
        if let Ok(metadata) = std::fs::metadata(&path)
            && metadata.len() > 0
        {
            use std::io::Seek as _;
            let mut last = [0u8; 1];
            if let Ok(mut file) = std::fs::File::open(&path)
                && file.seek(std::io::SeekFrom::End(-1)).is_ok()
                && file.read_exact(&mut last).is_ok()
                && last[0] != b'\n'
            {
                return Err(CoreError::RolloutOpen {
                    path: path.display().to_string(),
                    detail: "the file ends with an incomplete line; load it first so the torn tail is backed up and recovered".to_string(),
                });
            }
        }
        let file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(|e| CoreError::RolloutOpen {
                path: path.display().to_string(),
                detail: e.to_string(),
            })?;
        let bytes = file
            .metadata()
            .map_err(|error| CoreError::RolloutOpen {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?
            .len();
        Ok(Self {
            path,
            file,
            poisoned: None,
            bytes,
            limit_bytes,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Byte offset just past the last appended record. Together with the
    /// session id this is a stable identity for derived search-index rows.
    pub(crate) fn record_offset(&self) -> u64 {
        self.bytes
    }

    /// Append one durable record. On error the caller must surface it; a
    /// `Write` failure that could not be rolled back also disables every later
    /// append until the session is reopened through [`Rollout::load`].
    pub fn append(&mut self, record: &RolloutRecord) -> Result<(), RolloutError> {
        if let Some(detail) = &self.poisoned {
            return Err(RolloutError::new(
                RolloutFailureKind::Poisoned,
                detail.clone(),
            ));
        }
        let mut line = serde_json::to_string(record)
            .map_err(|error| RolloutError::new(RolloutFailureKind::Serialize, error.to_string()))?;
        line.push('\n');
        let start = self
            .file
            .metadata()
            .map_err(|error| RolloutError::new(RolloutFailureKind::Write, error.to_string()))?
            .len();
        self.bytes = start;
        let attempted_bytes = self.bytes.saturating_add(line.len() as u64);
        if attempted_bytes > self.limit_bytes {
            return Err(RolloutError::quota(
                self.limit_bytes,
                self.bytes,
                attempted_bytes,
            ));
        }
        if let Err(error) = self.file.write_all(line.as_bytes()) {
            // Try to remove a partial line. If that fails, the file may hold a
            // torn record and must not receive another append.
            let rolled_back = self.file.set_len(start).is_ok();
            if !rolled_back {
                let detail = format!("failed to append a rollout record: {error}");
                self.poisoned = Some(detail.clone());
                return Err(RolloutError::new(RolloutFailureKind::Write, detail));
            }
            tracing::warn!(
                path = %self.path.display(),
                "partially written rollout line rolled back; continuing",
            );
            return Err(RolloutError::new(
                RolloutFailureKind::Write,
                error.to_string(),
            ));
        }
        self.bytes = attempted_bytes;
        Ok(())
    }

    /// Real durability at a turn boundary (`sync_data`, not `flush`).
    pub fn sync(&mut self) -> Result<(), RolloutError> {
        self.file
            .sync_data()
            .map_err(|error| RolloutError::new(RolloutFailureKind::Sync, error.to_string()))
    }

    /// Load every record. A torn **final** line is recovered from the last
    /// valid prefix: the original file is copied to a timestamped backup and
    /// atomically replaced by the valid prefix. Corruption anywhere else is a
    /// hard error (never silently dropped).
    pub fn load(path: &Path) -> Result<Vec<RolloutRecord>, CoreError> {
        Self::load_with_recovery(path).map(|(records, _)| records)
    }

    pub fn load_with_recovery(
        path: &Path,
    ) -> Result<(Vec<RolloutRecord>, Option<RolloutRecovery>), CoreError> {
        let bytes = std::fs::read(path).map_err(|e| CoreError::RolloutRead {
            path: path.display().to_string(),
            detail: e.to_string(),
        })?;
        let parsed = parse_rollout_bytes(&bytes)?;
        if let Some(line_no) = parsed.torn_line {
            if parsed.records.is_empty() {
                return Err(CoreError::RolloutLineParse {
                    detail: format!("line {line_no}: the rollout has no readable prefix"),
                });
            }
            return Self::recover_torn_tail(
                path,
                &bytes,
                parsed.valid_end,
                line_no,
                parsed.records,
            );
        }
        // A syntactically complete final line without its newline is repaired
        // here: appending after it would otherwise concatenate two records.
        if !bytes.is_empty()
            && !jsonl::inspect_tail(&bytes).terminated
            && !parsed.records.is_empty()
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(path)
                .map_err(|e| CoreError::RolloutRead {
                    path: path.display().to_string(),
                    detail: e.to_string(),
                })?;
            file.write_all(b"\n").map_err(|e| CoreError::RolloutRead {
                path: path.display().to_string(),
                detail: e.to_string(),
            })?;
            file.sync_data().map_err(|error| CoreError::RolloutRead {
                path: path.display().to_string(),
                detail: format!("failed to sync the repaired rollout tail: {error}"),
            })?;
        }
        Ok((parsed.records, None))
    }

    /// Read-only load for snapshots that may be written concurrently (forking
    /// a running session): an in-flight final line is ignored, never repaired
    /// and never allowed to touch the source file. Middle corruption is still
    /// a hard error.
    pub fn load_snapshot(path: &Path) -> Result<Vec<RolloutRecord>, CoreError> {
        let bytes = std::fs::read(path).map_err(|e| CoreError::RolloutRead {
            path: path.display().to_string(),
            detail: e.to_string(),
        })?;
        Ok(parse_rollout_bytes(&bytes)?.records)
    }

    fn recover_torn_tail(
        path: &Path,
        original: &[u8],
        valid_end: usize,
        discarded_line: usize,
        records: Vec<RolloutRecord>,
    ) -> Result<(Vec<RolloutRecord>, Option<RolloutRecovery>), CoreError> {
        let backup = backup_path(path);
        // Never rewrite before the original bytes are safely copied: a failed
        // backup leaves the (recoverable) file untouched.
        std::fs::write(&backup, original).map_err(|error| CoreError::RolloutRead {
            path: path.display().to_string(),
            detail: format!(
                "a torn final line was found but the backup {} could not be written ({error}); the file was left unchanged",
                backup.display()
            ),
        })?;
        let temp = path.with_extension(format!("jsonl.recover-{}.tmp", std::process::id()));
        let result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&temp)?;
            file.write_all(&original[..valid_end])?;
            file.sync_all()?;
            std::fs::rename(&temp, path)
        })();
        if let Err(error) = result {
            let _ = std::fs::remove_file(&temp);
            return Err(CoreError::RolloutCreate {
                path: path.display().to_string(),
                detail: format!("failed to atomically restore the valid rollout prefix: {error}"),
            });
        }
        tracing::warn!(
            path = %path.display(),
            backup = %backup.display(),
            line = discarded_line,
            "recovered a torn final rollout line from the last valid prefix",
        );
        Ok((
            records,
            Some(RolloutRecovery {
                discarded_line,
                backup,
            }),
        ))
    }
}

pub(crate) fn ensure_history_capacity(
    path: &Path,
    record: &RolloutRecord,
    limit_bytes: u64,
) -> Result<(), CoreError> {
    let used_bytes = match std::fs::metadata(path) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => {
            return Err(CoreError::RolloutWrite {
                path: path.display().to_string(),
                detail: format!("could not inspect history size: {error}"),
            });
        }
    };
    let line = serde_json::to_string(record).map_err(|error| CoreError::RolloutWrite {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let attempted_bytes = used_bytes.saturating_add(line.len() as u64 + 1);
    if attempted_bytes > limit_bytes {
        return Err(CoreError::HistoryLimitExceeded {
            path: path.display().to_string(),
            limit_bytes,
            used_bytes,
            attempted_bytes,
        });
    }
    Ok(())
}

fn parse_line(body: &[u8], line_no: usize) -> Result<RolloutRecord, CoreError> {
    let text = std::str::from_utf8(body).map_err(|error| CoreError::RolloutLineParse {
        detail: format!("line {line_no}: {error}"),
    })?;
    serde_json::from_str(text).map_err(|error| CoreError::RolloutLineParse {
        detail: format!("line {line_no}: {error}"),
    })
}

struct ParsedRollout {
    records: Vec<RolloutRecord>,
    /// Byte offset just past the last valid line.
    valid_end: usize,
    /// Line number of a malformed **final** line, when everything before it
    /// parsed cleanly.
    torn_line: Option<usize>,
}

fn parse_rollout_bytes(bytes: &[u8]) -> Result<ParsedRollout, CoreError> {
    let mut records = Vec::new();
    let mut valid_end = 0usize;
    for line in jsonl::lines(bytes) {
        if line.body.iter().all(u8::is_ascii_whitespace) {
            valid_end = line.start + line.chunk.len();
            continue;
        }
        match parse_line(line.body, line.number) {
            Ok(record) => {
                records.push(record);
                valid_end = line.start + line.chunk.len();
            }
            Err(error) => {
                let is_final = !bytes[line.start + line.chunk.len()..]
                    .iter()
                    .any(|byte| !byte.is_ascii_whitespace());
                if !is_final || records.is_empty() {
                    return Err(error);
                }
                return Ok(ParsedRollout {
                    records,
                    valid_end,
                    torn_line: Some(line.number),
                });
            }
        }
    }
    Ok(ParsedRollout {
        records,
        valid_end,
        torn_line: None,
    })
}

fn backup_path(path: &Path) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rollout.jsonl".to_string());
    let mut backup = path.with_file_name(format!("{file_name}.corrupt-{stamp}"));
    let mut suffix = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{file_name}.corrupt-{stamp}-{suffix}"));
        suffix += 1;
    }
    backup
}

/// The public append/sync failure type: structured kind plus the detail.
#[derive(Clone, Debug)]
pub struct RolloutError {
    pub kind: RolloutFailureKind,
    pub detail: String,
    quota: Option<HistoryQuota>,
}

#[derive(Clone, Debug)]
struct HistoryQuota {
    limit_bytes: u64,
    used_bytes: u64,
    attempted_bytes: u64,
}

impl RolloutError {
    fn new(kind: RolloutFailureKind, detail: String) -> Self {
        Self {
            kind,
            detail,
            quota: None,
        }
    }

    fn quota(limit_bytes: u64, used_bytes: u64, attempted_bytes: u64) -> Self {
        Self {
            kind: RolloutFailureKind::HistoryLimit,
            detail: format!(
                "durable history quota exceeded: limit {limit_bytes} bytes, used {used_bytes} bytes, attempted {attempted_bytes} bytes"
            ),
            quota: Some(HistoryQuota {
                limit_bytes,
                used_bytes,
                attempted_bytes,
            }),
        }
    }
}

impl std::fmt::Display for RolloutError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "rollout {} failed: {}",
            self.kind.label(),
            self.detail
        )
    }
}

impl std::error::Error for RolloutError {}

impl RolloutError {
    /// Convert to the UI-facing structured error.
    pub fn into_core(self, path: &Path) -> CoreError {
        if let Some(quota) = self.quota {
            return CoreError::HistoryLimitExceeded {
                path: path.display().to_string(),
                limit_bytes: quota.limit_bytes,
                used_bytes: quota.used_bytes,
                attempted_bytes: quota.attempted_bytes,
            };
        }
        CoreError::RolloutWrite {
            path: path.display().to_string(),
            detail: format!("{}: {}", self.kind.label(), self.detail),
        }
    }
}

/// One content-search hit: the session id plus the match context (original
/// casing) pre-split for highlighted rendering — [before] hit [after]
pub struct ContentHit {
    pub session_id: String,
    /// Snippet before the match ("…"-prefixed when truncated)
    pub before: String,
    /// The matched text itself
    pub hit: String,
    /// Snippet after the match ("…"-suffixed when truncated)
    pub after: String,
}

/// Snippet window sizes in chars (CJK counts one per char, like the display)
const SNIPPET_BEFORE_CHARS: usize = 40;
const SNIPPET_AFTER_CHARS: usize = 60;

/// Compatibility fallback for the UI quick switcher. Normal searches use the
/// SQLite index; this path reads the same canonical records when that derived
/// index is unavailable. Subagent rollouts and model-io traces are skipped.
pub fn search_sessions_by_content(sessions_dir: &Path, query: &str) -> Vec<ContentHit> {
    let Ok(entries) = std::fs::read_dir(sessions_dir) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.ends_with(".jsonl") || name.ends_with(".model-io.jsonl") {
            continue;
        }
        let Ok(snapshot) = read_content_index_snapshot(&entry.path()) else {
            continue;
        };
        if let Some((before, hit, after)) = snapshot
            .records
            .iter()
            .find_map(|record| content_snippet(&record.content, query))
        {
            hits.push(ContentHit {
                session_id: snapshot.session_id,
                before,
                hit,
                after,
            });
        }
    }
    hits
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContentIndexRecord {
    pub offset: u64,
    pub kind: &'static str,
    pub content: String,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct ContentIndexSnapshot {
    pub session_id: String,
    pub cwd: PathBuf,
    pub records: Vec<ContentIndexRecord>,
}

/// The single record-type policy shared by incremental indexing, backfill and
/// the compatibility scanner. Display text is indexed rather than internal
/// model reminders, attachment payloads or tool results.
pub(crate) fn content_index_record(
    record: &RolloutRecord,
    offset: u64,
    fallback_ts_ms: u64,
) -> Option<ContentIndexRecord> {
    let (kind, content, created_at_ms) = match record {
        RolloutRecord::User {
            text, sent_at_ms, ..
        } => ("user", text.clone(), *sent_at_ms),
        RolloutRecord::Assistant {
            text,
            reasoning,
            ts_ms,
            ..
        } => (
            "assistant",
            [reasoning.as_deref(), Some(text.as_str())]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n"),
            *ts_ms,
        ),
        RolloutRecord::HookContext { text } => ("hook_context", text.clone(), fallback_ts_ms),
        RolloutRecord::ExpertTurn {
            bot_name,
            user_prompt,
            reply_text,
            sent_at_ms,
            ..
        } => (
            "assistant",
            format!("@{bot_name} {user_prompt}\n{reply_text}"),
            *sent_at_ms,
        ),
        RolloutRecord::Compact {
            summary: Some(summary),
            ..
        } => ("summary", summary.clone(), fallback_ts_ms),
        _ => return None,
    };
    (!content.is_empty()).then_some(ContentIndexRecord {
        offset,
        kind,
        content,
        created_at_ms,
    })
}

/// Extract an incremental context delta from a project session's rollout
/// starting at `since_seq` (the previous sync watermark) for an `@Expert` Bot.
///
/// Includes user messages, main agent text conclusions, prior expert replies,
/// and modified file paths while intentionally skipping verbose raw tool stdout
/// and internal reasoning dumps. Returns `(delta_markdown, next_seq)`.
pub fn extract_incremental_delta(records: &[RolloutRecord], since_seq: usize) -> (String, usize) {
    let start = since_seq.min(records.len());
    let mut lines: Vec<String> = Vec::new();
    let mut touched_files: Vec<String> = Vec::new();
    for record in &records[start..] {
        match record {
            RolloutRecord::User { text, files, .. } => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    let clip: String = trimmed.chars().take(1_200).collect();
                    let suffix = if trimmed.chars().count() > 1_200 {
                        "…"
                    } else {
                        ""
                    };
                    if files.is_empty() {
                        lines.push(format!("- User: {clip}{suffix}"));
                    } else {
                        lines.push(format!(
                            "- User (files: {}): {clip}{suffix}",
                            files.join(", ")
                        ));
                    }
                }
            }
            RolloutRecord::Assistant { text, .. } => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    let clip: String = trimmed.chars().take(1_500).collect();
                    let suffix = if trimmed.chars().count() > 1_500 {
                        "…"
                    } else {
                        ""
                    };
                    lines.push(format!("- Project Agent: {clip}{suffix}"));
                }
            }
            RolloutRecord::ExpertTurn {
                bot_name,
                user_prompt,
                reply_text,
                ..
            } => {
                let q: String = user_prompt.trim().chars().take(400).collect();
                let a: String = reply_text.trim().chars().take(1_000).collect();
                lines.push(format!("- User -> @{bot_name}: {q}"));
                if !a.is_empty() {
                    lines.push(format!("- @{bot_name}: {a}"));
                }
            }
            RolloutRecord::ToolCall {
                edit: Some(edit), ..
            } => {
                if !touched_files.contains(&edit.path) {
                    touched_files.push(edit.path.clone());
                }
            }
            RolloutRecord::TurnChanges { files } => {
                for diff in files {
                    if !touched_files.contains(&diff.path) {
                        touched_files.push(diff.path.clone());
                    }
                }
            }
            _ => {}
        }
    }
    if !touched_files.is_empty() {
        lines.push(format!(
            "- Modified files in this delta: {}",
            touched_files.join(", ")
        ));
    }
    (lines.join("\n"), records.len())
}

/// Read a stable search snapshot without repairing the source file. A final
/// in-flight line is ignored; malformed complete records still reject the
/// snapshot so a partial index is never marked as current.
pub(crate) fn read_content_index_snapshot(path: &Path) -> Result<ContentIndexSnapshot, CoreError> {
    let bytes = std::fs::read(path).map_err(|error| CoreError::RolloutRead {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut records = Vec::new();
    let mut offsets = Vec::new();
    for line in jsonl::lines(&bytes) {
        if line.body.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match parse_line(line.body, line.number) {
            Ok(record) => {
                records.push(record);
                offsets.push((line.start + line.chunk.len()) as u64);
            }
            Err(error) => {
                let is_final = !bytes[line.start + line.chunk.len()..]
                    .iter()
                    .any(|byte| !byte.is_ascii_whitespace());
                if is_final {
                    break;
                }
                return Err(error);
            }
        }
    }
    let session_id = records
        .iter()
        .find_map(|record| match record {
            RolloutRecord::Meta { id, .. } => Some(id.clone()),
            _ => None,
        })
        .or_else(|| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let cwd = records
        .iter()
        .find_map(|record| match record {
            RolloutRecord::Meta { cwd, .. } => Some(cwd.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let searchable = rebuild::searchable_record_indices(&records);
    let mut last_ts_ms = records
        .iter()
        .find_map(|record| match record {
            RolloutRecord::Meta { created_at, .. } => Some(created_at.saturating_mul(1_000)),
            _ => None,
        })
        .unwrap_or(0);
    let mut indexed = Vec::new();
    for (index, (record, offset)) in records.iter().zip(offsets).enumerate() {
        match record {
            RolloutRecord::User { sent_at_ms, .. } if *sent_at_ms > 0 => {
                last_ts_ms = *sent_at_ms;
            }
            RolloutRecord::Assistant { ts_ms, .. } if *ts_ms > 0 => {
                last_ts_ms = *ts_ms;
            }
            _ => {}
        }
        if searchable.contains(&index)
            && let Some(entry) = content_index_record(record, offset, last_ts_ms)
        {
            indexed.push(entry);
        }
    }
    Ok(ContentIndexSnapshot {
        session_id,
        cwd,
        records: indexed,
    })
}

/// Split a case-insensitive substring match into the UI's existing snippet
/// contract. Whitespace is collapsed before applying the character windows.
pub(crate) fn content_snippet(text: &str, query: &str) -> Option<(String, String, String)> {
    if query.is_empty() {
        return None;
    }
    let needle_lower = query.to_lowercase();
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = flat.to_lowercase().find(&needle_lower)?;
    let end = start + needle_lower.len();
    // Exotic casing can change UTF-8 lengths; skip those invalid offsets
    // instead of slicing at a non-character boundary.
    let hit = flat.get(start..end)?;
    let before_full = &flat[..start];
    let before_chars = before_full.chars().count();
    let before = if before_chars > SNIPPET_BEFORE_CHARS {
        let skip = before_chars - SNIPPET_BEFORE_CHARS;
        format!("…{}", before_full.chars().skip(skip).collect::<String>())
    } else {
        before_full.to_string()
    };
    let after_full = &flat[end..];
    let after = if after_full.chars().count() > SNIPPET_AFTER_CHARS {
        format!(
            "{}…",
            after_full
                .chars()
                .take(SNIPPET_AFTER_CHARS)
                .collect::<String>()
        )
    } else {
        after_full.to_string()
    };
    Some((before, hit.to_string(), after))
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Batch cards serialize/read back with the record (the data source for swarm replay rebuild)
    #[test]
    fn tool_call_agent_cards_roundtrip() {
        let card = |n: u32| AgentCardRecord {
            agent_id: format!("a1-{n}"),
            run_id: format!("run-{n}"),
            profile: "explore".into(),
            description: format!("task {n}"),
            model: "p · m".into(),
            background: true,
        };
        let record = RolloutRecord::ToolCall {
            execution_id: "execution-test".into(),
            tool: "AgentSwarm".into(),
            summary: "subagent batch (2 items)".into(),
            arguments: "{}".into(),
            output: "receipt".into(),
            is_error: false,
            stopped: false,
            edit: None,
            agent_card: None,
            agent_cards: vec![card(1), card(2)],
            images: vec![],
            documents: vec![],
            delivered_notification_ids: vec![],
            recovery: None,
        };
        let line = serde_json::to_string(&record).expect("serialize");
        let back: RolloutRecord = serde_json::from_str(&line).expect("read back");
        let RolloutRecord::ToolCall { agent_cards, .. } = back else {
            panic!("should be a ToolCall record");
        };
        assert_eq!(agent_cards.len(), 2);
        assert_eq!(agent_cards[0].agent_id, "a1-1");
        assert!(
            agent_cards[1].background,
            "background flag survives the roundtrip"
        );
    }

    fn native_replay() -> pig_provider::AssistantReplay {
        pig_provider::AssistantReplay {
            origin: pig_provider::ReplayOrigin::new(
                pig_protocol::ApiFormat::OpenAiResponses,
                "http://localhost/v1",
                "gpt-5",
                "test-key",
            ),
            items: vec![
                pig_provider::AssistantReplayItem::ResponsesReasoning {
                    id: Some("rs_1".into()),
                    summary: vec!["reasoning".into()],
                    content: vec![],
                    encrypted_content: Some("encrypted".into()),
                },
                pig_provider::AssistantReplayItem::Text {
                    text: "answer".into(),
                    citations: vec![],
                },
                pig_provider::AssistantReplayItem::ToolCall {
                    call: pig_provider::ToolCall {
                        id: "call_1".into(),
                        name: "Read".into(),
                        arguments: "{\"path\":\"a\"}".into(),
                    }
                    .to_wire(),
                },
                pig_provider::AssistantReplayItem::ToolCall {
                    call: pig_provider::ToolCall {
                        id: "call_2".into(),
                        name: "Read".into(),
                        arguments: "{\"path\":\"b\"}".into(),
                    }
                    .to_wire(),
                },
            ],
        }
    }

    fn tool_record(output: &str) -> RolloutRecord {
        RolloutRecord::ToolCall {
            execution_id: "execution-test".into(),
            tool: "Read".into(),
            summary: "Read".into(),
            arguments: "{}".into(),
            output: output.into(),
            is_error: false,
            stopped: false,
            edit: None,
            agent_card: None,
            agent_cards: vec![],
            images: vec![],
            documents: vec![],
            delivered_notification_ids: vec![],
            recovery: None,
        }
    }

    fn assistant_record(text: impl Into<String>) -> RolloutRecord {
        RolloutRecord::Assistant {
            text: text.into(),
            reasoning: None,
            replay: None,
            tool_calls: vec![],
            tool_execution_ids: vec![],
            ts_ms: 0,
            reasoning_ms: None,
        }
    }

    fn native_assistant_record(
        text: impl Into<String>,
        reasoning: Option<String>,
        replay: pig_provider::AssistantReplay,
    ) -> RolloutRecord {
        let tool_calls: Vec<ToolCallWire> = replay
            .items
            .iter()
            .filter_map(|item| match item {
                pig_provider::AssistantReplayItem::ToolCall { call } => Some(call.clone()),
                _ => None,
            })
            .collect();
        let tool_execution_ids = tool_calls
            .iter()
            .map(|call| format!("execution-{}", call.id))
            .collect();
        RolloutRecord::Assistant {
            text: text.into(),
            reasoning,
            replay: Some(replay),
            tool_calls,
            tool_execution_ids,
            ts_ms: 0,
            reasoning_ms: None,
        }
    }

    #[test]
    fn structured_replay_restores_original_calls_without_duplicates() {
        let records = vec![
            native_assistant_record("answer", Some("reasoning".into()), native_replay()),
            tool_record("first output"),
            tool_record("second output"),
        ];
        let (history, _) = rebuild_history(&records, "system".into());
        assert_eq!(history.len(), 4);
        let assistant = &history[1];
        let calls = assistant.tool_calls.as_ref().expect("two original calls");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[1].id, "call_2");
        assert_eq!(history[2].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(history[3].tool_call_id.as_deref(), Some("call_2"));
        assert_eq!(history[2].content.as_deref(), Some("first output"));
        assert_eq!(history[3].content.as_deref(), Some("second output"));
        let replay = assistant.replay.as_ref().expect("native replay");
        assert_eq!(replay.items.len(), 4);
    }

    #[test]
    fn crashed_replay_drops_unanswered_tool_calls() {
        let records = vec![
            native_assistant_record("answer", Some("reasoning".into()), native_replay()),
            tool_record("only completed output"),
        ];
        let (history, _) = rebuild_history(&records, "system".into());
        let assistant = &history[1];
        let calls = assistant.tool_calls.as_ref().expect("answered call");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        let replay = assistant.replay.as_ref().expect("native replay");
        assert_eq!(
            replay
                .items
                .iter()
                .filter(|item| matches!(item, pig_provider::AssistantReplayItem::ToolCall { .. }))
                .count(),
            1
        );
        assert_eq!(history.len(), 3);
        assert_eq!(history[2].tool_call_id.as_deref(), Some("call_1"));
    }

    #[test]
    fn reasoning_only_native_replay_is_not_lost() {
        let mut replay = native_replay();
        replay.items.retain(|item| {
            matches!(
                item,
                pig_provider::AssistantReplayItem::ResponsesReasoning { .. }
            )
        });
        let records = vec![native_assistant_record(
            "",
            Some("reasoning only".into()),
            replay,
        )];
        let (history, _) = rebuild_history(&records, "system".into());
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].reasoning.as_deref(), Some("reasoning only"));
        assert!(history[1].replay.is_some());
        assert!(history[1].tool_calls.is_none());
    }

    /// Content search hits only conversation lines (user/assistant/hook_context),
    /// never tool calls or model-io traces, and is case-insensitive
    #[test]
    fn search_sessions_by_content_conversation_only() {
        let dir =
            std::env::temp_dir().join(format!("pig-core-rollout-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create sessions dir");
        std::fs::write(
            dir.join("a.jsonl"),
            "{\"type\":\"meta\",\"id\":\"a\",\"cwd\":\"/tmp\",\"title\":\"t\",\"created_at\":1,\"parent_agent_id\":null,\"run_id\":null}\n\
             {\"type\":\"user\",\"text\":\"deploy the Kiwi-Fruit service\",\"files\":[],\"images\":[]}\n",
        )
        .expect("write a");
        // Tool-call output mentions the needle but is not conversation
        std::fs::write(
            dir.join("b.jsonl"),
            "{\"type\":\"tool_call\",\"execution_id\":\"execution-search\",\"tool\":\"ExecCommand\",\"summary\":\"s\",\"arguments\":\"{}\",\"output\":\"Kiwi-Fruit here\",\"is_error\":false,\"edit\":null,\"agent_card\":null,\"agent_cards\":[]}\n",
        )
        .expect("write b");
        // The model-io debug trace is not a conversation either
        std::fs::write(dir.join("c.model-io.jsonl"), "Kiwi-Fruit\n").expect("write c");
        let d_line = serde_json::to_string(&assistant_record("nothing relevant")).expect("ser");
        std::fs::write(dir.join("d.jsonl"), format!("{d_line}\n")).expect("write d");

        let hits = search_sessions_by_content(&dir, "kiwi-fruit");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hits.len(), 1, "only the conversation-line file may match");
        let hit = &hits[0];
        assert_eq!(hit.session_id, "a");
        // Snippet: original casing, full text kept when it fits the window
        assert_eq!(hit.before, "deploy the ");
        assert_eq!(hit.hit, "Kiwi-Fruit");
        assert_eq!(hit.after, " service");
    }

    /// Snippet windowing: long context is trimmed with … on the cut ends,
    /// whitespace (incl. newlines) collapses to single spaces
    #[test]
    fn search_sessions_by_content_snippet_window() {
        let dir =
            std::env::temp_dir().join(format!("pig-core-rollout-snippet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create sessions dir");
        let text = format!("{}\n\nKiwi-Fruit\t{}", "x".repeat(80), "y".repeat(100));
        let line = serde_json::to_string(&assistant_record(text)).expect("serialize");
        std::fs::write(dir.join("a.jsonl"), format!("{line}\n")).expect("write a");

        let hits = search_sessions_by_content(&dir, "kiwi-fruit");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.hit, "Kiwi-Fruit");
        // before_full = 80 x's + collapsed space (81 chars) → last 40 kept
        assert_eq!(hit.before, format!("…{} ", "x".repeat(39)));
        // after_full = collapsed space + 100 y's (101 chars) → first 60 kept
        assert_eq!(hit.after, format!(" {}…", "y".repeat(59)));
    }

    #[test]
    fn canonical_assistant_is_searchable() {
        let dir = std::env::temp_dir().join(format!(
            "pig-core-rollout-assistant-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create sessions dir");
        let record = RolloutRecord::Assistant {
            text: "answer with Kiwi-Fruit".into(),
            reasoning: None,
            replay: None,
            tool_calls: vec![],
            tool_execution_ids: vec![],
            ts_ms: 0,
            reasoning_ms: None,
        };
        let line = serde_json::to_string(&record).expect("serialize");
        std::fs::write(dir.join("a.jsonl"), format!("{line}\n")).expect("write record");
        let hits = search_sessions_by_content(&dir, "kiwi-fruit");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "a");
        assert_eq!(hits[0].hit, "Kiwi-Fruit");
    }

    #[test]
    fn canonical_reasoning_is_searchable() {
        let dir = std::env::temp_dir().join(format!(
            "pig-core-rollout-reasoning-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create sessions dir");
        let record = RolloutRecord::Assistant {
            text: "plain answer".into(),
            reasoning: Some("reasoning mentions Kiwi-Fruit".into()),
            replay: None,
            tool_calls: vec![],
            tool_execution_ids: vec![],
            ts_ms: 0,
            reasoning_ms: None,
        };
        let line = serde_json::to_string(&record).expect("serialize");
        std::fs::write(dir.join("a.jsonl"), format!("{line}\n")).expect("write record");
        let hits = search_sessions_by_content(&dir, "kiwi-fruit");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].hit, "Kiwi-Fruit");
    }

    fn meta_line(id: &str) -> String {
        format!(
            "{{\"type\":\"meta\",\"id\":\"{id}\",\"cwd\":\"/tmp\",\"title\":\"t\",\"created_at\":1,\"parent_agent_id\":null,\"run_id\":null}}\n"
        )
    }

    fn user_line(text: &str) -> String {
        format!("{{\"type\":\"user\",\"text\":\"{text}\",\"files\":[],\"images\":[]}}\n")
    }

    fn temp_rollout(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("pig-core-rollout-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create rollout dir");
        (dir.clone(), dir.join("s1.jsonl"))
    }

    /// A torn final line is recovered from the last valid prefix: the original
    /// bytes are backed up, the file is atomically rewritten, and a following
    /// append succeeds (opening the raw torn file would be refused).
    #[test]
    fn torn_final_line_recovers_with_backup() {
        let (dir, path) = temp_rollout("torn");
        let original = format!(
            "{}{} {{\"type\":\"user\",\"text\":\"tor",
            meta_line("s1"),
            user_line("hi")
        );
        std::fs::write(&path, &original).expect("write torn rollout");
        assert!(
            Rollout::open_append(&dir, "s1").is_err(),
            "a torn tail must not be appended to directly"
        );
        let (records, recovery) = Rollout::load_with_recovery(&path).expect("torn tail recovers");
        assert_eq!(records.len(), 2);
        let recovery = recovery.expect("recovery summary");
        assert_eq!(recovery.discarded_line, 3);
        assert_eq!(
            std::fs::read(&recovery.backup).expect("backup readable"),
            original.as_bytes(),
            "the backup keeps the exact original bytes"
        );
        let recovered = std::fs::read_to_string(&path).expect("recovered rollout");
        assert!(recovered.ends_with('\n'), "{recovered:?}");
        assert!(!recovered.contains("tor"), "{recovered:?}");
        let mut rollout = Rollout::open_append(&dir, "s1").expect("open after recovery");
        rollout
            .append(&assistant_record("after"))
            .expect("append after recovery");
        rollout.sync().expect("sync");
        let records = Rollout::load(&path).expect("reload");
        assert_eq!(records.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Corruption in the middle is a hard error with its line number and
    /// leaves the file untouched; it is never silently skipped.
    #[test]
    fn middle_corruption_is_a_hard_error() {
        let (dir, path) = temp_rollout("middle");
        let original = format!(
            "{}{}not-json\n{}",
            meta_line("s1"),
            user_line("hi"),
            user_line("later")
        );
        std::fs::write(&path, &original).expect("write corrupt rollout");
        let error = Rollout::load_with_recovery(&path).expect_err("middle corruption");
        assert!(
            format!("{error:?}").contains("line 3"),
            "the error names the corrupt line: {error:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("file intact"),
            original
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A syntactically complete final line without its newline is repaired
    /// before append; no record is lost.
    #[test]
    fn unterminated_valid_final_line_is_repaired() {
        let (dir, path) = temp_rollout("unterminated");
        let line = serde_json::to_string(&assistant_record("tail")).expect("serialize");
        std::fs::write(
            &path,
            format!("{}{}{}", meta_line("s1"), user_line("hi"), line),
        )
        .expect("write");
        let records = Rollout::load(&path).expect("load");
        assert_eq!(records.len(), 3);
        let repaired = std::fs::read_to_string(&path).expect("read repaired");
        assert!(repaired.ends_with('\n'));
        Rollout::open_append(&dir, "s1").expect("append after repair");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A live source (fork) is read without repairing or truncating it: the
    /// in-flight final line is simply ignored.
    #[test]
    fn snapshot_load_never_repairs_the_source() {
        let (dir, path) = temp_rollout("snapshot");
        let original = format!("{}{} {{\"type\":\"user\"", meta_line("s1"), user_line("hi"));
        std::fs::write(&path, &original).expect("write in-flight rollout");
        let records = Rollout::load_snapshot(&path).expect("snapshot load");
        assert_eq!(records.len(), 2);
        assert_eq!(
            std::fs::read_to_string(&path).expect("source intact"),
            original,
            "load_snapshot must not rewrite the live source"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Once a partial write poisoned the handle, later appends fail instead of
    /// concatenating onto a broken line.
    #[test]
    fn poisoned_rollout_refuses_later_appends() {
        let (dir, path) = temp_rollout("poisoned");
        std::fs::write(&path, format!("{}{}", meta_line("s1"), user_line("hi"))).expect("write");
        let mut rollout = Rollout::open_append(&dir, "s1").expect("open");
        rollout.poisoned = Some("simulated partial write".into());
        let error = rollout
            .append(&assistant_record("lost"))
            .expect_err("poisoned append");
        assert_eq!(error.kind, RolloutFailureKind::Poisoned);
        let records = Rollout::load(&path).expect("file still valid");
        assert_eq!(records.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_quota_rejects_the_whole_record_without_touching_prior_history() {
        let (dir, path) = temp_rollout("history-quota");
        let meta = SessionMeta {
            id: "s1".into(),
            title: "history quota".into(),
            title_source: pig_protocol::TitleSource::Custom,
            cwd: PathBuf::from("/tmp"),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: Default::default(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        let mut rollout = Rollout::create_with_limit(&dir, &meta, 2048).expect("create");
        rollout
            .append(&assistant_record("kept"))
            .expect("within quota");
        rollout.sync().expect("sync");
        let original = std::fs::read(&path).expect("original bytes");
        let used = original.len() as u64;
        let error = rollout
            .append(&assistant_record("x".repeat(4096)))
            .expect_err("quota is enforced before writing")
            .into_core(&path);
        assert!(matches!(
            error,
            CoreError::HistoryLimitExceeded {
                limit_bytes,
                used_bytes,
                attempted_bytes,
                ..
            } if limit_bytes == 2048 && used_bytes == used && attempted_bytes > limit_bytes
        ));
        assert_eq!(std::fs::read(&path).expect("preserved bytes"), original);

        let mut reopened = Rollout::open_append_with_limit(&dir, "s1", used).expect("reopen");
        assert!(reopened.append(&assistant_record("x")).is_err());
        assert_eq!(
            std::fs::read(&path).expect("unchanged after reopen"),
            original
        );
        assert_eq!(Rollout::load(&path).expect("replay").len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_delta_respects_watermark_and_skips_verbose_tool_stdout() {
        let records = vec![
            RolloutRecord::User {
                text: "Initial prompt".into(),
                files: vec!["src/auth.rs".into()],
                skills: Vec::new(),
                images: vec![],
                sent_at_ms: 1,
                sent_text: None,
                sent_images: vec![],
                model_text: None,
                sent_input_image: None,
            },
            RolloutRecord::ToolCall {
                execution_id: "e1".into(),
                tool: "ExecCommand".into(),
                summary: "cargo test".into(),
                arguments: "{}".into(),
                output: "HUGE_RAW_STDOUT_NOISE_DO_NOT_SYNC".into(),
                is_error: false,
                stopped: false,
                edit: Some(pig_protocol::EditDiff {
                    path: "src/auth.rs".into(),
                    unified_diff: String::new(),
                    additions: 5,
                    deletions: 1,
                }),
                agent_card: None,
                agent_cards: vec![],
                images: vec![],
                documents: vec![],
                delivered_notification_ids: vec![],
                recovery: None,
            },
            RolloutRecord::Assistant {
                text: "Updated token refresh invariants.".into(),
                reasoning: Some("SECRET_INTERNAL_REASONING".into()),
                replay: None,
                tool_calls: vec![],
                tool_execution_ids: vec![],
                ts_ms: 2,
                reasoning_ms: None,
            },
            RolloutRecord::User {
                text: "Second turn question".into(),
                files: vec![],
                skills: Vec::new(),
                images: vec![],
                sent_at_ms: 3,
                sent_text: None,
                sent_images: vec![],
                model_text: None,
                sent_input_image: None,
            },
        ];

        let (first_delta, seq1) = extract_incremental_delta(&records[..3], 0);
        assert_eq!(seq1, 3);
        assert!(first_delta.contains("Initial prompt"));
        assert!(first_delta.contains("Updated token refresh invariants."));
        assert!(first_delta.contains("src/auth.rs"));
        assert!(!first_delta.contains("HUGE_RAW_STDOUT_NOISE"));
        assert!(!first_delta.contains("SECRET_INTERNAL_REASONING"));

        let (second_delta, seq2) = extract_incremental_delta(&records, seq1);
        assert_eq!(seq2, 4);
        assert!(second_delta.contains("Second turn question"));
        assert!(!second_delta.contains("Initial prompt"));
    }
}
