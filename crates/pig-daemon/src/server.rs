use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fs2::FileExt as _;
use futures_util::{SinkExt as _, StreamExt as _};
use pig_core::{AgentHandle, Projected, ProjectionRegistry, ProjectionResync};
use pig_protocol::{
    ContextBreakdown, ContextUsageSnapshot, DispatchProvenance, DispatchSessionState, Event,
    EventCursor, EventEnvelope, JobSummary, Op, PendingApprovalRequest, PendingQuestionRequest,
    SessionNotification, SessionStateSnapshot, TodoItem, TurnHookRunSnapshot, TurnStateSnapshot,
    TurnStatusSnapshot,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

use crate::{
    DAEMON_HISTORY, DAEMON_PROTOCOL_VERSION, DaemonEndpoint, DaemonMessage, DaemonRequest,
    ProjectedEventBatch,
};

pub(crate) const SUBSCRIBER_CHANNEL_CAPACITY: usize = DAEMON_HISTORY + 64;
/// Byte budget for the in-memory projected event replay buffer. Large
/// `ConversationSnapshot` / tool-output batches are evicted oldest-first once
/// this budget is exceeded while always keeping the newest batch.
const DAEMON_HISTORY_MAX_BYTES: usize = 8 * 1024 * 1024;

struct HistoryEntry {
    batch: ProjectedEventBatch,
    bytes: usize,
}

fn estimate_item_bytes(item: &pig_protocol::ConversationItem) -> usize {
    use pig_protocol::ConversationItem;
    match item {
        ConversationItem::User { text, files, .. } => {
            128 + text.len() + files.iter().map(String::len).sum::<usize>()
        }
        ConversationItem::Markdown { text, .. } | ConversationItem::Reasoning { text, .. } => {
            128 + text.len()
        }
        ConversationItem::Tool {
            summary,
            detail,
            output,
            edit,
            ..
        } => {
            192 + summary.len()
                + detail.len()
                + output.len()
                + edit
                    .as_ref()
                    .map_or(0, |d| d.path.len() + d.unified_diff.len())
        }
        ConversationItem::Note { text, summary, .. } => {
            128 + text.len() + summary.as_ref().map_or(0, String::len)
        }
        ConversationItem::Notification { notifications, .. } => 128 + notifications.len() * 256,
        ConversationItem::Expert { text, .. } => 160 + text.len(),
    }
}

fn estimate_event_bytes(event: &Event) -> usize {
    match event {
        Event::ConversationSnapshot { items, .. } => {
            128 + items.iter().map(estimate_item_bytes).sum::<usize>()
        }
        Event::ConversationUpdate { item, .. } => 96 + estimate_item_bytes(item),
        Event::ConversationTextDelta { delta, .. } => 96 + delta.len(),
        Event::TextDelta { delta, .. } | Event::ReasoningDelta { delta, .. } => 96 + delta.len(),
        Event::TextDone { full_text, .. } => 96 + full_text.len(),
        Event::ToolCallBegin {
            input_summary,
            detail,
            ..
        } => 128 + input_summary.len() + detail.len(),
        Event::ToolCallEnd { output, edit, .. } => {
            128 + output.len()
                + edit
                    .as_ref()
                    .map_or(0, |d| d.path.len() + d.unified_diff.len())
        }
        Event::FileChanged {
            path, unified_diff, ..
        } => 128 + path.len() + unified_diff.len(),
        Event::ContextCompacted { note, summary, .. } => {
            128 + note.len() + summary.as_ref().map_or(0, String::len)
        }
        Event::UserMessage { text, .. } => 128 + text.len(),
        _ => 128,
    }
}

fn estimate_batch_bytes(batch: &ProjectedEventBatch) -> usize {
    96 + batch.events.iter().map(estimate_event_bytes).sum::<usize>()
}
const PONG_CHANNEL_CAPACITY: usize = 16;
pub(crate) const MAX_DISPATCH_QUESTION_AUTO_REPLIES: u32 = 5;

#[derive(Clone, Debug)]
pub(crate) struct ActiveDispatchState {
    pub provenance: DispatchProvenance,
    pub human_taken_over: bool,
    pub auto_question_replies: u32,
    pub awaiting_question_ids: HashSet<String>,
    pub escalated_question_id: Option<String>,
    pub escalated_reason: Option<String>,
}

impl ActiveDispatchState {
    fn to_wire(&self, session_id: &str) -> DispatchSessionState {
        let mut awaiting: Vec<String> = self.awaiting_question_ids.iter().cloned().collect();
        awaiting.sort();
        DispatchSessionState {
            session_id: session_id.to_string(),
            provenance: Some(self.provenance.clone()),
            human_taken_over: self.human_taken_over,
            awaiting_dispatcher_question_ids: awaiting,
            escalated_question_id: self.escalated_question_id.clone(),
            escalated_reason: self.escalated_reason.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub cwd: PathBuf,
    pub config_path: Option<PathBuf>,
    pub selftest: bool,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default)]
struct SessionOverlay {
    ready: bool,
    configuration: Option<pig_protocol::SessionConfigurationSnapshot>,
    turns: Vec<TurnStateSnapshot>,
    active_turn_id: Option<String>,
    hook_seq: u64,
    pending_queue: Vec<pig_protocol::QueueItem>,
    steer_queue: Vec<pig_protocol::QueueItem>,
    approvals: HashMap<String, PendingApprovalRequest>,
    questions: HashMap<String, PendingQuestionRequest>,
    todos: Vec<TodoItem>,
    tasks: Vec<JobSummary>,
    session_notifications: Vec<SessionNotification>,
    context_usage: Option<ContextUsageSnapshot>,
    context_breakdown: Option<ContextBreakdown>,
}

impl SessionOverlay {
    fn active_turn_mut(&mut self) -> Option<&mut TurnStateSnapshot> {
        if let Some(active_id) = self.active_turn_id.as_deref()
            && let Some(pos) = self.turns.iter().position(|turn| turn.id == active_id)
        {
            return self.turns.get_mut(pos);
        }
        self.turns.last_mut()
    }

    fn apply(&mut self, event: &Event) {
        match event {
            Event::TurnStarted { turn_id, .. } => {
                self.active_turn_id = Some(turn_id.clone());
                if !self.turns.iter().any(|turn| turn.id == *turn_id) {
                    self.turns.push(TurnStateSnapshot {
                        id: turn_id.clone(),
                        status: TurnStatusSnapshot::Running,
                        started_at_ms: now_ms(),
                        duration_ms: None,
                        stats: None,
                        finish_reason: None,
                        changes: Vec::new(),
                        hooks: Vec::new(),
                    });
                }
            }
            Event::TurnComplete {
                duration_ms,
                stats,
                finish_reason,
                ..
            } => {
                if let Some(turn) = self.active_turn_mut()
                    && turn.status == TurnStatusSnapshot::Running
                {
                    turn.status = TurnStatusSnapshot::Done;
                    turn.duration_ms = if *duration_ms > 0 {
                        Some(*duration_ms)
                    } else if let Some(s) = stats {
                        Some(s.duration_ms)
                    } else {
                        Some(0)
                    };
                    turn.stats = stats.clone();
                    turn.finish_reason = *finish_reason;
                }
                self.approvals.clear();
                self.questions.clear();
            }
            Event::TurnFileChanges { files, .. } => {
                if let Some(turn) = self.active_turn_mut() {
                    turn.changes = files.clone();
                }
            }
            Event::HookRunFinished {
                hook_event,
                label,
                source,
                duration_ms,
                state,
                reason,
                ..
            } => {
                self.hook_seq += 1;
                let id = format!("hook-{}", self.hook_seq);
                if let Some(turn) = self.active_turn_mut() {
                    turn.hooks.push(TurnHookRunSnapshot {
                        id,
                        hook_event: hook_event.clone(),
                        label: label.clone(),
                        source: source.clone(),
                        duration_ms: *duration_ms,
                        state: *state,
                        reason: reason.clone(),
                    });
                }
            }
            Event::MessageRecalled { .. } => {
                self.turns.pop();
                self.active_turn_id = self.turns.last().map(|turn| turn.id.clone());
            }
            Event::Error { fatal, .. } => {
                if *fatal {
                    let now = now_ms();
                    if let Some(turn) = self.active_turn_mut()
                        && turn.status == TurnStatusSnapshot::Running
                    {
                        turn.status = TurnStatusSnapshot::Stopped;
                        turn.duration_ms = Some(now.saturating_sub(turn.started_at_ms));
                    }
                    self.approvals.clear();
                    self.questions.clear();
                }
            }
            Event::QueueChanged { items, .. } => self.pending_queue = items.clone(),
            Event::SteerChanged { items, .. } => self.steer_queue = items.clone(),
            Event::PermissionsChanged { permissions, .. } => {
                if let Some(configuration) = self.configuration.as_mut() {
                    configuration.permissions = *permissions;
                }
            }
            Event::PlanModeChanged { enabled, .. } => {
                if let Some(configuration) = self.configuration.as_mut() {
                    configuration.plan_enabled = *enabled;
                }
            }
            Event::TodoListChanged { items, .. } => self.todos = items.clone(),
            Event::JobListChanged { tasks, .. } => self.tasks = tasks.clone(),
            Event::SessionNotificationQueueChanged { notifications, .. } => {
                self.session_notifications = notifications.clone();
            }
            Event::ContextUsage {
                used,
                total,
                cache_read_total,
                input_total,
                output_total,
                steps_total,
                decode_ms_total,
                recent_output,
                recent_decode_ms,
                recent_ttft_ms,
                ..
            } => {
                self.context_usage = Some(ContextUsageSnapshot {
                    used: *used,
                    total: *total,
                    cache_read_total: *cache_read_total,
                    input_total: *input_total,
                    output_total: *output_total,
                    steps_total: *steps_total,
                    decode_ms_total: *decode_ms_total,
                    recent_output: *recent_output,
                    recent_decode_ms: *recent_decode_ms,
                    recent_ttft_ms: *recent_ttft_ms,
                });
            }
            Event::ContextBreakdownChanged { breakdown, .. } => {
                self.context_breakdown = Some(breakdown.clone());
            }
            Event::ApprovalRequested {
                request_id,
                tool,
                detail,
                danger_key,
                requested_write_roots,
                available_decisions,
                ..
            } => {
                self.approvals.insert(
                    request_id.clone(),
                    PendingApprovalRequest {
                        request_id: request_id.clone(),
                        tool: tool.clone(),
                        detail: detail.clone(),
                        danger_key: danger_key.clone(),
                        requested_write_roots: requested_write_roots.clone(),
                        available_decisions: available_decisions.clone(),
                        dispatch_provenance: None,
                    },
                );
            }
            Event::ApprovalResolved { request_id, .. } => {
                self.approvals.remove(request_id);
            }
            Event::QuestionRequested {
                request_id,
                questions,
                ..
            } => {
                self.questions.insert(
                    request_id.clone(),
                    PendingQuestionRequest {
                        request_id: request_id.clone(),
                        questions: questions.clone(),
                        dispatch_provenance: None,
                        awaiting_dispatcher: false,
                        escalated_reason: None,
                    },
                );
            }
            Event::QuestionResolved { request_id, .. } => {
                self.questions.remove(request_id);
            }
            Event::TurnAborted { .. } => {
                let now = now_ms();
                if let Some(turn) = self.active_turn_mut()
                    && turn.status == TurnStatusSnapshot::Running
                {
                    turn.status = TurnStatusSnapshot::Stopped;
                    turn.duration_ms = Some(now.saturating_sub(turn.started_at_ms));
                }
                self.approvals.clear();
                self.questions.clear();
            }
            _ => {}
        }
    }
}

struct Subscriber {
    sender: async_channel::Sender<DaemonMessage>,
    pending_attach: Option<String>,
    session_filter: Option<HashSet<String>>,
}

impl Subscriber {
    fn accepts_session(&self, session_id: Option<&str>) -> bool {
        let Some(allowed) = &self.session_filter else {
            return true;
        };
        session_id.is_none_or(|id| allowed.contains(id))
    }
}

pub(crate) struct SharedState {
    epoch: String,
    latest: u64,
    history: VecDeque<HistoryEntry>,
    history_bytes: usize,
    max_history_bytes: usize,
    projection: ProjectionRegistry,
    sessions: HashMap<String, SessionOverlay>,
    dispatches: HashMap<String, ActiveDispatchState>,
    loading_sessions: HashSet<String>,
    workspaces: Vec<String>,
    latest_plugin_snapshot: Option<Event>,
    latest_plugin_runtime: HashMap<String, String>,
    subscribers: HashMap<u64, Subscriber>,
    next_subscriber: u64,
}

impl SharedState {
    fn new(epoch: String) -> Self {
        Self {
            epoch,
            latest: 0,
            history: VecDeque::with_capacity(DAEMON_HISTORY),
            history_bytes: 0,
            max_history_bytes: DAEMON_HISTORY_MAX_BYTES,
            projection: ProjectionRegistry::new(),
            sessions: HashMap::new(),
            dispatches: HashMap::new(),
            loading_sessions: HashSet::new(),
            workspaces: Vec::new(),
            latest_plugin_snapshot: None,
            latest_plugin_runtime: HashMap::new(),
            subscribers: HashMap::new(),
            next_subscriber: 0,
        }
    }

    pub(crate) fn register_dispatch(
        &mut self,
        session_id: String,
        provenance: DispatchProvenance,
    ) {
        let state = ActiveDispatchState {
            provenance,
            human_taken_over: false,
            auto_question_replies: 0,
            awaiting_question_ids: HashSet::new(),
            escalated_question_id: None,
            escalated_reason: None,
        };
        let wire = state.to_wire(&session_id);
        self.dispatches.insert(session_id, state);
        self.broadcast_message(DaemonMessage::DispatchState(wire));
    }

    pub(crate) fn dispatch_session_state(&self, session_id: &str) -> Option<DispatchSessionState> {
        self.dispatches
            .get(session_id)
            .map(|d| d.to_wire(session_id))
    }

    pub(crate) fn is_human_taken_over(&self, session_id: &str) -> bool {
        self.dispatches
            .get(session_id)
            .is_some_and(|d| d.human_taken_over)
    }

    pub(crate) fn should_route_question_to_dispatcher(&self, session_id: &str) -> bool {
        self.dispatches.get(session_id).is_some_and(|d| {
            !d.human_taken_over && d.auto_question_replies < MAX_DISPATCH_QUESTION_AUTO_REPLIES
        })
    }

    pub(crate) fn is_question_awaiting_dispatcher(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> bool {
        self.dispatches
            .get(session_id)
            .is_some_and(|d| d.awaiting_question_ids.contains(request_id))
    }

    pub(crate) fn mark_human_takeover(&mut self, session_id: &str) -> bool {
        let wire = {
            let Some(dispatch) = self.dispatches.get_mut(session_id) else {
                return false;
            };
            if dispatch.human_taken_over && dispatch.awaiting_question_ids.is_empty() {
                return false;
            }
            dispatch.human_taken_over = true;
            dispatch.awaiting_question_ids.clear();
            dispatch.to_wire(session_id)
        };
        if let Some(overlay) = self.sessions.get_mut(session_id) {
            for q in overlay.questions.values_mut() {
                q.awaiting_dispatcher = false;
            }
        }
        self.broadcast_message(DaemonMessage::DispatchState(wire));
        true
    }

    pub(crate) fn record_bot_question_reply(
        &mut self,
        session_id: &str,
        request_id: &str,
    ) -> Result<bool, String> {
        let pending = self
            .sessions
            .get(session_id)
            .is_some_and(|overlay| overlay.questions.contains_key(request_id));
        if !pending {
            return Ok(false);
        }
        if let Some(dispatch) = self.dispatches.get(session_id) {
            if dispatch.human_taken_over {
                return Err(
                    "Dispatched session has already been taken over by the user.".to_string(),
                );
            }
            if dispatch.auto_question_replies >= MAX_DISPATCH_QUESTION_AUTO_REPLIES {
                return Err(format!(
                    "Automatic question reply limit ({MAX_DISPATCH_QUESTION_AUTO_REPLIES}) reached for this dispatch; escalate to the user instead."
                ));
            }
        }
        let wire = if let Some(dispatch) = self.dispatches.get_mut(session_id) {
            dispatch.auto_question_replies += 1;
            dispatch.awaiting_question_ids.remove(request_id);
            Some(dispatch.to_wire(session_id))
        } else {
            None
        };
        if let Some(wire) = wire {
            self.broadcast_message(DaemonMessage::DispatchState(wire));
        }
        Ok(true)
    }

    pub(crate) fn escalate_dispatched_question(
        &mut self,
        session_id: &str,
        request_id: &str,
        reason: Option<String>,
    ) -> bool {
        let Some(overlay) = self.sessions.get_mut(session_id) else {
            return false;
        };
        let Some(question) = overlay.questions.get_mut(request_id) else {
            return false;
        };
        let was_awaiting = question.awaiting_dispatcher;
        question.awaiting_dispatcher = false;
        if reason.is_some() {
            question.escalated_reason = reason.clone();
        }
        let wire = if let Some(dispatch) = self.dispatches.get_mut(session_id) {
            let removed = dispatch.awaiting_question_ids.remove(request_id);
            dispatch.escalated_question_id = Some(request_id.to_string());
            dispatch.escalated_reason = reason;
            if was_awaiting || removed || dispatch.escalated_reason.is_some() {
                Some(dispatch.to_wire(session_id))
            } else {
                None
            }
        } else {
            None
        };
        if let Some(wire) = wire {
            self.broadcast_message(DaemonMessage::DispatchState(wire));
        }
        true
    }

    pub(crate) fn clear_dispatch(&mut self, session_id: &str, assignment_id: &str) {
        let should_remove = self
            .dispatches
            .get(session_id)
            .is_some_and(|d| d.provenance.assignment_id == assignment_id);
        if should_remove {
            self.dispatches.remove(session_id);
            self.broadcast_message(DaemonMessage::DispatchState(DispatchSessionState {
                session_id: session_id.to_string(),
                provenance: None,
                human_taken_over: false,
                awaiting_dispatcher_question_ids: Vec::new(),
                escalated_question_id: None,
                escalated_reason: None,
            }));
        }
    }

    pub(crate) fn workspace_paths(&self) -> Vec<String> {
        self.workspaces.clone()
    }

    pub(crate) fn is_session_loaded(&self, session_id: &str) -> bool {
        self.sessions.contains_key(session_id)
    }

    pub(crate) fn session_live_status(
        &self,
        session_id: &str,
    ) -> (
        bool,
        Vec<PendingApprovalRequest>,
        Vec<PendingQuestionRequest>,
    ) {
        let running = self.projection.session_running(session_id);
        let overlay = self.sessions.get(session_id);
        let approvals = overlay.map_or_else(Vec::new, |state| {
            let mut items: Vec<_> = state.approvals.values().cloned().collect();
            items.sort_by(|a, b| a.request_id.cmp(&b.request_id));
            items
        });
        let questions = overlay.map_or_else(Vec::new, |state| {
            let mut items: Vec<_> = state.questions.values().cloned().collect();
            items.sort_by(|a, b| a.request_id.cmp(&b.request_id));
            items
        });
        (running, approvals, questions)
    }

    pub(crate) fn recent_session_messages(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Vec<serde_json::Value> {
        let items = self.projection.session_items(session_id);
        let start = items.len().saturating_sub(limit);
        items[start..]
            .iter()
            .filter_map(|item| serde_json::to_value(item).ok())
            .collect()
    }

    fn cursor(&self) -> EventCursor {
        EventCursor {
            epoch: self.epoch.clone(),
            sequence: self.latest,
        }
    }

    pub(crate) fn subscribe(
        &mut self,
        after: Option<EventCursor>,
        session_ids: Option<Vec<String>>,
        sender: async_channel::Sender<DaemonMessage>,
    ) -> u64 {
        self.next_subscriber += 1;
        let id = self.next_subscriber;
        let session_filter = session_ids.map(|ids| ids.into_iter().collect::<HashSet<_>>());
        let oldest = self
            .history
            .front()
            .map_or(self.latest.saturating_add(1), |entry| entry.batch.sequence);
        let can_replay = after.as_ref().is_some_and(|cursor| {
            cursor.epoch == self.epoch
                && cursor.sequence <= self.latest
                && cursor.sequence >= oldest.saturating_sub(1)
        });
        let resync_required = after.is_some() && !can_replay;
        let start = if can_replay {
            after.clone().expect("checked replay cursor")
        } else {
            self.cursor()
        };
        let replay = if can_replay {
            let sequence = start.sequence;
            self.history
                .iter()
                .filter(|entry| {
                    entry.batch.sequence > sequence
                        && session_filter.as_ref().is_none_or(|allowed| {
                            entry
                                .batch
                                .session_id
                                .as_deref()
                                .is_none_or(|sid| allowed.contains(sid))
                        })
                })
                .map(|entry| entry.batch.clone())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let mut delivered = sender
            .try_send(DaemonMessage::Subscription {
                cursor: start.clone(),
                resync_required,
                compression: None,
            })
            .is_ok();
        if delivered && !can_replay {
            if let Some(plugin_snapshot) = self.latest_plugin_snapshot.clone() {
                if sender
                    .try_send(DaemonMessage::Batch(ProjectedEventBatch {
                        epoch: start.epoch.clone(),
                        sequence: start.sequence,
                        session_id: None,
                        events: vec![plugin_snapshot],
                    }))
                    .is_err()
                {
                    delivered = false;
                }
            }
            if delivered {
                for payload in self.latest_plugin_runtime.values() {
                    if sender
                        .try_send(DaemonMessage::PluginEvent {
                            payload: payload.clone(),
                        })
                        .is_err()
                    {
                        delivered = false;
                        break;
                    }
                }
            }
            // Hydrate pre-existing active dispatches and pending Needs You items
            // (approvals & questions) so freshly connected or reconnected clients
            // see attention items across sessions without opening each session first.
            if delivered && !self.dispatches.is_empty() {
                let mut dispatch_sids: Vec<String> = self
                    .dispatches
                    .keys()
                    .filter(|sid| {
                        session_filter
                            .as_ref()
                            .is_none_or(|allowed| allowed.contains(*sid))
                    })
                    .cloned()
                    .collect();
                dispatch_sids.sort();
                for sid in dispatch_sids {
                    if let Some(dispatch) = self.dispatches.get(&sid) {
                        if sender
                            .try_send(DaemonMessage::DispatchState(dispatch.to_wire(&sid)))
                            .is_err()
                        {
                            delivered = false;
                            break;
                        }
                    }
                }
            }
            if delivered {
                let mut pending_sids: Vec<String> = self
                    .sessions
                    .iter()
                    .filter(|(sid, overlay)| {
                        (!overlay.approvals.is_empty() || !overlay.questions.is_empty())
                            && session_filter
                                .as_ref()
                                .is_none_or(|allowed| allowed.contains(*sid))
                    })
                    .map(|(sid, _)| sid.clone())
                    .collect();
                pending_sids.sort();
                for sid in pending_sids {
                    let Some(overlay) = self.sessions.get(&sid) else {
                        continue;
                    };
                    let mut events =
                        Vec::with_capacity(overlay.approvals.len() + overlay.questions.len());
                    let mut approvals: Vec<_> = overlay.approvals.values().collect();
                    approvals.sort_by(|a, b| a.request_id.cmp(&b.request_id));
                    for approval in approvals {
                        events.push(Event::ApprovalRequested {
                            session_id: sid.clone(),
                            request_id: approval.request_id.clone(),
                            tool: approval.tool.clone(),
                            detail: approval.detail.clone(),
                            danger_key: approval.danger_key.clone(),
                            requested_write_roots: approval.requested_write_roots.clone(),
                            available_decisions: approval.available_decisions.clone(),
                        });
                    }
                    let mut questions: Vec<_> = overlay.questions.values().collect();
                    questions.sort_by(|a, b| a.request_id.cmp(&b.request_id));
                    for question in questions {
                        events.push(Event::QuestionRequested {
                            session_id: sid.clone(),
                            request_id: question.request_id.clone(),
                            questions: question.questions.clone(),
                        });
                    }
                    if !events.is_empty()
                        && sender
                            .try_send(DaemonMessage::Batch(ProjectedEventBatch {
                                epoch: start.epoch.clone(),
                                sequence: start.sequence,
                                session_id: Some(sid),
                                events,
                            }))
                            .is_err()
                    {
                        delivered = false;
                        break;
                    }
                }
            }
        }
        if delivered {
            for batch in replay {
                if sender.try_send(DaemonMessage::Batch(batch)).is_err() {
                    delivered = false;
                    break;
                }
            }
        }
        if delivered {
            self.subscribers.insert(
                id,
                Subscriber {
                    sender,
                    pending_attach: None,
                    session_filter,
                },
            );
        }
        id
    }

    pub(crate) fn unsubscribe(&mut self, id: u64) {
        self.subscribers.remove(&id);
    }

    fn broadcast_message(&mut self, message: DaemonMessage) {
        self.subscribers
            .retain(|_, subscriber| subscriber.sender.try_send(message.clone()).is_ok());
    }

    fn broadcast_plugin_event(&mut self, payload: String) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload)
            && value.get("kind").and_then(serde_json::Value::as_str) == Some("runtime")
            && let Some(instance) = value.get("instance").and_then(serde_json::Value::as_str)
        {
            self.latest_plugin_runtime
                .insert(instance.to_string(), payload.clone());
        }
        self.broadcast_message(DaemonMessage::PluginEvent { payload });
    }

    pub(crate) fn note_op(&mut self, op: &Op) {
        match op {
            Op::SetPermissions {
                session_id,
                permissions,
            } => {
                if let Some(configuration) = self
                    .sessions
                    .get_mut(session_id)
                    .and_then(|overlay| overlay.configuration.as_mut())
                {
                    configuration.permissions = *permissions;
                }
            }
            Op::SetPlanMode {
                session_id,
                enabled,
            } => {
                if let Some(configuration) = self
                    .sessions
                    .get_mut(session_id)
                    .and_then(|overlay| overlay.configuration.as_mut())
                {
                    configuration.plan_enabled = *enabled;
                }
            }
            Op::SetModel {
                session_id,
                provider_id,
                model_id,
                reasoning_level,
            } => {
                if let Some(configuration) = self
                    .sessions
                    .get_mut(session_id)
                    .and_then(|overlay| overlay.configuration.as_mut())
                {
                    configuration.provider_id = Some(provider_id.clone());
                    configuration.model_id = Some(model_id.clone());
                    configuration.model = model_id.clone();
                    configuration.reasoning_level = reasoning_level.clone();
                }
            }
            Op::SetReasoning {
                session_id,
                reasoning_level,
            } => {
                if let Some(configuration) = self
                    .sessions
                    .get_mut(session_id)
                    .and_then(|overlay| overlay.configuration.as_mut())
                {
                    configuration.reasoning_level = reasoning_level.clone();
                }
            }
            Op::SendMessage { session_id, .. } => {
                self.mark_human_takeover(session_id);
            }
            Op::QuestionReply { request_id, .. } => {
                let target_sid = self
                    .sessions
                    .iter()
                    .find_map(|(sid, overlay)| {
                        overlay
                            .questions
                            .contains_key(request_id)
                            .then(|| sid.clone())
                    });
                if let Some(sid) = target_sid {
                    let is_escalated = self.dispatches.get(&sid).is_some_and(|dispatch| {
                        dispatch.escalated_question_id.as_deref() == Some(request_id.as_str())
                            && !dispatch.awaiting_question_ids.contains(request_id)
                    });
                    if is_escalated {
                        if let Some(dispatch) = self.dispatches.get_mut(&sid) {
                            dispatch.escalated_question_id = None;
                            dispatch.escalated_reason = None;
                            let wire = dispatch.to_wire(&sid);
                            self.broadcast_message(DaemonMessage::DispatchState(wire));
                        }
                    } else {
                        self.mark_human_takeover(&sid);
                    }
                }
            }
            Op::DeleteSession { session_id } => {
                self.projection.remove_session(session_id);
                self.sessions.remove(session_id);
                self.dispatches.remove(session_id);
                self.loading_sessions.remove(session_id);
                for subscriber in self.subscribers.values_mut() {
                    if subscriber.pending_attach.as_deref() == Some(session_id.as_str()) {
                        subscriber.pending_attach = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn snapshot(&self, session_id: &str) -> SessionStateSnapshot {
        let overlay = self.sessions.get(session_id);
        SessionStateSnapshot {
            session_id: session_id.to_string(),
            configuration: overlay.and_then(|state| state.configuration.clone()),
            items: self.projection.session_items(session_id),
            turns: overlay.map_or_else(Vec::new, |state| state.turns.clone()),
            pending_queue: overlay.map_or_else(Vec::new, |state| state.pending_queue.clone()),
            steer_queue: overlay.map_or_else(Vec::new, |state| state.steer_queue.clone()),
            pending_approvals: overlay.map_or_else(Vec::new, |state| {
                let mut approvals = state.approvals.values().cloned().collect::<Vec<_>>();
                approvals.sort_by(|left, right| left.request_id.cmp(&right.request_id));
                approvals
            }),
            pending_questions: overlay.map_or_else(Vec::new, |state| {
                let mut questions = state.questions.values().cloned().collect::<Vec<_>>();
                questions.sort_by(|left, right| left.request_id.cmp(&right.request_id));
                questions
            }),
            dispatch_state: self.dispatch_session_state(session_id),
            todos: overlay.map_or_else(Vec::new, |state| state.todos.clone()),
            tasks: overlay.map_or_else(Vec::new, |state| state.tasks.clone()),
            session_notifications: overlay
                .map_or_else(Vec::new, |state| state.session_notifications.clone()),
            context_usage: overlay.and_then(|state| state.context_usage.clone()),
            context_breakdown: overlay.and_then(|state| state.context_breakdown.clone()),
            running: self.projection.session_running(session_id),
            cursor: self.cursor(),
        }
    }

    pub(crate) fn begin_attach(&mut self, subscriber_id: u64, session_id: &str) -> bool {
        if let Some(subscriber) = self.subscribers.get_mut(&subscriber_id)
            && let Some(allowed) = subscriber.session_filter.as_mut()
        {
            allowed.insert(session_id.to_string());
        }
        if self
            .sessions
            .get(session_id)
            .is_some_and(|session| session.ready)
        {
            let snapshot = self.snapshot(session_id);
            let mut keep = true;
            if let Some(subscriber) = self.subscribers.get_mut(&subscriber_id) {
                subscriber.pending_attach = None;
                keep = subscriber
                    .sender
                    .try_send(DaemonMessage::Snapshot(snapshot))
                    .is_ok();
            }
            if !keep {
                self.subscribers.remove(&subscriber_id);
            }
            return false;
        }
        if let Some(subscriber) = self.subscribers.get_mut(&subscriber_id) {
            subscriber.pending_attach = Some(session_id.to_string());
        }
        self.loading_sessions.insert(session_id.to_string())
    }

    fn apply_session_event(&mut self, event: &Event, replaying_snapshot: bool) {
        let Some(session_id) = event.session_id() else {
            return;
        };
        if matches!(event, Event::SessionUnloaded { .. }) {
            self.sessions.remove(session_id);
            self.loading_sessions.remove(session_id);
            return;
        }
        if let Event::SessionConfigured {
            cwd,
            model,
            provider_name,
            provider_id,
            model_id,
            reasoning_level,
            permissions,
            plan_enabled,
            bot_id,
            global,
            remote_device_id,
            channel_id,
            ..
        } = event
        {
            let loading = !replaying_snapshot && self.loading_sessions.contains(session_id);
            let ready = !replaying_snapshot && !loading;
            let configuration = pig_protocol::SessionConfigurationSnapshot {
                cwd: cwd.clone(),
                model: model.clone(),
                provider_name: provider_name.clone(),
                provider_id: provider_id.clone(),
                model_id: model_id.clone(),
                reasoning_level: reasoning_level.clone(),
                permissions: *permissions,
                plan_enabled: *plan_enabled,
                bot_id: bot_id.clone(),
                global: *global,
                remote_device_id: remote_device_id.clone(),
                channel_id: channel_id.clone(),
            };
            let overlay = self.sessions.entry(session_id.to_string()).or_default();
            if !loading && overlay.ready {
                // Warm reconfiguration (e.g. model/workspace change on an already-ready session):
                // update configuration without discarding live turns/usage/todos.
                overlay.configuration = Some(configuration);
                return;
            }
            // Core emits QueueChanged and SteerChanged right before SessionConfigured
            // when loading a persisted session from disk; preserve them while loading.
            let (pending_queue, steer_queue) = if loading {
                (
                    std::mem::take(&mut overlay.pending_queue),
                    std::mem::take(&mut overlay.steer_queue),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            *overlay = SessionOverlay {
                ready,
                configuration: Some(configuration),
                pending_queue,
                steer_queue,
                ..SessionOverlay::default()
            };
            return;
        }
        let overlay = self.sessions.entry(session_id.to_string()).or_default();
        overlay.apply(event);
        match event {
            Event::ApprovalRequested { request_id, .. } => {
                if let Some(provenance) = self.dispatches.get(session_id).map(|d| d.provenance.clone())
                    && let Some(approval) = self
                        .sessions
                        .get_mut(session_id)
                        .and_then(|o| o.approvals.get_mut(request_id))
                {
                    approval.dispatch_provenance = Some(provenance);
                }
            }
            Event::QuestionRequested { request_id, .. } => {
                let route_to_bot =
                    !replaying_snapshot && self.should_route_question_to_dispatcher(session_id);
                let provenance = self.dispatches.get(session_id).map(|d| d.provenance.clone());
                if let Some(question) = self
                    .sessions
                    .get_mut(session_id)
                    .and_then(|o| o.questions.get_mut(request_id))
                {
                    question.dispatch_provenance = provenance;
                    question.awaiting_dispatcher = route_to_bot;
                }
                if route_to_bot {
                    let wire = self.dispatches.get_mut(session_id).map(|dispatch| {
                        dispatch.awaiting_question_ids.insert(request_id.clone());
                        dispatch.escalated_question_id = None;
                        dispatch.escalated_reason = None;
                        dispatch.to_wire(session_id)
                    });
                    if let Some(wire) = wire {
                        self.broadcast_message(DaemonMessage::DispatchState(wire));
                    }
                }
            }
            Event::QuestionResolved { request_id, .. } => {
                let wire = self.dispatches.get_mut(session_id).and_then(|dispatch| {
                    let removed = dispatch.awaiting_question_ids.remove(request_id);
                    let cleared_esc = dispatch.escalated_question_id.as_deref()
                        == Some(request_id.as_str());
                    if cleared_esc {
                        dispatch.escalated_question_id = None;
                        dispatch.escalated_reason = None;
                    }
                    (removed || cleared_esc).then(|| dispatch.to_wire(session_id))
                });
                if let Some(wire) = wire {
                    self.broadcast_message(DaemonMessage::DispatchState(wire));
                }
            }
            _ => {}
        }
        if !replaying_snapshot && matches!(event, Event::SessionReplayComplete { .. }) {
            if let Some(overlay) = self.sessions.get_mut(session_id) {
                overlay.ready = true;
            }
            self.loading_sessions.remove(session_id);
        }
    }

    fn publish_envelope(&mut self, envelope: &EventEnvelope) -> Option<ProjectionResync> {
        if envelope.epoch == self.epoch && envelope.sequence <= self.latest {
            return None;
        }
        let projected = self.projection.project(envelope);
        if let Some(resync) = projected.resync {
            return Some(resync);
        }
        self.publish_projected(envelope, projected);
        None
    }

    fn publish_projected(&mut self, envelope: &EventEnvelope, projected: Projected) {
        if let Event::WorkspaceList { workspaces } = &envelope.event {
            self.workspaces = workspaces
                .iter()
                .filter(|workspace| !workspace.hidden)
                .map(|workspace| workspace.path.display().to_string())
                .collect();
        }
        if matches!(&envelope.event, Event::PluginSnapshot { .. }) {
            self.latest_plugin_snapshot = Some(envelope.event.clone());
        }
        self.apply_session_event(&envelope.event, false);
        self.epoch = envelope.epoch.clone();
        self.latest = envelope.sequence;
        let mut events = projected.events;
        if projected.pass {
            events.push(envelope.event.clone());
        }
        let batch = ProjectedEventBatch {
            epoch: envelope.epoch.clone(),
            sequence: envelope.sequence,
            session_id: envelope.session_id.clone(),
            events,
        };
        let bytes = estimate_batch_bytes(&batch);
        self.history_bytes = self.history_bytes.saturating_add(bytes);
        self.history.push_back(HistoryEntry {
            batch: batch.clone(),
            bytes,
        });
        while self.history.len() > DAEMON_HISTORY
            || (self.history.len() > 1 && self.history_bytes > self.max_history_bytes)
        {
            if let Some(evicted) = self.history.pop_front() {
                self.history_bytes = self.history_bytes.saturating_sub(evicted.bytes);
            }
        }
        let replay_complete = matches!(envelope.event, Event::SessionReplayComplete { .. });
        let completed_snapshot = replay_complete
            .then(|| envelope.session_id.as_ref().map(|id| self.snapshot(id)))
            .flatten();
        let is_error = matches!(envelope.event, Event::Error { .. });
        if is_error && let Some(error_session) = envelope.session_id.as_deref() {
            self.loading_sessions.remove(error_session);
        }
        self.subscribers.retain(|_, subscriber| {
            let attaching = subscriber.pending_attach.as_deref();
            let message = if attaching.is_some()
                && attaching == envelope.session_id.as_deref()
                && replay_complete
            {
                subscriber.pending_attach = None;
                completed_snapshot.clone().map(DaemonMessage::Snapshot)
            } else if attaching.is_some()
                && attaching == envelope.session_id.as_deref()
                && is_error
            {
                subscriber.pending_attach = None;
                Some(DaemonMessage::Batch(batch.clone()))
            } else if attaching.is_some() && attaching == envelope.session_id.as_deref() {
                None
            } else if !subscriber.accepts_session(envelope.session_id.as_deref()) {
                None
            } else {
                Some(DaemonMessage::Batch(batch.clone()))
            };
            if let Some(message) = message {
                subscriber.sender.try_send(message).is_ok()
            } else {
                true
            }
        });
    }

    fn reset_with_snapshot(&mut self, snapshot: pig_core::JournalSnapshot) -> Result<(), String> {
        self.projection.reset_with_snapshot(&snapshot)?;
        self.epoch = snapshot.epoch;
        self.latest = snapshot.cursor;
        self.history.clear();
        self.history_bytes = 0;
        self.sessions.clear();
        self.loading_sessions.clear();
        for envelope in &snapshot.events {
            self.apply_session_event(&envelope.event, true);
        }
        let cursor = self.cursor();
        self.subscribers.retain(|_, subscriber| {
            subscriber.pending_attach = None;
            subscriber
                .sender
                .try_send(DaemonMessage::Subscription {
                    cursor: cursor.clone(),
                    resync_required: true,
                    compression: None,
                })
                .is_ok()
        });
        Ok(())
    }
}

struct EndpointGuard(PathBuf);

impl Drop for EndpointGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn daemon_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("daemon")
}

fn endpoint_path(data_dir: &Path) -> PathBuf {
    daemon_directory(data_dir).join("endpoint.json")
}

#[cfg(windows)]
pub(crate) fn restrict_windows_permissions(path: &Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt as _;

    use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR};

    unsafe fn apply(path: &Path) -> Result<(), String> {
        let mut token = HANDLE::default();
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .map_err(|error| error.to_string())?;
        }
        let mut required = 0_u32;
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut required) };
        if required == 0 {
            unsafe {
                let _ = CloseHandle(token);
            }
            return Err("GetTokenInformation returned zero length".to_string());
        }
        let mut buffer = vec![0_u8; required as usize];
        let info_result = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                required,
                &mut required,
            )
            .map_err(|error| error.to_string())
        };
        unsafe {
            let _ = CloseHandle(token);
        }
        info_result?;
        let user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
        let mut sid_pwstr = PWSTR::null();
        unsafe {
            ConvertSidToStringSidW(user.User.Sid, &mut sid_pwstr)
                .map_err(|error| error.to_string())?;
        }
        let sid_string = unsafe { sid_pwstr.to_string() }.map_err(|error| error.to_string());
        unsafe {
            let _ = LocalFree(HLOCAL(sid_pwstr.0.cast()));
        }
        let sid_string = sid_string?;

        // Protected DACL granting full access only to the current user and LocalSystem.
        let sddl = format!("D:P(A;OICI;FA;;;{sid_string})(A;OICI;FA;;;SY)");
        let sddl_wide: Vec<u16> = OsStr::new(&sddl).encode_wide().chain(Some(0)).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl_wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(|error| error.to_string())?;
        }

        let mut dacl_present = BOOL(0);
        let mut dacl_defaulted = BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let result = unsafe {
            GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
                .map_err(|error| error.to_string())
                .and_then(|()| {
                    if !dacl_present.as_bool() || dacl.is_null() {
                        return Err("security descriptor did not contain a DACL".to_string());
                    }
                    let path_wide: Vec<u16> =
                        path.as_os_str().encode_wide().chain(Some(0)).collect();
                    let status = SetNamedSecurityInfoW(
                        PCWSTR(path_wide.as_ptr()),
                        SE_FILE_OBJECT,
                        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                        None,
                        None,
                        Some(dacl),
                        None,
                    );
                    if status.0 != 0 {
                        return Err(format!("SetNamedSecurityInfoW failed: {}", status.0));
                    }
                    Ok(())
                })
        };
        unsafe {
            let _ = LocalFree(HLOCAL(sd.0));
        }
        result
    }

    if let Err(error) = unsafe { apply(path) } {
        tracing::warn!(%error, path = %path.display(), "failed to restrict Windows ACL for daemon path");
    }
}

fn write_endpoint(data_dir: &Path, endpoint: &DaemonEndpoint) -> Result<EndpointGuard, String> {
    let directory = daemon_directory(data_dir);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
    }
    #[cfg(windows)]
    restrict_windows_permissions(&directory);
    let path = endpoint_path(data_dir);
    let temporary = directory.join(format!("endpoint-{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let encoded = serde_json::to_vec(endpoint).map_err(|error| error.to_string())?;
    file.write_all(&encoded)
        .map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    drop(file);
    std::fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    restrict_windows_permissions(&path);
    Ok(EndpointGuard(path))
}

fn acquire_instance_lock(data_dir: &Path) -> Result<std::fs::File, String> {
    let directory = daemon_directory(data_dir);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(directory.join("daemon.lock"))
        .map_err(|error| error.to_string())?;
    file.try_lock_exclusive()
        .map_err(|_| "another pig-daemon already owns this data directory".to_string())?;
    Ok(file)
}

pub(crate) fn random_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(stream) = terminate.as_mut() {
                    stream.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub async fn serve(config: DaemonConfig) -> Result<(), String> {
    serve_with_ready(config, None).await
}

pub async fn serve_with_ready(
    config: DaemonConfig,
    ready: Option<tokio::sync::oneshot::Sender<DaemonEndpoint>>,
) -> Result<(), String> {
    let _instance_lock = acquire_instance_lock(&config.data_dir)?;
    let credentials = if config.selftest || std::env::var_os("PIG_SELFTEST").is_some() {
        Arc::new(pig_core::credentials::CredentialManager::mock())
    } else {
        Arc::new(pig_core::credentials::CredentialManager::system(
            &config.data_dir,
        ))
    };
    let agent = Arc::new(pig_core::spawn_agent_with_data_dir_and_credentials(
        config.config_path.clone(),
        config.cwd.clone(),
        config.data_dir.clone(),
        credentials,
    ));
    agent.events.close();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let endpoint = DaemonEndpoint {
        protocol: DAEMON_PROTOCOL_VERSION,
        address: listener.local_addr().map_err(|error| error.to_string())?,
        token: random_token(),
        pid: std::process::id(),
    };
    let _endpoint_guard = write_endpoint(&config.data_dir, &endpoint)?;
    if let Some(ready) = ready {
        let _ = ready.send(endpoint.clone());
    }
    let state = Arc::new(Mutex::new(SharedState::new(
        agent.journal.epoch().to_string(),
    )));
    let plugins = pig_plugin_host::PluginSystemManager::new(
        config.data_dir.clone(),
        agent.ops.clone(),
        config.cwd.clone(),
    );
    let _ = agent.ops.try_send(Op::SyncPlugins {
        packages: pig_plugin_host::installed_sources(&config.data_dir),
    });
    let plugin_events = plugins.events();
    let plugin_broadcast_state = state.clone();
    tokio::spawn(async move {
        while let Ok(payload) = plugin_events.recv().await {
            plugin_broadcast_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .broadcast_plugin_event(payload);
        }
    });
    let broadcast_state = state.clone();
    let broadcast: Arc<dyn Fn(DaemonMessage) + Send + Sync> = Arc::new(move |message| {
        broadcast_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .broadcast_message(message);
    });
    let selftest_mode = config.selftest || std::env::var_os("PIG_SELFTEST").is_some();
    let relay = crate::relay::RelayManager::new(
        config.data_dir.clone(),
        !selftest_mode,
        state.clone(),
        agent.clone(),
    );
    let lan = crate::lan::LanManager::new(agent.clone(), state.clone());
    let routines = crate::routines::RoutineManager::new(config.data_dir.clone(), agent.ops.clone())
        .with_broadcast(broadcast.clone());
    let team = crate::team::TeamManager::new(config.data_dir.clone(), agent.ops.clone())
        .with_broadcast(broadcast.clone());
    let remote_devices =
        crate::remote_devices::RemoteDeviceManager::new(config.data_dir.clone(), selftest_mode);
    let _ = agent.set_environment_resolver(Arc::new(remote_devices.clone()));
    let control_plane = crate::control_plane::ControlPlaneService::new(
        config.data_dir.clone(),
        agent.ops.clone(),
        relay.clone(),
        remote_devices.clone(),
        team.clone(),
        state.clone(),
    );
    let _ = agent.set_control_plane(Arc::new(control_plane.clone()));
    let rpc_ctx = crate::rpc::RpcContext {
        data_dir: config.data_dir.clone(),
        cwd: config.cwd.clone(),
        selftest: selftest_mode,
        agent_ops: agent.ops.clone(),
        plugins: plugins.clone(),
        terminals: crate::terminal::TerminalManager::default(),
        process_sampler: Arc::new(crate::process_sample::ProcessSampler::new()),
        search_backfill_checked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        relay: relay.clone(),
        lan: lan.clone(),
        remote_devices: remote_devices.clone(),
        routines: routines.clone(),
        control_plane: control_plane.clone(),
        team: team.clone(),
        broadcast,
    };
    relay.start(rpc_ctx.clone());
    routines.start();
    team.start();
    let _ = agent.ops.try_send(Op::ListWorkspaces);
    tokio::spawn(run_core(
        agent.clone(),
        state.clone(),
        plugins,
        routines,
        control_plane,
        team,
    ));
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        let accepted = tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, _) = accepted.map_err(|error| error.to_string())?;
        let agent = agent.clone();
        let state = state.clone();
        let token = endpoint.token.clone();
        let rpc_ctx = rpc_ctx.clone();
        tokio::spawn(async move {
            if let Err(error) = handle_connection(stream, agent, state, token, rpc_ctx).await {
                tracing::debug!(%error, "daemon client disconnected");
            }
        });
    }
    let _ = agent.ops.try_send(Op::Shutdown);
    Ok(())
}

async fn run_core(
    agent: Arc<AgentHandle>,
    state: Arc<Mutex<SharedState>>,
    plugins: pig_plugin_host::PluginSystemManager,
    routines: crate::routines::RoutineManager,
    control_plane: crate::control_plane::ControlPlaneService,
    team: crate::team::TeamManager,
) {
    let journal = agent.journal.clone();
    while let Ok(envelope) = journal.recv().await {
        plugins.handle_core_event(&envelope.event);
        routines.handle_core_event(&envelope.event);
        control_plane.handle_core_event(&envelope.event);
        team.handle_core_event(&envelope.event);
        let resync = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .publish_envelope(&envelope);
        let Some(resync) = resync else {
            continue;
        };
        match journal.replay_or_snapshot(&envelope.epoch, resync.cursor) {
            Ok(missed) => {
                for envelope in missed {
                    let resync = state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .publish_envelope(&envelope);
                    if resync.is_some() {
                        tracing::warn!("journal replay did not restore daemon projection order");
                        break;
                    }
                }
            }
            Err(snapshot) => {
                let session_id = resync.session_id.clone();
                let result = {
                    let mut guard = state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let result = guard.reset_with_snapshot(snapshot);
                    if result.is_ok()
                        && let Some(session_id) = &session_id
                    {
                        guard.loading_sessions.insert(session_id.clone());
                    }
                    result
                };
                if let Err(error) = result {
                    tracing::warn!(%error, "failed to reset daemon projection");
                    continue;
                }
                if let Some(session_id) = session_id {
                    let _ = agent.ops.try_send(Op::OpenSession { session_id });
                }
            }
        }
    }
}

const MAX_WEBHOOK_HEADER_BYTES: usize = 16 * 1024;
const MAX_WEBHOOK_BODY_BYTES: usize = 256 * 1024;

async fn write_http_json_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &serde_json::Value,
) -> Result<(), String> {
    let payload = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {payload}",
        payload.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    let _ = stream.flush().await;
    Ok(())
}

async fn handle_routine_webhook_http(
    mut stream: TcpStream,
    rpc_ctx: crate::rpc::RpcContext,
) -> Result<(), String> {
    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            stream.read(&mut chunk),
        )
        .await
        .map_err(|_| "timed out reading webhook HTTP request".to_string())?
        .map_err(|error| error.to_string())?;
        if n == 0 {
            return Ok(());
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if raw.len() > MAX_WEBHOOK_HEADER_BYTES {
            return write_http_json_response(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                &serde_json::json!({ "error": "request headers too large" }),
            )
            .await;
        }
    };

    let header_text = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method != "POST" {
        return write_http_json_response(
            &mut stream,
            405,
            "Method Not Allowed",
            &serde_json::json!({ "error": "only POST is supported" }),
        )
        .await;
    }

    let path_only = target.split('?').next().unwrap_or(target);
    let Some(raw_routine_id) = path_only.strip_prefix("/webhooks/routines/") else {
        return write_http_json_response(
            &mut stream,
            404,
            "Not Found",
            &serde_json::json!({ "error": "unknown webhook path" }),
        )
        .await;
    };
    let routine_id = raw_routine_id.trim_matches('/').to_string();
    if routine_id.is_empty() || routine_id.contains('/') {
        return write_http_json_response(
            &mut stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "invalid routine_id in path" }),
        )
        .await;
    }

    let mut content_length: usize = 0;
    let mut bearer_token: Option<String> = None;
    let mut header_token: Option<String> = None;
    let mut delivery_id: Option<String> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name_lower = name.trim().to_ascii_lowercase();
            let val = value.trim();
            match name_lower.as_str() {
                "content-length" => {
                    content_length = val.parse::<usize>().unwrap_or(0);
                }
                "authorization" => {
                    if let Some(tok) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer ")) {
                        bearer_token = Some(tok.trim().to_string());
                    }
                }
                "x-routine-token" => {
                    header_token = Some(val.to_string());
                }
                "x-delivery-id" | "x-github-delivery" => {
                    if !val.is_empty() {
                        delivery_id = Some(val.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    if content_length > MAX_WEBHOOK_BODY_BYTES {
        return write_http_json_response(
            &mut stream,
            413,
            "Payload Too Large",
            &serde_json::json!({ "error": "webhook payload exceeds 256 KiB limit" }),
        )
        .await;
    }

    let mut body_bytes = raw[header_end..].to_vec();
    while body_bytes.len() < content_length {
        let remaining = content_length - body_bytes.len();
        let to_read = remaining.min(chunk.len());
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            stream.read(&mut chunk[..to_read]),
        )
        .await
        .map_err(|_| "timed out reading webhook HTTP body".to_string())?
        .map_err(|error| error.to_string())?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    body_bytes.truncate(content_length);

    let Some(token) = header_token.or(bearer_token).filter(|t| !t.is_empty()) else {
        return write_http_json_response(
            &mut stream,
            401,
            "Unauthorized",
            &serde_json::json!({ "error": "missing Authorization Bearer token or X-Routine-Token header" }),
        )
        .await;
    };

    let delivery_id = delivery_id.unwrap_or_else(|| format!("http_{}", uuid::Uuid::new_v4().simple()));
    let payload = if body_bytes.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(&body_bytes).to_string())
    };

    match rpc_ctx
        .routines
        .trigger_webhook(routine_id, token, delivery_id, payload)
        .await
    {
        Ok(result) => {
            let body = serde_json::to_value(&result).unwrap_or_else(|_| serde_json::json!({}));
            write_http_json_response(&mut stream, 200, "OK", &body).await
        }
        Err(error) => {
            let (status, reason) = if error.contains("invalid webhook token") {
                (401, "Unauthorized")
            } else if error.contains("not found") {
                (404, "Not Found")
            } else if error.contains("already running") {
                (409, "Conflict")
            } else {
                (400, "Bad Request")
            };
            write_http_json_response(
                &mut stream,
                status,
                reason,
                &serde_json::json!({ "error": error }),
            )
            .await
        }
    }
}

