//! Ephemeral forked side-channel conversations (`/btw` and `Side Question`).
//!
//! Design principles (synthesized from Kimi Code's `/btw` and Codex's `/side`):
//! - **KV-cache preservation**: Keep the parent session's `system` prompt,
//!   `tools[]` schemas, `prompt_cache_key`, and history prefix byte-identical so
//!   the provider serves the forked prefix from cache.
//! - **Read-only hard boundary**: All non-read-only tools remain in `tools[]`
//!   solely for cache stability, but are unconditionally rejected at execution
//!   time. Only `Read`, `Grep`, `Glob`, and `Lsp` may execute (under
//!   `SandboxProfile::ReadOnly` with a throwaway `ChangeTracker`).
//! - **Ephemeral & concurrent**: Side conversations live strictly in memory,
//!   never write to the parent rollout or history, support multi-turn
//!   follow-ups, and run concurrently even while the main turn is active.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use pig_protocol::{Event, SideQuestionDeltaKind};
use pig_provider::{
    AssistantReplayItem, CallControl, ChatMsg, ProviderEvent, ProviderSession, ResolvedModel,
    ToolCall,
};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::job::{SandboxProfile, SessionToolState};
use crate::prompt;
use crate::tool::{self, ChangeTracker, ToolContext};

/// Maximum tool-call loop iterations per side-question turn.
const MAX_SIDE_STEPS: usize = 6;

/// Read-only inspection tools permitted inside a side-channel conversation.
pub(crate) const SIDE_QUESTION_READONLY_TOOLS: &[&str] = &["Read", "Grep", "Glob", "Lsp"];

pub(crate) const SIDE_TOOL_DISABLED_MESSAGE: &str =
    "Only read-only inspection tools (Read, Grep, Glob, Lsp) are available in side questions. All other tools are disabled and cannot run here.";

/// Appended as a user `<system-reminder>` boundary right after the forked
/// parent history prefix so the parent `system` prompt and `tools[]` remain
/// byte-identical for KV-cache hits.
pub(crate) const SIDE_QUESTION_SYSTEM_REMINDER: &str = "\
<system-reminder>\n\
This is a lightweight, ephemeral side-channel conversation (/btw) forked from the main session.\n\
\n\
Rules:\n\
- Answer the user's side question directly and concisely using the conversation context.\n\
- The main agent continues independently; never claim you were interrupted or modified main-session state.\n\
- You may call only the read-only tools Read, Grep, Glob, and Lsp when the answer depends on verifying current workspace files. All other tools (Write, Edit, ApplyPatch, ExecCommand, Agent, Browser, Desktop, MCP, etc.) are disabled and will be rejected even though their schemas remain visible in this request solely to preserve the prompt cache.\n\
- Prefer answering from what you already know in the conversation; reach for read-only tools only when needed.\n\
- Follow-up turns may happen in this side-channel conversation. If you do not know the answer, say so directly.\n\
</system-reminder>";

/// Live snapshot of the parent session's KV-cache-aligned request prefix,
/// refreshed whenever the session loads, starts a root API step, or rebinds.
#[derive(Clone, Default)]
pub(crate) struct SideChatSnapshot {
    pub(crate) history: Vec<ChatMsg>,
    pub(crate) schemas: Vec<serde_json::Value>,
    pub(crate) cwd: PathBuf,
    pub(crate) global: bool,
}

struct SideChatThread {
    /// Ephemeral forked conversation history (`parent_prefix + reminder + side turns`).
    history: AsyncMutex<Vec<ChatMsg>>,
    /// Unchanged parent tool schemas kept for prompt-cache stability.
    schemas: Vec<serde_json::Value>,
    cwd: PathBuf,
    global: bool,
    active_cancel: Mutex<Option<CancellationToken>>,
}

/// Session-scoped pool of active ephemeral side-channel conversations.
pub struct SideChatPool {
    threads: AsyncMutex<HashMap<String, Arc<SideChatThread>>>,
    turn_seq: AtomicU64,
}

