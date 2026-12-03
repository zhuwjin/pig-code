use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::control_plane::{
    StallGuard, is_external_side_effect, parse_bot_mentions, parse_task_updates,
};
use pig_core::store::Store;
use pig_protocol::{
    ApprovalDecision, Assignment, AssignmentEvent, AssignmentKind, AssignmentStatus, BotProfile,
    ControlPlaneLimits, Event, ExecMode, MessageDelivery, Op, TeamChannel, TeamMessage,
    TeamSendOutcome, TeamSenderKind, TeamTask,
};
use tokio::sync::broadcast;

const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const MEMBER_APPROVAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MEMBER_TURN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct TeamManager {
    data_dir: PathBuf,
    agent_ops: async_channel::Sender<Op>,
    events: broadcast::Sender<Event>,
    creating_session: Arc<tokio::sync::Mutex<()>>,
    limits: ControlPlaneLimits,
}

impl TeamManager {
    pub fn new(data_dir: PathBuf, agent_ops: async_channel::Sender<Op>) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            data_dir,
            agent_ops,
            events,
            creating_session: Arc::new(tokio::sync::Mutex::new(())),
            limits: ControlPlaneLimits::default(),
        }
    }

    pub fn handle_core_event(&self, event: &Event) {
        let _ = self.events.send(event.clone());
    }

    /// Startup recovery: mark any interrupted assignments from a previous crash/restart
    /// as Failed (never auto-replaying turns with external side effects).
    pub fn start(&self) {
        let data_dir = self.data_dir.clone();
        if let Ok(mut store) = Store::open(&data_dir) {
            let recovered = store.recover_interrupted_assignments(now_ms());
            if !recovered.is_empty() {
                tracing::info!(
                    count = recovered.len(),
                    "recovered interrupted orchestration/team assignments on daemon startup"
                );
            }
        }
    }

    pub async fn list_channels(&self) -> Result<Vec<TeamChannel>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_team_channels())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn upsert_channel(&self, mut channel: TeamChannel) -> Result<TeamChannel, String> {
        let now = now_ms();
        if channel.channel_id.trim().is_empty() {
            channel.channel_id = format!("ch_{}", uuid::Uuid::new_v4().simple());
        }
        if channel.shared_memory_scope.trim().is_empty() {
            channel.shared_memory_scope = format!("team-{}", channel.channel_id);
        }
        if channel.max_mention_hops == 0 {
            channel.max_mention_hops = self.limits.max_mention_hops;
        }
        if channel.max_turns_per_trigger == 0 {
            channel.max_turns_per_trigger = self.limits.max_channel_turns;
        }
        if channel.created_at_ms == 0 {
            channel.created_at_ms = now;
        }
        channel.updated_at_ms = now;

        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            pig_core::memory::ensure_shared_initialized(&data_dir, &channel.shared_memory_scope);
            store.upsert_team_channel(&channel)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn delete_channel(&self, channel_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_team_channel(&channel_id)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_messages(
        &self,
        channel_id: String,
        limit: usize,
    ) -> Result<Vec<TeamMessage>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_team_messages(&channel_id, limit))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_tasks(&self, channel_id: String) -> Result<Vec<TeamTask>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_team_tasks(&channel_id))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn upsert_task(&self, mut task: TeamTask) -> Result<TeamTask, String> {
        let now = now_ms();
        if task.task_id.trim().is_empty() {
            task.task_id = format!("task_{}", uuid::Uuid::new_v4().simple());
        }
        if task.created_at_ms == 0 {
            task.created_at_ms = now;
        }
        task.updated_at_ms = now;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.upsert_team_task(&task)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn delete_task(&self, task_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_team_task(&task_id)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_assignments(
        &self,
        channel_id: Option<String>,
        limit: usize,
    ) -> Result<Vec<Assignment>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_assignments(channel_id.as_deref(), limit))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_assignment_events(
        &self,
        assignment_id: String,
    ) -> Result<Vec<AssignmentEvent>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_assignment_events(&assignment_id))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Post a human message into a multi-Bot `TeamChannel` and drive the bounded
    /// `@mention` handoff cascade across participating Bots.
    pub async fn send_human_message(
        &self,
        channel_id: String,
        content: String,
    ) -> Result<TeamSendOutcome, String> {
        let trimmed = content.trim().to_string();
        if trimmed.is_empty() {
            return Err("message content cannot be empty".to_string());
        }
        let data_dir = self.data_dir.clone();
        let cid = channel_id.clone();
        let (channel, members) = tokio::task::spawn_blocking(move || -> Result<(TeamChannel, Vec<BotProfile>), String> {
            let store = Store::open(&data_dir)?;
            let channel = store
                .get_team_channel(&cid)
                .ok_or_else(|| format!("team channel `{cid}` not found"))?;
            let all_bots = store.list_bots();
            let members: Vec<BotProfile> = channel
                .member_bot_ids
                .iter()
                .filter_map(|id| all_bots.iter().find(|b| &b.bot_id == id).cloned())
                .collect();
            if members.is_empty() {
                return Err("team channel has no valid member bots".to_string());
            }
            pig_core::memory::ensure_shared_initialized(&data_dir, &channel.shared_memory_scope);
            Ok((channel, members))
        })
        .await
        .map_err(|error| error.to_string())??;

        let initial_mentions = parse_bot_mentions(&trimmed, &members, None);
        let human_message = TeamMessage {
            message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
            channel_id: channel.channel_id.clone(),
            sender_kind: TeamSenderKind::Human,
            sender_id: "user".to_string(),
            sender_name: "User".to_string(),
            content: trimmed,
            mentions: initial_mentions.clone(),
            assignment_id: None,
            hop: 0,
            created_at_ms: now_ms(),
        };
        let persist_dir = self.data_dir.clone();
        let hm = human_message.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&persist_dir)?;
            store.append_team_message(&hm)
        })
        .await
        .map_err(|error| error.to_string())??;

        // Seed initial queue: explicit `@mentions`, or default to Orchestrator if in channel, else first member.
        let mut queue: VecDeque<(String, u32, Option<String>)> = VecDeque::new();
        if initial_mentions.is_empty() {
            let default_bot = members
                .iter()
                .find(|b| b.capabilities.control_plane)
                .unwrap_or(&members[0]);
            queue.push_back((default_bot.bot_id.clone(), 0, None));
        } else {
            for target in initial_mentions {
                queue.push_back((target, 0, None));
            }
        }

        let mut bot_messages = Vec::new();
        let mut assignments = Vec::new();
        let mut halted_reason: Option<String> = None;
        let mut executed_turns = 0u32;

        while let Some((bot_id, hop, parent_assignment_id)) = queue.pop_front() {
            if hop > channel.max_mention_hops {
                let reason = format!(
                    "Mention hop limit ({}) reached; halted automatically to prevent infinite handoff loops.",
                    channel.max_mention_hops
                );
                halted_reason = Some(reason.clone());
                self.append_system_notice(&channel.channel_id, &reason, hop)
                    .await;
                break;
            }
            if executed_turns >= channel.max_turns_per_trigger {
                let reason = format!(
                    "Channel turn budget ({}) reached for this trigger; paused for user review.",
                    channel.max_turns_per_trigger
                );
                halted_reason = Some(reason.clone());
                self.append_system_notice(&channel.channel_id, &reason, hop)
                    .await;
                break;
            }
            let Some(bot) = members.iter().find(|b| b.bot_id == bot_id).cloned() else {
                continue;
            };
            executed_turns += 1;

            let (assignment, reply_opt) = self
                .run_member_turn(&channel, &members, &bot, hop, parent_assignment_id)
                .await?;
            let assignment_id = assignment.assignment_id.clone();
            assignments.push(assignment.clone());

            if let Some(reply_text) = reply_opt {
                let (clean_reply, _) = pig_utils::redact::redact_memory_secrets(&reply_text);
                let next_mentions =
                    parse_bot_mentions(&clean_reply, &members, Some(&bot.bot_id));
                let bot_msg = TeamMessage {
                    message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
                    channel_id: channel.channel_id.clone(),
                    sender_kind: TeamSenderKind::Bot,
                    sender_id: bot.bot_id.clone(),
                    sender_name: bot.name.clone(),
                    content: clean_reply.clone(),
                    mentions: next_mentions.clone(),
                    assignment_id: Some(assignment_id.clone()),
                    hop,
                    created_at_ms: now_ms(),
                };
                let store_dir = self.data_dir.clone();
                let bm = bot_msg.clone();
                let task_updates = parse_task_updates(&clean_reply);
                let cid_copy = channel.channel_id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(store) = Store::open(&store_dir) {
                        let _ = store.append_team_message(&bm);
                        if !task_updates.is_empty() {
                            let existing_tasks = store.list_team_tasks(&cid_copy);
                            for upd in task_updates {
                                if let Some(mut task) =
                                    existing_tasks.iter().find(|t| t.task_id == upd.task_id).cloned()
                                {
                                    task.status = upd.status;
                                    if let Some(summary) = upd.summary {
                                        task.result_summary = Some(summary);
                                    }
                                    task.updated_at_ms = now_ms();
                                    let _ = store.upsert_team_task(&task);
                                }
                            }
                        }
                    }
                })
                .await;
                bot_messages.push(bot_msg);

                for next_bot in next_mentions {
                    queue.push_back((next_bot, hop + 1, Some(assignment_id.clone())));
                }
            }
        }

        Ok(TeamSendOutcome {
            human_message,
            bot_messages,
            assignments,
            halted_reason,
        })
    }

    async fn append_system_notice(&self, channel_id: &str, text: &str, hop: u32) {
        let msg = TeamMessage {
            message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
            channel_id: channel_id.to_string(),
            sender_kind: TeamSenderKind::System,
            sender_id: "system".to_string(),
            sender_name: "System".to_string(),
            content: text.to_string(),
            mentions: Vec::new(),
            assignment_id: None,
            hop,
            created_at_ms: now_ms(),
        };
        let data_dir = self.data_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(store) = Store::open(&data_dir) {
                let _ = store.append_team_message(&msg);
            }
        })
        .await;
    }

    async fn run_member_turn(
        &self,
        channel: &TeamChannel,
        members: &[BotProfile],
        bot: &BotProfile,
        hop: u32,
        parent_assignment_id: Option<String>,
    ) -> Result<(Assignment, Option<String>), String> {
        let now = now_ms();
        let assignment_id = format!("asg_{}", uuid::Uuid::new_v4().simple());

        // Gather fresh channel transcript & shared task board snapshot.
        let (recent_messages, tasks) = {
            let data_dir = self.data_dir.clone();
            let cid = channel.channel_id.clone();
            tokio::task::spawn_blocking(move || {
                let Ok(store) = Store::open(&data_dir) else {
                    return (Vec::new(), Vec::new());
                };
                (store.list_team_messages(&cid, 20), store.list_team_tasks(&cid))
            })
            .await
            .unwrap_or_default()
        };

        let prompt = build_channel_member_prompt(
            channel,
            members,
            bot,
            hop,
            &recent_messages,
            &tasks,
            &pig_core::memory::shared_memory_dir(&self.data_dir, &channel.shared_memory_scope),
        );

        let initial = Assignment {
            assignment_id: assignment_id.clone(),
            kind: AssignmentKind::ChannelMemberTurn,
            parent_assignment_id,
            channel_id: Some(channel.channel_id.clone()),
            device_id: None,
            target_session_id: None,
            source_bot_id: None,
            target_bot_id: Some(bot.bot_id.clone()),
            prompt: prompt.clone(),
            status: AssignmentStatus::Queued,
            depth: 0,
            hop,
            has_external_side_effect: false,
            stall_count: 0,
            consecutive_error_count: 0,
            last_error_signature: None,
            summary: String::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
            ended_at_ms: None,
        };
        {
            let dir = self.data_dir.clone();
            let init = initial.clone();
            tokio::task::spawn_blocking(move || {
                let mut store = Store::open(&dir)?;
                store.create_assignment(&init, "Queued channel member turn")
            })
            .await
            .map_err(|error| error.to_string())??;
        }

        // Resolve optional workspace binding ONLY if this Bot is allowed workspace tools.
        let local_cwd = if bot.capabilities.workspace_tools {
            channel
                .workspaces
                .iter()
                .find(|w| w.device_id.as_deref().unwrap_or("local") == "local" && !w.cwd.is_empty())
                .map(|w| PathBuf::from(&w.cwd))
        } else {
            None
        };
        let global = local_cwd.is_none();

        let session_id = {
            let _guard = self.creating_session.lock().await;
            let mut rx = self.events.subscribe();
            self.agent_ops
                .send(Op::NewSession {
                    cwd: local_cwd.unwrap_or_default(),
                    provider_id: bot.provider_id.clone(),
                    model_id: bot.model_id.clone(),
                    reasoning_level: bot.reasoning_level.clone(),
                    permissions: Some(ExecMode::Auto.permissions()),
                    plan_enabled: Some(false),
                    bot_id: Some(bot.bot_id.clone()),
                    global,
                    remote_device_id: None,
                    worktree: false,
                })
                .await
                .map_err(|error| error.to_string())?;
            let deadline = tokio::time::Instant::now() + SESSION_CREATE_TIMEOUT;
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err("timed out creating team member session".to_string());
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok(Event::SessionConfigured { session_id, .. })) => break session_id,
                    Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Err(broadcast::error::RecvError::Closed)) => {
                        return Err("daemon event stream closed".to_string());
                    }
                    Err(_) => return Err("timed out creating team member session".to_string()),
                }
            }
        };

        // Transition Queued -> Running.
        {
            let dir = self.data_dir.clone();
            let aid = assignment_id.clone();
            let sid = session_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut store) = Store::open(&dir) {
                    let _ = store.transition_assignment(
                        &aid,
                        AssignmentStatus::Running,
                        now_ms(),
                        "Started channel member turn",
                        |a| a.target_session_id = Some(sid),
                    );
                }
            })
            .await;
        }

        let mut rx = self.events.subscribe();
        self.agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content: prompt,
                files: Vec::new(),
                images: Vec::new(),
                permissions: ExecMode::Auto.permissions(),
                delivery: MessageDelivery::Queue,
            })
            .await
            .map_err(|error| error.to_string())?;

        let mut stall_guard = StallGuard::new(self.limits);
        let turn_deadline = tokio::time::Instant::now() + MEMBER_TURN_TIMEOUT;
        let mut pending_approval: Option<(String, tokio::time::Instant)> = None;
        let mut reply_text = String::new();
        let final_status: AssignmentStatus;
        let mut final_error: Option<String> = None;

        loop {
            let next_deadline = match &pending_approval {
                Some((_, appr_dl)) => (*appr_dl).min(turn_deadline),
                None => turn_deadline,
            };
            let sleep = tokio::time::sleep_until(next_deadline);
            tokio::pin!(sleep);
            tokio::select! {
                _ = &mut sleep => {
                    if let Some((request_id, _)) = pending_approval.take() {
                        let _ = self.agent_ops.send(Op::ApprovalReply {
                            request_id,
                            decision: ApprovalDecision::Reject,
                            feedback: Some("Team member approval timed out without human confirmation.".to_string()),
                        }).await;
                        final_error = Some("Approval timed out without human confirmation".to_string());
                    } else {
                        final_error = Some("Channel member turn timed out".to_string());
                    }
                    let _ = self.agent_ops.send(Op::Interrupt { session_id: session_id.clone() }).await;
                    final_status = AssignmentStatus::Failed;
                    break;
                }
                recv = rx.recv() => {
                    let event = match recv {
                        Ok(ev) => ev,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            final_status = AssignmentStatus::Failed;
                            final_error = Some("Daemon event stream closed".to_string());
                            break;
                        }
                    };
                    match event {
                        Event::ToolCallBegin { session_id: sid, tool, detail, .. } if sid == session_id => {
                            if is_external_side_effect(&tool, &detail) {
                                let dir = self.data_dir.clone();
                                let aid = assignment_id.clone();
                                let note = format!("{tool}: {detail}");
                                let _ = tokio::task::spawn_blocking(move || {
                                    if let Ok(mut store) = Store::open(&dir) {
                                        let _ = store.mark_assignment_external_side_effect(&aid, now_ms(), &note);
                                    }
                                }).await;
                            }
                        }
                        Event::ToolCallEnd { session_id: sid, is_error, output, .. } if sid == session_id => {
                            if is_error {
                                if let Err(reason) = stall_guard.record_tool_error("tool", &output) {
                                    let _ = self.agent_ops.send(Op::Interrupt { session_id: session_id.clone() }).await;
                                    final_status = AssignmentStatus::Failed;
                                    final_error = Some(reason);
                                    break;
                                }
                            } else {
                                stall_guard.record_tool_success();
                            }
                        }
                        Event::ApprovalRequested { session_id: sid, request_id, tool, .. } if sid == session_id => {
                            pending_approval = Some((request_id, tokio::time::Instant::now() + MEMBER_APPROVAL_TIMEOUT));
                            let dir = self.data_dir.clone();
                            let aid = assignment_id.clone();
                            let detail = format!("Waiting for human approval on tool `{tool}`");
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Ok(mut store) = Store::open(&dir) {
                                    let _ = store.transition_assignment(&aid, AssignmentStatus::NeedsInput, now_ms(), &detail, |_| {});
                                }
                            }).await;
                        }
                        Event::ApprovalResolved { session_id: sid, request_id } if sid == session_id => {
                            if pending_approval.as_ref().is_some_and(|(id, _)| id == &request_id) {
                                pending_approval = None;
                                let dir = self.data_dir.clone();
                                let aid = assignment_id.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    if let Ok(mut store) = Store::open(&dir) {
                                        let _ = store.transition_assignment(&aid, AssignmentStatus::Running, now_ms(), "Approval resolved by user", |_| {});
                                    }
                                }).await;
                            }
                        }
                        Event::TextDone { session_id: sid, full_text, .. } if sid == session_id => {
                            if !reply_text.is_empty() {
                                reply_text.push('\n');
                            }
                            reply_text.push_str(&full_text);
                        }
                        Event::TurnComplete { session_id: sid, .. } if sid == session_id => {
                            final_status = AssignmentStatus::Completed;
                            break;
                        }
                        Event::TurnAborted { session_id: sid, .. } if sid == session_id => {
                            final_status = AssignmentStatus::Cancelled;
                            break;
                        }
                        Event::Error { session_id: Some(sid), error, .. } if sid == session_id => {
                            final_status = AssignmentStatus::Failed;
                            final_error = Some(format!("{error:?}"));
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Archive scratch member session so it does not clutter direct-message sidebars.
        let _ = self
            .agent_ops
            .send(Op::UpdateSessionMeta {
                session_id,
                pinned: None,
                archived: Some(true),
                title: None,
            })
            .await;

        let dir = self.data_dir.clone();
        let aid = assignment_id.clone();
        let summary_copy: String = reply_text.chars().take(1000).collect();
        let err_copy = final_error.clone();
        let final_assignment = tokio::task::spawn_blocking(move || -> Result<Assignment, String> {
            let mut store = Store::open(&dir)?;
            let detail = err_copy
                .clone()
                .unwrap_or_else(|| format!("Turn finished ({final_status:?})"));
            store.transition_assignment(&aid, final_status, now_ms(), &detail, |a| {
                a.summary = summary_copy;
                a.error = err_copy;
            })
        })
        .await
        .map_err(|error| error.to_string())??;

        let reply_opt = (final_status == AssignmentStatus::Completed && !reply_text.trim().is_empty())
            .then_some(reply_text);
        Ok((final_assignment, reply_opt))
    }
}