async fn handle_connection(
    stream: TcpStream,
    agent: Arc<AgentHandle>,
    state: Arc<Mutex<SharedState>>,
    token: String,
    rpc_ctx: crate::rpc::RpcContext,
) -> Result<(), String> {
    // Peek incoming request line so local scripts / curl can trigger webhook routines
    // via plain HTTP `POST /webhooks/routines/{routine_id}` on the same localhost port.
    let mut peek_buf = [0u8; 32];
    if let Ok(Ok(n)) = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.peek(&mut peek_buf),
    )
    .await
    {
        if peek_buf[..n].starts_with(b"POST /webhooks/routines/") {
            return handle_routine_webhook_http(stream, rpc_ctx).await;
        }
    }

    handle_authenticated_ws_connection(stream, agent, state, token, rpc_ctx).await
}

pub(crate) async fn handle_authenticated_ws_connection(
    stream: TcpStream,
    agent: Arc<AgentHandle>,
    state: Arc<Mutex<SharedState>>,
    token: String,
    rpc_ctx: crate::rpc::RpcContext,
) -> Result<(), String> {
    let expected = format!("Bearer {token}");
    let mut negotiated_compression = pig_protocol::WireCompression::None;
    let mut websocket = tokio_tungstenite::accept_hdr_async(
        stream,
        |request: &Request, mut response: Response| {
            let authorized = request
                .headers()
                .get(AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                == Some(expected.as_str());
            if authorized {
                negotiated_compression = pig_protocol::negotiate_compression(
                    request
                        .headers()
                        .get(pig_protocol::WS_COMPRESSION_HEADER)
                        .and_then(|value| value.to_str().ok()),
                    request.uri().query(),
                );
                if let Some(token) = negotiated_compression.as_token() {
                    response.headers_mut().insert(
                        pig_protocol::WS_COMPRESSION_HEADER,
                        tokio_tungstenite::tungstenite::http::HeaderValue::from_static(token),
                    );
                }
                Ok(response)
            } else {
                let mut response = ErrorResponse::new(Some("unauthorized".to_string()));
                *response.status_mut() = StatusCode::UNAUTHORIZED;
                Err(response)
            }
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    let subscribe_request = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let frame = websocket
                .next()
                .await
                .ok_or("daemon connection closed before subscription")?
                .map_err(|error| error.to_string())?;
            match frame {
                Message::Ping(payload) => {
                    websocket
                        .send(Message::Pong(payload))
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Message::Pong(_) => continue,
                other => return parse_request(other),
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for daemon subscription".to_string())??;
    let DaemonRequest::Subscribe { after, session_ids } = subscribe_request else {
        return Err("daemon subscription must be the first request".to_string());
    };
    let (mut writer, mut reader) = websocket.split();
    let (outgoing, receiver) = async_channel::bounded::<DaemonMessage>(SUBSCRIBER_CHANNEL_CAPACITY);
    let rpc_sender = outgoing.clone();
    let (pong_tx, pong_rx) = async_channel::bounded::<Vec<u8>>(PONG_CHANNEL_CAPACITY);
    let subscriber_id = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .subscribe(after, session_ids, outgoing);
    let mut write_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                pong = pong_rx.recv() => {
                    if let Ok(payload) = pong {
                        writer
                            .send(Message::Pong(payload.into()))
                            .await
                            .map_err(|error| error.to_string())?;
                    }
                }
                message = receiver.recv() => {
                    let Ok(mut message) = message else {
                        break;
                    };
                    if let DaemonMessage::Subscription {
                        compression: ref mut compression_field,
                        ..
                    } = message
                    {
                        *compression_field = negotiated_compression.as_token().map(str::to_string);
                    }
                    let encoded = pig_protocol::encode_json_frame(&message, negotiated_compression)?;
                    let ws_msg = match encoded {
                        pig_protocol::EncodedWireFrame::Text(text) => Message::text(text),
                        pig_protocol::EncodedWireFrame::Binary(bytes) => Message::binary(bytes),
                    };
                    writer
                        .send(ws_msg)
                        .await
                        .map_err(|error| error.to_string())?;
                }
            }
        }
        Ok::<(), String>(())
    });
    let result = loop {
        tokio::select! {
            biased;
            written = &mut write_task => {
                match written {
                    Ok(Ok(())) => break Ok(()),
                    Ok(Err(error)) => break Err(error),
                    Err(error) => break Err(error.to_string()),
                }
            }
            frame = reader.next() => {
                let Some(message) = frame else {
                    break Ok(());
                };
                let message = match message {
                    Ok(message) => message,
                    Err(error) => break Err(error.to_string()),
                };
                match message {
                    Message::Ping(payload) => {
                        let _ = pong_tx.try_send(payload.to_vec());
                        continue;
                    }
                    Message::Pong(_) => continue,
                    Message::Close(_) => break Ok(()),
                    other => {
                        let request = match parse_request(other) {
                            Ok(request) => request,
                            Err(error) => break Err(error),
                        };
                        if let Err(error) = dispatch_client_request(
                            request,
                            subscriber_id,
                            &rpc_sender,
                            &agent,
                            &state,
                            &rpc_ctx,
                        )
                        .await
                        {
                            break Err(error);
                        }
                    }
                }
            }
        }
    };
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .unsubscribe(subscriber_id);
    write_task.abort();
    result
}

pub(crate) async fn dispatch_client_request(
    request: DaemonRequest,
    subscriber_id: u64,
    rpc_sender: &async_channel::Sender<DaemonMessage>,
    agent: &Arc<AgentHandle>,
    state: &Arc<Mutex<SharedState>>,
    rpc_ctx: &crate::rpc::RpcContext,
) -> Result<(), String> {
    match request {
        DaemonRequest::Subscribe { .. } => Ok(()),
        DaemonRequest::Rpc { id, method, params } => {
            if matches!(method.as_str(), "terminal.write" | "terminal.resize") {
                let message = match crate::rpc::handle_rpc(rpc_ctx.clone(), &method, params).await {
                    Ok(result) => DaemonMessage::RpcResult {
                        id,
                        result: Some(result),
                        error: None,
                    },
                    Err(error) => DaemonMessage::RpcResult {
                        id,
                        result: None,
                        error: Some(error),
                    },
                };
                let _ = rpc_sender.send(message).await;
                return Ok(());
            }
            let rpc_ctx = rpc_ctx.clone();
            let rpc_sender = rpc_sender.clone();
            tokio::spawn(async move {
                let message = match crate::rpc::handle_rpc(rpc_ctx, &method, params).await {
                    Ok(result) => DaemonMessage::RpcResult {
                        id,
                        result: Some(result),
                        error: None,
                    },
                    Err(error) => DaemonMessage::RpcResult {
                        id,
                        result: None,
                        error: Some(error),
                    },
                };
                let _ = rpc_sender.send(message).await;
            });
            Ok(())
        }
        DaemonRequest::Op { mut op } => {
            normalize_default_cwd(&mut op, &rpc_ctx.cwd);
            if matches!(op, Op::Shutdown) {
                let _ = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .subscribers
                    .get(&subscriber_id)
                    .map(|subscriber| {
                        subscriber.sender.try_send(DaemonMessage::Error {
                            detail: "daemon shutdown is not tied to a client".to_string(),
                        })
                    });
                return Ok(());
            }
            let should_forward = if let Op::OpenSession { session_id } = &op {
                state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .begin_attach(subscriber_id, session_id)
            } else {
                state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .note_op(&op);
                true
            };
            if should_forward {
                agent.ops.send(op).await.map_err(|error| error.to_string())?;
            }
            Ok(())
        }
    }
}

fn is_placeholder_cwd(path: &Path) -> bool {
    path.as_os_str().is_empty() || path == Path::new(".")
}

fn normalize_default_cwd(op: &mut Op, default_cwd: &Path) {
    match op {
        Op::NewSession {
            cwd,
            bot_id,
            global,
            remote_device_id,
            ..
        } => {
            // Bot sessions with empty cwd intentionally resolve to the Bot's
            // private workspace (`{data_dir}/workspaces/bots/{bot_id}`) inside
            // `pig-core`, never the daemon's own startup directory.
            if !*global
                && bot_id.as_deref().is_none_or(|id| id.trim().is_empty())
                && remote_device_id.is_none()
                && is_placeholder_cwd(cwd)
            {
                *cwd = default_cwd.to_path_buf();
            }
        }
        Op::GitStatus {
            cwd,
            remote_device_id,
        }
        | Op::GitDiff {
            cwd,
            remote_device_id,
            ..
        } => {
            if remote_device_id.is_none() && is_placeholder_cwd(cwd) {
                *cwd = default_cwd.to_path_buf();
            }
        }
        Op::SearchFiles {
            cwd: Some(cwd),
            remote_device_id,
            ..
        } => {
            if remote_device_id.is_none() && is_placeholder_cwd(Path::new(cwd.trim())) {
                *cwd = default_cwd.display().to_string();
            }
        }
        _ => {}
    }
}

fn parse_request(message: Message) -> Result<DaemonRequest, String> {
    match message {
        Message::Text(text) => pig_protocol::decode_text_json(&text),
        Message::Binary(bytes) => pig_protocol::decode_binary_json(&bytes),
        Message::Close(_) => Err("daemon client closed".to_string()),
        _ => Err("expected a JSON daemon request".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(sequence: u64, event: Event) -> EventEnvelope {
        EventEnvelope {
            epoch: "test-epoch".to_string(),
            sequence,
            session_id: event.session_id().map(str::to_string),
            agent_id: None,
            run_id: None,
            event,
        }
    }

    fn configured(session_id: &str) -> Event {
        Event::SessionConfigured {
            session_id: session_id.to_string(),
            cwd: PathBuf::from("/workspace"),
            model: "model".to_string(),
            provider_name: "provider".to_string(),
            provider_id: Some("provider".to_string()),
            model_id: Some("model".to_string()),
            reasoning_level: None,
            permissions: pig_protocol::PermissionSettings::default(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
        }
    }

    fn user(session_id: &str, text: &str) -> Event {
        Event::UserMessage {
            session_id: session_id.to_string(),
            text: text.to_string(),
            files: Vec::new(),
            skills: Vec::new(),
            image_nums: Vec::new(),
            sent_at_ms: 1,
        }
    }

    #[test]
    fn first_attach_switches_from_replay_to_one_atomic_snapshot() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (sender, receiver) = async_channel::bounded(64);
        let subscriber = state.subscribe(None, None, sender);
        assert!(matches!(
            receiver.try_recv(),
            Ok(DaemonMessage::Subscription { .. })
        ));
        assert!(state.begin_attach(subscriber, "s1"));
        for envelope in [
            envelope(1, configured("s1")),
            envelope(2, user("s1", "hello")),
            envelope(
                3,
                Event::ApprovalRequested {
                    session_id: "s1".to_string(),
                    request_id: "approval-1".to_string(),
                    tool: "ExecCommand".to_string(),
                    detail: "command".to_string(),
                    danger_key: None,
                    requested_write_roots: Vec::new(),
                    available_decisions: Vec::new(),
                },
            ),
            envelope(
                4,
                Event::TodoListChanged {
                    session_id: "s1".to_string(),
                    items: vec![TodoItem {
                        content: "ship fix".to_string(),
                        status: pig_protocol::TodoStatus::InProgress,
                    }],
                },
            ),
            envelope(
                5,
                Event::ContextUsage {
                    session_id: "s1".to_string(),
                    used: 1200,
                    total: 128000,
                    cache_read_total: 400,
                    input_total: 800,
                    output_total: 250,
                    steps_total: 2,
                    decode_ms_total: 500,
                    recent_output: 250,
                    recent_decode_ms: 500,
                    recent_ttft_ms: 180,
                },
            ),
            envelope(
                6,
                Event::PlanModeChanged {
                    session_id: "s1".to_string(),
                    enabled: true,
                    deferred: false,
                },
            ),
            envelope(
                7,
                Event::SessionReplayComplete {
                    session_id: "s1".to_string(),
                },
            ),
        ] {
            assert!(state.publish_envelope(&envelope).is_none());
        }
        let Ok(DaemonMessage::Snapshot(snapshot)) = receiver.try_recv() else {
            panic!("attaching client must receive a snapshot, not replay batches");
        };
        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.pending_approvals.len(), 1);
        assert_eq!(snapshot.todos.len(), 1);
        assert_eq!(snapshot.context_usage.as_ref().map(|u| u.used), Some(1200));
        assert_eq!(
            snapshot.configuration.as_ref().map(|c| c.plan_enabled),
            Some(true)
        );
        assert_eq!(snapshot.cursor.sequence, 7);
        assert!(receiver.try_recv().is_err());

        let (second_sender, second_receiver) = async_channel::bounded(64);
        let second = state.subscribe(None, None, second_sender);
        assert!(!state.begin_attach(second, "s1"));
        assert!(matches!(
            second_receiver.try_recv(),
            Ok(DaemonMessage::Subscription { .. })
        ));
        match second_receiver.try_recv() {
            Ok(DaemonMessage::Batch(batch)) => {
                assert_eq!(batch.session_id.as_deref(), Some("s1"));
                assert!(matches!(
                    batch.events.as_slice(),
                    [Event::ApprovalRequested { request_id, .. }] if request_id == "approval-1"
                ));
            }
            other => panic!("expected hydrated pending approval batch before attach snapshot, got {other:?}"),
        }
        let Ok(DaemonMessage::Snapshot(second_snapshot)) = second_receiver.try_recv() else {
            panic!("ready sessions attach directly from a snapshot");
        };
        assert_eq!(second_snapshot.cursor.sequence, 7);
        assert_eq!(second_snapshot.items.len(), 1);
        assert_eq!(second_snapshot.todos.len(), 1);
        assert_eq!(
            second_snapshot.context_usage.as_ref().map(|u| u.used),
            Some(1200)
        );

        assert!(
            state
                .publish_envelope(&envelope(
                    8,
                    Event::ApprovalResolved {
                        session_id: "s1".to_string(),
                        request_id: "approval-1".to_string(),
                    },
                ))
                .is_none()
        );
        for events in [&receiver, &second_receiver] {
            let Ok(DaemonMessage::Batch(batch)) = events.try_recv() else {
                panic!("both clients receive the resolved event");
            };
            assert_eq!(batch.sequence, 8);
            assert!(matches!(
                batch.events.as_slice(),
                [Event::ApprovalResolved { request_id, .. }] if request_id == "approval-1"
            ));
        }
        assert!(state.snapshot("s1").pending_approvals.is_empty());
    }

    #[test]
    fn concurrent_new_session_and_open_session_do_not_corrupt_ready_state() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (sender, receiver) = async_channel::bounded(64);
        let subscriber = state.subscribe(None, None, sender);
        let _ = receiver.try_recv();

        // Client starts attaching to persisted session s-old while another client creates s-new.
        assert!(state.begin_attach(subscriber, "s-old"));
        state.note_op(&Op::NewSession {
            cwd: PathBuf::from("/workspace"),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: None,
            plan_enabled: None,
            bot_id: None,
            global: false,
            remote_device_id: None,
            worktree: false,
            channel_id: None,
        });
        // Even if s-old configures before s-new, s-old stays loading until SessionReplayComplete.
        assert!(state.publish_envelope(&envelope(1, configured("s-old"))).is_none());
        assert!(!state.sessions.get("s-old").expect("s-old overlay").ready);
        // s-new was never in loading_sessions so it becomes ready immediately.
        assert!(state.publish_envelope(&envelope(2, configured("s-new"))).is_none());
        assert!(state.sessions.get("s-new").expect("s-new overlay").ready);
        // Completing s-old replay delivers the snapshot cleanly.
        assert!(
            state
                .publish_envelope(&envelope(
                    3,
                    Event::SessionReplayComplete {
                        session_id: "s-old".to_string(),
                    },
                ))
                .is_none()
        );
        assert!(state.sessions.get("s-old").expect("s-old overlay").ready);
        let mut saw_snapshot = false;
        while let Ok(message) = receiver.try_recv() {
            if let DaemonMessage::Snapshot(snapshot) = message {
                assert_eq!(snapshot.session_id, "s-old");
                saw_snapshot = true;
            }
        }
        assert!(saw_snapshot);
    }

    #[test]
    fn failed_open_session_clears_pending_attach_and_loading_state() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (sender, receiver) = async_channel::bounded(64);
        let subscriber = state.subscribe(None, None, sender);
        let _ = receiver.try_recv();

        assert!(state.begin_attach(subscriber, "missing"));
        assert!(state.loading_sessions.contains("missing"));
        assert!(
            state
                .publish_envelope(&envelope(
                    1,
                    Event::Error {
                        session_id: Some("missing".to_string()),
                        error: pig_protocol::CoreError::SessionNotFound,
                        fatal: false,
                    },
                ))
                .is_none()
        );
        assert!(!state.loading_sessions.contains("missing"));
        assert_eq!(state.subscribers[&subscriber].pending_attach, None);
        assert!(matches!(
            receiver.try_recv(),
            Ok(DaemonMessage::Batch(batch)) if matches!(batch.events.as_slice(), [Event::Error { .. }])
        ));
        // A later attach attempt must be able to trigger OpenSession again.
        assert!(state.begin_attach(subscriber, "missing"));
    }

    #[test]
    fn delete_session_prunes_overlay_and_bounded_slow_subscriber_is_evicted() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (slow_sender, _slow_receiver) = async_channel::bounded(1);
        let slow_id = state.subscribe(None, None, slow_sender);
        assert!(state.subscribers.contains_key(&slow_id));

        // First publish fills or overflows the 1-slot channel (Subscription already occupies slot 1).
        assert!(state.publish_envelope(&envelope(1, configured("s1"))).is_none());
        assert!(!state.subscribers.contains_key(&slow_id));
        assert!(state.sessions.contains_key("s1"));

        state.note_op(&Op::DeleteSession {
            session_id: "s1".to_string(),
        });
        assert!(!state.sessions.contains_key("s1"));
    }

    #[test]
    fn session_filter_restricts_session_batches_but_passes_global_events() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (sender, receiver) = async_channel::bounded(16);
        state.subscribe(None, Some(vec!["s1".to_string()]), sender);
        let _ = receiver.try_recv();

        assert!(state.publish_envelope(&envelope(1, configured("s2"))).is_none());
        assert!(receiver.try_recv().is_err());

        assert!(state.publish_envelope(&envelope(2, configured("s1"))).is_none());
        assert!(matches!(
            receiver.try_recv(),
            Ok(DaemonMessage::Batch(batch)) if batch.session_id.as_deref() == Some("s1")
        ));

        assert!(
            state
                .publish_envelope(&envelope(
                    3,
                    Event::SessionList {
                        sessions: Vec::new(),
                    },
                ))
                .is_none()
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(DaemonMessage::Batch(batch)) if batch.session_id.is_none()
        ));
    }

    #[test]
    fn subscribers_receive_identical_ordered_batches() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (first_sender, first) = async_channel::bounded(64);
        let (second_sender, second) = async_channel::bounded(64);
        state.subscribe(None, None, first_sender);
        state.subscribe(None, None, second_sender);
        assert!(
            state
                .publish_envelope(&envelope(1, configured("s1")))
                .is_none()
        );
        for receiver in [&first, &second] {
            assert!(matches!(
                receiver.try_recv(),
                Ok(DaemonMessage::Subscription { .. })
            ));
            let Ok(DaemonMessage::Batch(batch)) = receiver.try_recv() else {
                panic!("expected a projected batch");
            };
            assert_eq!(batch.sequence, 1);
        }

        let cursor = EventCursor {
            epoch: "test-epoch".to_string(),
            sequence: 0,
        };
        let (replay_sender, replay) = async_channel::bounded(64);
        state.subscribe(Some(cursor), None, replay_sender);
        assert!(matches!(
            replay.try_recv(),
            Ok(DaemonMessage::Subscription {
                resync_required: false,
                ..
            })
        ));
        let Ok(DaemonMessage::Batch(batch)) = replay.try_recv() else {
            panic!("a valid cursor replays retained events");
        };
        assert_eq!(batch.sequence, 1);
        assert!(replay.try_recv().is_err());
    }

    #[test]
    fn normalize_default_cwd_keeps_bot_sessions_empty_for_private_workspace_resolution() {
        let daemon_cwd = Path::new("/daemon/startup/repo");
        let mut bot_op = Op::NewSession {
            cwd: PathBuf::new(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: None,
            plan_enabled: None,
            bot_id: Some("pig-architect".to_string()),
            global: false,
            remote_device_id: None,
            worktree: false,
            channel_id: None,
        };
        normalize_default_cwd(&mut bot_op, daemon_cwd);
        assert!(matches!(
            bot_op,
            Op::NewSession { ref cwd, .. } if cwd.as_os_str().is_empty()
        ));

        let mut project_op = Op::NewSession {
            cwd: PathBuf::new(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: None,
            plan_enabled: None,
            bot_id: None,
            global: false,
            remote_device_id: None,
            worktree: false,
            channel_id: None,
        };
        normalize_default_cwd(&mut project_op, daemon_cwd);
        assert!(matches!(
            project_op,
            Op::NewSession { ref cwd, .. } if cwd == daemon_cwd
        ));
    }

    #[test]
    fn snapshot_preserves_completed_turn_stats_for_reconnecting_clients() {
        let mut state = SharedState::new("test-epoch".to_string());
        let (sender, receiver) = async_channel::bounded(64);
        let first = state.subscribe(None, None, sender);
        assert!(state.begin_attach(first, "s1"));
        assert!(state.publish_envelope(&envelope(1, configured("s1"))).is_none());
        assert!(
            state
                .publish_envelope(&envelope(
                    2,
                    Event::TurnStarted {
                        session_id: "s1".to_string(),
                        turn_id: "turn-1".to_string(),
                        run: None,
                    },
                ))
                .is_none()
        );
        let stats = pig_protocol::TurnUsageStats {
            input: 12000,
            output: 440,
            cache_read: 0,
            duration_ms: 3000,
            api_ms: 2900,
            ttft_ms: 400,
            ttft_steps: 1,
            api_steps: 1,
            tool_ms: 0,
            tool_exec_ms: 0,
            tool_wall_ms: 0,
            user_wait_ms: 0,
            compact_ms: 0,
            hook_ms: 0,
            review_ms: 0,
            overhead_ms: 100,
            ended_at_ms: 1_796_371_364_000,
        };
        assert!(
            state
                .publish_envelope(&envelope(
                    3,
                    Event::TurnComplete {
                        session_id: "s1".to_string(),
                        duration_ms: 0,
                        run: None,
                        stats: Some(stats),
                        finish_reason: Some(pig_protocol::FinishReason::Stop),
                    },
                ))
                .is_none()
        );
        // Trailing replay wrap-up sentinel with stats=None must not overwrite the completed turn.
        assert!(
            state
                .publish_envelope(&envelope(
                    4,
                    Event::TurnComplete {
                        session_id: "s1".to_string(),
                        duration_ms: 0,
                        run: None,
                        stats: None,
                        finish_reason: None,
                    },
                ))
                .is_none()
        );
        assert!(
            state
                .publish_envelope(&envelope(
                    5,
                    Event::SessionReplayComplete {
                        session_id: "s1".to_string(),
                    },
                ))
                .is_none()
        );
        let _ = receiver.try_recv();
        let Ok(DaemonMessage::Snapshot(snapshot)) = receiver.try_recv() else {
            panic!("expected snapshot on replay complete");
        };
        assert_eq!(snapshot.turns.len(), 1);
        let turn = &snapshot.turns[0];
        assert_eq!(turn.id, "turn-1");
        assert_eq!(turn.status, TurnStatusSnapshot::Done);
        assert_eq!(turn.duration_ms, Some(3000));
        assert_eq!(turn.stats.as_ref().map(|s| s.output), Some(440));
        assert_eq!(turn.stats.as_ref().map(|s| s.api_steps), Some(1));
    }

    #[test]
    fn session_unloaded_clears_overlay_and_projection_for_transparent_reload() {
        let mut state = SharedState::new("epoch-1".to_string());
        let (tx, _rx) = async_channel::bounded(32);
        let subscriber = state.subscribe(None, None, tx);
        assert!(state.begin_attach(subscriber, "s1"));
        for envelope in [
            envelope(
                1,
                Event::SessionConfigured {
                    session_id: "s1".to_string(),
                    cwd: PathBuf::from("/tmp/work"),
                    model: "m".to_string(),
                    provider_name: "p".to_string(),
                    provider_id: None,
                    model_id: None,
                    reasoning_level: None,
                    permissions: pig_protocol::PermissionSettings::default(),
                    plan_enabled: false,
                    bot_id: None,
                    global: false,
                    remote_device_id: None,
                    channel_id: None,
                },
            ),
            envelope(
                2,
                Event::UserMessage {
                    session_id: "s1".to_string(),
                    text: "hello".to_string(),
                    files: vec![],
                    skills: vec![],
                    image_nums: vec![],
                    sent_at_ms: 1,
                },
            ),
            envelope(
                3,
                Event::SessionReplayComplete {
                    session_id: "s1".to_string(),
                },
            ),
        ] {
            assert!(state.publish_envelope(&envelope).is_none());
        }
        assert!(state.sessions.get("s1").is_some_and(|s| s.ready));
        assert_eq!(state.projection.session_items("s1").len(), 1);
        assert!(!state.begin_attach(subscriber, "s1"));

        // Eviction clears both projection and overlay so the next attach reloads cleanly.
        assert!(
            state
                .publish_envelope(&envelope(
                    4,
                    Event::SessionUnloaded {
                        session_id: "s1".to_string(),
                    },
                ))
                .is_none()
        );
        assert!(!state.sessions.contains_key("s1"));
        assert!(state.projection.session_items("s1").is_empty());
        assert!(state.begin_attach(subscriber, "s1"));
    }

    #[test]
    fn history_enforces_byte_budget_and_requests_resync_when_evicted() {
        let mut state = SharedState::new("epoch-1".to_string());
        state.max_history_bytes = 2_048;
        for seq in 1..=5u64 {
            assert!(
                state
                    .publish_envelope(&envelope(
                        seq,
                        Event::TextDone {
                            session_id: "s1".to_string(),
                            item_id: format!("item-{seq}"),
                            full_text: "x".repeat(900),
                        },
                    ))
                    .is_none()
            );
        }
        assert!(state.history.len() <= 2);
        assert!(state.history_bytes <= 2_048);

        let (tx, rx) = async_channel::bounded(16);
        let _sub = state.subscribe(
            Some(EventCursor {
                epoch: "epoch-1".to_string(),
                sequence: 1,
            }),
            None,
            tx,
        );
        let Ok(DaemonMessage::Subscription {
            resync_required, ..
        }) = rx.try_recv()
        else {
            panic!("expected subscription message");
        };
        assert!(resync_required);
    }

    #[test]
    fn new_subscriber_receives_cached_plugin_snapshot_and_runtime() {
        let mut state = SharedState::new("epoch-1".to_string());
        let snapshot = pig_protocol::PluginSnapshot {
            generation: 3,
            packages: Vec::new(),
            conflicts: Vec::new(),
            errors: Vec::new(),
            runtime_contributions: std::collections::BTreeMap::new(),
            credential_grants: Vec::new(),
        };
        assert!(
            state
                .publish_envelope(&envelope(
                    1,
                    Event::PluginSnapshot {
                        snapshot: snapshot.clone(),
                    },
                ))
                .is_none()
        );
        let runtime_payload = serde_json::json!({
            "kind": "runtime",
            "instance": "com.pigcode.ext.a2ui@abc",
            "body": { "state": "active" }
        })
        .to_string();
        state.broadcast_plugin_event(runtime_payload.clone());

        let (tx, rx) = async_channel::bounded(16);
        let _sub = state.subscribe(None, None, tx);

        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonMessage::Subscription { .. })
        ));
        match rx.try_recv() {
            Ok(DaemonMessage::Batch(batch)) => {
                assert_eq!(batch.sequence, 1);
                assert!(matches!(
                    batch.events.as_slice(),
                    [Event::PluginSnapshot { snapshot: got }] if got.generation == 3
                ));
            }
            other => panic!("expected cached PluginSnapshot batch, got {other:?}"),
        }
        match rx.try_recv() {
            Ok(DaemonMessage::PluginEvent { payload }) => assert_eq!(payload, runtime_payload),
            other => panic!("expected cached PluginEvent runtime payload, got {other:?}"),
        }
    }

    #[test]
    fn answering_escalated_question_preserves_bot_supervision_while_preemption_triggers_takeover() {
        let mut state = SharedState::new("epoch-1".to_string());
        let provenance = pig_protocol::DispatchProvenance {
            assignment_id: "asg-1".to_string(),
            origin_session_id: "origin-1".to_string(),
            origin_bot_id: Some("orchestrator".to_string()),
            origin_bot_name: Some("Orchestrator".to_string()),
            task_summary: "Run schema migration".to_string(),
        };
        state.register_dispatch("worker-1".to_string(), provenance);

        // 1. Dispatched worker asks a question -> initially routed to dispatcher.
        assert!(
            state
                .publish_envelope(&envelope(
                    1,
                    Event::QuestionRequested {
                        session_id: "worker-1".to_string(),
                        request_id: "q-esc".to_string(),
                        questions: vec![pig_protocol::QuestionItem {
                            header: Some("Confirm".to_string()),
                            question: "Proceed with schema drop?".to_string(),
                            options: vec![],
                            multi_select: false,
                        }],
                    },
                ))
                .is_none()
        );
        // Bot explicitly escalates q-esc to the human.
        assert!(state.escalate_dispatched_question(
            "worker-1",
            "q-esc",
            Some("Needs human confirmation".to_string()),
        ));
        // Human replies to the escalated question -> Bot supervision must remain intact!
        state.note_op(&Op::QuestionReply {
            request_id: "q-esc".to_string(),
            answers: Some(vec![vec!["Yes".to_string()]]),
        });
        assert!(
            !state.is_human_taken_over("worker-1"),
            "answering an escalated question must not sever Bot supervision"
        );

        // 2. Worker asks a second question still awaiting dispatcher; human preempts it -> takeover!
        assert!(
            state
                .publish_envelope(&envelope(
                    2,
                    Event::QuestionRequested {
                        session_id: "worker-1".to_string(),
                        request_id: "q-preempt".to_string(),
                        questions: vec![pig_protocol::QuestionItem {
                            header: Some("Choice".to_string()),
                            question: "Use A or B?".to_string(),
                            options: vec![],
                            multi_select: false,
                        }],
                    },
                ))
                .is_none()
        );
        state.note_op(&Op::QuestionReply {
            request_id: "q-preempt".to_string(),
            answers: Some(vec![vec!["A".to_string()]]),
        });
        assert!(
            state.is_human_taken_over("worker-1"),
            "preempting a bot-triaged question must mark human takeover"
        );
    }

    #[test]
    fn new_subscriber_hydrates_preexisting_dispatches_approvals_and_questions() {
        let mut state = SharedState::new("epoch-1".to_string());
        let provenance = pig_protocol::DispatchProvenance {
            assignment_id: "asg-1".to_string(),
            origin_session_id: "origin-1".to_string(),
            origin_bot_id: Some("orchestrator".to_string()),
            origin_bot_name: Some("Orchestrator".to_string()),
            task_summary: "Verify CI".to_string(),
        };
        state.register_dispatch("worker-1".to_string(), provenance);
        assert!(
            state
                .publish_envelope(&envelope(
                    1,
                    Event::ApprovalRequested {
                        session_id: "worker-1".to_string(),
                        request_id: "apr-1".to_string(),
                        tool: "Bash".to_string(),
                        detail: "cargo test".to_string(),
                        danger_key: Some("danger.shell".to_string()),
                        requested_write_roots: vec![],
                        available_decisions: vec![
                            pig_protocol::ApprovalDecision::Allow,
                            pig_protocol::ApprovalDecision::Reject,
                        ],
                    },
                ))
                .is_none()
        );
        assert!(
            state
                .publish_envelope(&envelope(
                    2,
                    Event::QuestionRequested {
                        session_id: "worker-1".to_string(),
                        request_id: "q-1".to_string(),
                        questions: vec![pig_protocol::QuestionItem {
                            header: Some("Confirm".to_string()),
                            question: "Ship it?".to_string(),
                            options: vec![],
                            multi_select: false,
                        }],
                    },
                ))
                .is_none()
        );

        let (tx, rx) = async_channel::bounded(16);
        let _sub = state.subscribe(None, None, tx);

        assert!(matches!(
            rx.try_recv(),
            Ok(DaemonMessage::Subscription { .. })
        ));
        match rx.try_recv() {
            Ok(DaemonMessage::DispatchState(ds)) => {
                assert_eq!(ds.session_id, "worker-1");
                assert!(ds.provenance.is_some());
            }
            other => panic!("expected hydrated DispatchState, got {other:?}"),
        }
        match rx.try_recv() {
            Ok(DaemonMessage::Batch(batch)) => {
                assert_eq!(batch.session_id.as_deref(), Some("worker-1"));
                assert_eq!(batch.events.len(), 2);
                assert!(matches!(
                    &batch.events[0],
                    Event::ApprovalRequested { request_id, .. } if request_id == "apr-1"
                ));
                assert!(matches!(
                    &batch.events[1],
                    Event::QuestionRequested { request_id, .. } if request_id == "q-1"
                ));
            }
            other => panic!("expected hydrated attention batch, got {other:?}"),
        }
    }
}