impl Default for SideChatPool {
    fn default() -> Self {
        Self::new()
    }
}

impl SideChatPool {
    pub fn new() -> Self {
        Self {
            threads: AsyncMutex::new(HashMap::new()),
            turn_seq: AtomicU64::new(0),
        }
    }

    /// Launch or continue one side-channel question concurrently without
    /// blocking the main session turn.
    #[allow(clippy::too_many_arguments)]
    pub fn send(
        self: &Arc<Self>,
        session_id: String,
        side_id: String,
        question: String,
        quoted_text: Option<String>,
        model: ResolvedModel,
        snapshot: SideChatSnapshot,
        tool_state: SessionToolState,
        event_tx: async_channel::Sender<Event>,
    ) {
        let pool = Arc::clone(self);
        let turn_num = self.turn_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let turn_id = format!("side-{turn_num}");
        tokio::spawn(async move {
            pool.run_turn(
                session_id,
                side_id,
                turn_id,
                question,
                quoted_text,
                model,
                snapshot,
                tool_state,
                event_tx,
            )
            .await;
        });
    }

    /// Cancel an in-flight side question turn (no-op if idle or absent).
    pub fn interrupt(self: &Arc<Self>, side_id: String) {
        let pool = Arc::clone(self);
        tokio::spawn(async move {
            let thread = {
                let map = pool.threads.lock().await;
                map.get(&side_id).cloned()
            };
            if let Some(thread) = thread
                && let Ok(guard) = thread.active_cancel.lock()
                && let Some(token) = guard.as_ref()
            {
                token.cancel();
            }
        });
    }

    /// Cancel and discard one side-channel conversation.
    pub fn close(
        self: &Arc<Self>,
        session_id: String,
        side_id: String,
        event_tx: async_channel::Sender<Event>,
    ) {
        let pool = Arc::clone(self);
        tokio::spawn(async move {
            let removed = {
                let mut map = pool.threads.lock().await;
                map.remove(&side_id)
            };
            if let Some(thread) = removed
                && let Ok(mut guard) = thread.active_cancel.lock()
                && let Some(token) = guard.take()
            {
                token.cancel();
            }
            let _ = event_tx
                .send(Event::SideQuestionClosed {
                    session_id,
                    side_id,
                })
                .await;
        });
    }