fn build_channel_member_prompt(
    channel: &TeamChannel,
    members: &[BotProfile],
    bot: &BotProfile,
    hop: u32,
    recent_messages: &[TeamMessage],
    tasks: &[TeamTask],
    shared_memory_path: &std::path::Path,
) -> String {
    let roster: Vec<String> = members
        .iter()
        .map(|m| format!("@{} ({})", m.bot_id, m.name))
        .collect();
    let mut out = format!(
        "[Team Channel: {} (`{}`) | You are: {} (`@{}`) | Handoff hop: {}/{}]\n\
         Members: {}\n\
         Shared team memory dir: `{}`\n\
         Collaboration rules:\n\
         - Reply concisely for the group.\n\
         - To hand off work to another member, mention them explicitly with `@bot_id` (never mention yourself).\n\
         - If no further handoff is needed, do NOT `@mention` anyone so the turn settles cleanly.\n\
         - To update a shared task status, add a line `[TASK_UPDATE: id=<task_id> status=<todo|in_progress|blocked|done|cancelled> summary=<brief result>]`.\n",
        channel.name,
        channel.channel_id,
        bot.name,
        bot.bot_id,
        hop,
        channel.max_mention_hops,
        roster.join(", "),
        shared_memory_path.display(),
    );

    if !tasks.is_empty() {
        out.push_str("\n## Shared Task Board\n");
        for task in tasks.iter().take(20) {
            out.push_str(&format!(
                "- [{}] `{}`: {} (assignee: {})\n",
                format!("{:?}", task.status).to_lowercase(),
                task.task_id,
                task.title,
                task.assignee_bot_id.as_deref().unwrap_or("unassigned"),
            ));
        }
    }

    out.push_str("\n## Recent Channel Messages\n");
    for msg in recent_messages {
        out.push_str(&format!("[{}]: {}\n", msg.sender_name, msg.content));
    }
    out.push_str("\nPlease contribute your response now.");
    out
}