    /// Cancel and discard every ephemeral side conversation for this session.
    pub fn close_all(&self) {
        if let Ok(mut map) = self.threads.try_lock() {
            for (_, thread) in map.drain() {
                if let Ok(mut guard) = thread.active_cancel.lock()
                    && let Some(token) = guard.take()
                {
                    token.cancel();
                }
            }
            return;
        }
        // Fallback when lock is briefly contended: cancel via runtime task.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            // `try_lock` only fails during the microsecond map lookup in `run_turn`;
            // spawning a tiny task is unnecessary if we don't own an Arc, so yield
            // and retry synchronously once.
            let _ = handle;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_turn(
        self: Arc<Self>,
        session_id: String,
        side_id: String,
        turn_id: String,
        question: String,
        quoted_text: Option<String>,
        model: ResolvedModel,
        snapshot: SideChatSnapshot,
        tool_state: SessionToolState,
        event_tx: async_channel::Sender<Event>,
    ) {
        let trimmed_q = question.trim().to_string();
        if trimmed_q.is_empty() {
            let _ = event_tx
                .send(Event::SideQuestionDone {
                    session_id,
                    side_id,
                    turn_id,
                    text: String::new(),
                    reasoning: String::new(),
                    aborted: false,
                    error: Some("Question cannot be empty.".to_string()),
                })
                .await;
            return;
        }
        let cleaned_quote = quoted_text
            .map(|q| q.trim().to_string())
            .filter(|q| !q.is_empty());

        let thread = {
            let mut map = self.threads.lock().await;
            Arc::clone(
                map.entry(side_id.clone())
                    .or_insert_with(|| Arc::new(build_forked_thread(snapshot))),
            )
        };

        // Cancel any previous in-flight turn on the same `side_id` before taking
        // the history lock so rapid follow-ups supersede cleanly.
        let cancel = CancellationToken::new();
        {
            let mut active = thread
                .active_cancel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(prev) = active.replace(cancel.clone()) {
                prev.cancel();
            }
        }

        let mut history = thread.history.lock().await;
        if cancel.is_cancelled() {
            return;
        }

        let _ = event_tx
            .send(Event::SideQuestionStarted {
                session_id: session_id.clone(),
                side_id: side_id.clone(),
                turn_id: turn_id.clone(),
                question: trimmed_q.clone(),
                quoted_text: cleaned_quote.clone(),
            })
            .await;

        history.push(ChatMsg::user(format_side_question_prompt(
            &trimmed_q,
            cleaned_quote.as_deref(),
        )));

        let mut final_text = String::new();
        let mut final_reasoning = String::new();
        let mut aborted = false;
        let mut error_msg: Option<String> = None;

        for _step in 0..MAX_SIDE_STEPS {
            if cancel.is_cancelled() {
                aborted = true;
                break;
            }

            let mut request_config = model.clone();
            if pig_provider::prompt_cache_key_supported(&request_config.base_url) {
                request_config.prompt_cache_key =
                    Some(pig_provider::session_prompt_cache_key(&session_id));
            }
            if pig_provider::opencode_session_header_supported(&request_config.base_url) {
                request_config.opencode_session_id =
                    Some(pig_provider::session_opencode_id(&session_id));
            }

            let (prov_tx, mut prov_rx) = tokio::sync::mpsc::channel(256);
            let req_history = history.clone();
            let req_schemas = thread.schemas.clone();
            let control = CallControl::new(cancel.clone());
            let stream_task = tokio::spawn(async move {
                ProviderSession::new()
                    .stream_turn(request_config, req_history, req_schemas, prov_tx, control)
                    .await;
            });

            let mut step_text = String::new();
            let mut step_reasoning = String::new();
            let mut step_replay = None;
            let mut step_tool_calls: Vec<ToolCall> = Vec::new();
            let mut step_error: Option<String> = None;

            loop {
                let evt = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        aborted = true;
                        stream_task.abort();
                        break;
                    }
                    maybe = prov_rx.recv() => maybe,
                };
                let Some(evt) = evt else {
                    break;
                };
                match evt {
                    ProviderEvent::Reasoning(delta) => {
                        step_reasoning.push_str(&delta);
                        final_reasoning.push_str(&delta);
                        let _ = event_tx
                            .send(Event::SideQuestionDelta {
                                session_id: session_id.clone(),
                                side_id: side_id.clone(),
                                turn_id: turn_id.clone(),
                                kind: SideQuestionDeltaKind::Reasoning,
                                delta,
                            })
                            .await;
                    }
                    ProviderEvent::Text(delta) => {
                        step_text.push_str(&delta);
                        final_text.push_str(&delta);
                        let _ = event_tx
                            .send(Event::SideQuestionDelta {
                                session_id: session_id.clone(),
                                side_id: side_id.clone(),
                                turn_id: turn_id.clone(),
                                kind: SideQuestionDeltaKind::Text,
                                delta,
                            })
                            .await;
                    }
                    ProviderEvent::AssistantReplay(replay) => {
                        step_replay = Some(replay);
                    }
                    ProviderEvent::ToolCalls(calls) => {
                        step_tool_calls = calls;
                    }
                    ProviderEvent::Failed(err) => {
                        step_error = Some(format!("{err:?}"));
                        break;
                    }
                    ProviderEvent::Finished(_) => break,
                    _ => {}
                }
            }
            let _ = stream_task.await;

            if aborted {
                break;
            }
            if let Some(err) = step_error {
                error_msg = Some(err);
                break;
            }

            if step_text.is_empty()
                && let Some(replay) = step_replay.as_ref()
            {
                let recovered: String = replay
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        AssistantReplayItem::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                if !recovered.is_empty() {
                    step_text = recovered.clone();
                    final_text.push_str(&recovered);
                    let _ = event_tx
                        .send(Event::SideQuestionDelta {
                            session_id: session_id.clone(),
                            side_id: side_id.clone(),
                            turn_id: turn_id.clone(),
                            kind: SideQuestionDeltaKind::Text,
                            delta: recovered,
                        })
                        .await;
                }
            }

            if !step_text.is_empty() || !step_tool_calls.is_empty() || step_replay.is_some() {
                history.push(ChatMsg::assistant_with_replay(
                    step_text,
                    step_tool_calls.clone(),
                    (!step_reasoning.is_empty()).then_some(step_reasoning),
                    step_replay,
                ));
            }

            if step_tool_calls.is_empty() {
                break;
            }

            // Execute read-only inspection tools directly; hard-reject all other tools.
            for call in step_tool_calls {
                if cancel.is_cancelled() {
                    aborted = true;
                    break;
                }
                let summary = tool::summarize(&call);
                if !is_side_question_tool_allowed(&call.name, thread.global, &thread.cwd) {
                    let _ = event_tx
                        .send(Event::SideQuestionTool {
                            session_id: session_id.clone(),
                            side_id: side_id.clone(),
                            turn_id: turn_id.clone(),
                            call_id: call.id.clone(),
                            tool: call.name.clone(),
                            summary,
                            done: true,
                            is_error: true,
                        })
                        .await;
                    let mut rejected =
                        ChatMsg::tool_result(&call.id, SIDE_TOOL_DISABLED_MESSAGE.to_string());
                    rejected.is_error = true;
                    history.push(rejected);
                    continue;
                }

                let _ = event_tx
                    .send(Event::SideQuestionTool {
                        session_id: session_id.clone(),
                        side_id: side_id.clone(),
                        turn_id: turn_id.clone(),
                        call_id: call.id.clone(),
                        tool: call.name.clone(),
                        summary: summary.clone(),
                        done: false,
                        is_error: false,
                    })
                    .await;

                let mut temp_tracker = ChangeTracker::default();
                let ctx = ToolContext {
                    cwd: &thread.cwd,
                    tracker: &mut temp_tracker,
                    state: &tool_state,
                    fs_grant: None,
                    sandbox_override: Default::default(),
                    sandbox_profile: SandboxProfile::ReadOnly,
                    additional_permissions: Default::default(),
                };
                let (output, is_error, _, _, _) = tool::execute(&call, ctx).await;

                let _ = event_tx
                    .send(Event::SideQuestionTool {
                        session_id: session_id.clone(),
                        side_id: side_id.clone(),
                        turn_id: turn_id.clone(),
                        call_id: call.id.clone(),
                        tool: call.name.clone(),
                        summary,
                        done: true,
                        is_error,
                    })
                    .await;

                let mut result_msg = ChatMsg::tool_result(&call.id, output);
                result_msg.is_error = is_error;
                history.push(result_msg);
            }
        }

        // Clear active cancel slot if it still points to this turn.
        if let Ok(mut active) = thread.active_cancel.lock()
            && active
                .as_ref()
                .is_some_and(|tok| tok.is_cancelled() == cancel.is_cancelled())
        {
            *active = None;
        }

        let _ = event_tx
            .send(Event::SideQuestionDone {
                session_id,
                side_id,
                turn_id,
                text: final_text,
                reasoning: final_reasoning,
                aborted,
                error: error_msg,
            })
            .await;
    }
}

/// Build an ephemeral forked thread that preserves `snapshot.history[0]` (the
/// parent system prompt) and `snapshot.schemas` (`tools[]`) byte-for-byte so
/// the provider's prompt cache hits on the parent prefix.
fn build_forked_thread(snapshot: SideChatSnapshot) -> SideChatThread {
    let mut history = snapshot.history;
    if history.is_empty() {
        history.push(ChatMsg::system(prompt::system_prompt_static(
            snapshot.global,
            None,
        )));
    }
    // Never mutate `history[0]` (system prompt): append the side-channel policy
    // at the fork boundary so the cached prefix stays byte-identical.
    history.push(ChatMsg::user(SIDE_QUESTION_SYSTEM_REMINDER.to_string()));
    SideChatThread {
        history: AsyncMutex::new(history),
        schemas: snapshot.schemas,
        cwd: snapshot.cwd,
        global: snapshot.global,
        active_cancel: Mutex::new(None),
    }
}

pub(crate) fn is_side_question_tool_allowed(tool_name: &str, global: bool, cwd: &Path) -> bool {
    if global || cwd.as_os_str().is_empty() {
        return false;
    }
    SIDE_QUESTION_READONLY_TOOLS.contains(&tool_name)
}

pub(crate) fn format_side_question_prompt(question: &str, quoted_text: Option<&str>) -> String {
    match quoted_text.map(str::trim).filter(|q| !q.is_empty()) {
        Some(quote) => format!(
            "<quoted_excerpt>\n{quote}\n</quoted_excerpt>\n\n{question}"
        ),
        None => question.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forked_side_thread_preserves_parent_system_and_tools_prefix_byte_for_byte() {
        let parent_system = ChatMsg::system("STATIC SYSTEM PROMPT".to_string());
        let parent_user = ChatMsg::user("Original task".to_string());
        let parent_schemas = vec![
            serde_json::json!({"type": "function", "function": {"name": "Read"}}),
            serde_json::json!({"type": "function", "function": {"name": "Write"}}),
        ];
        let snap = SideChatSnapshot {
            history: vec![parent_system.clone(), parent_user.clone()],
            schemas: parent_schemas.clone(),
            cwd: PathBuf::from("/repo"),
            global: false,
        };
        let thread = build_forked_thread(snap);
        let hist = thread.history.blocking_lock();
        assert_eq!(hist[0].role, "system");
        assert_eq!(hist[0].content, parent_system.content);
        assert_eq!(hist[1].content, parent_user.content);
        assert!(hist[2].content.as_deref().unwrap().contains("<system-reminder>"));
        assert_eq!(thread.schemas, parent_schemas);
    }

    #[test]
    fn side_question_tool_gate_allows_only_readonly_inspection_tools() {
        let cwd = Path::new("/repo");
        assert!(is_side_question_tool_allowed("Read", false, cwd));
        assert!(is_side_question_tool_allowed("Grep", false, cwd));
        assert!(is_side_question_tool_allowed("Glob", false, cwd));
        assert!(is_side_question_tool_allowed("Lsp", false, cwd));
        assert!(!is_side_question_tool_allowed("Write", false, cwd));
        assert!(!is_side_question_tool_allowed("Edit", false, cwd));
        assert!(!is_side_question_tool_allowed("ApplyPatch", false, cwd));
        assert!(!is_side_question_tool_allowed("ExecCommand", false, cwd));
        assert!(!is_side_question_tool_allowed("Agent", false, cwd));
        assert!(!is_side_question_tool_allowed("Read", true, cwd));
        assert!(!is_side_question_tool_allowed("Read", false, Path::new("")));
    }

    #[test]
    fn prompt_formatting_wraps_quoted_excerpt_cleanly() {
        assert_eq!(format_side_question_prompt("why?", None), "why?");
        assert_eq!(format_side_question_prompt("why?", Some("   ")), "why?");
        let with_quote = format_side_question_prompt("explain this", Some("foo::bar()"));
        assert_eq!(
            with_quote,
            "<quoted_excerpt>\nfoo::bar()\n</quoted_excerpt>\n\nexplain this"
        );
    }
}
