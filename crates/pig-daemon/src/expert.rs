//! Deterministic `@Expert` Bot routing inside Project sessions.
//!
//! When a user selects `@BotName` inside a Project session composer:
//! - Specialist Bots (`capabilities.control_plane == false`) run inside a
//!   per-`(project_session_id, bot_id)` isolated attached session hidden from
//!   the Bot DM sidebar (`channel_id = "__expert__:{project_session_id}"`).
//! - Global Orchestrator Bots (`capabilities.control_plane == true`) reuse
//!   their global main thread.
//! - Each invocation syncs only the incremental delta since `last_synced_seq`
//!   (user messages, main agent conclusions, modified files — omitting raw tool
//!   stdout), streams live progress via `DaemonMessage::ExpertStream`, and
//!   appends the expert's reply append-only into the main project session
//!   (`Op::AppendExpertTurn`) so the main session's Prompt Cache prefix stays
//!   untouched.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pig_core::rollout::{Rollout, extract_incremental_delta};
use pig_core::store::Store;
use pig_protocol::{
    BotParticipation, DaemonMessage, Event, ExecMode, ExpertAttachment, ExpertStreamUpdate,
    MessageDelivery, Op, SessionMeta,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::rpc::RpcContext;

const EXPERT_SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const EXPERT_TURN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const STREAM_THROTTLE: Duration = Duration::from_millis(80);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn preview_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn build_expert_prompt(
    project: &SessionMeta,
    delta_text: &str,
    user_prompt: &str,
    files: &[String],
) -> String {
    let mut sections = Vec::new();
    let mut header = String::from("<project-session-context>\n");
    if !project.cwd.as_os_str().is_empty() {
        header.push_str(&format!("Workspace: {}\n", project.cwd.display()));
    }
    if let Some(branch) = project.worktree_branch.as_deref() {
        header.push_str(&format!("Worktree branch: {branch}\n"));
    }
    if !project.title.trim().is_empty() {
        header.push_str(&format!("Session: {}\n", project.title.trim()));
    }
    header.push_str("</project-session-context>");
    sections.push(header);

    if !delta_text.trim().is_empty() {
        sections.push(format!(
            "<project-session-delta>\n{}\n</project-session-delta>",
            delta_text.trim()
        ));
    }
    if !files.is_empty() {
        sections.push(format!("Referenced files: {}", files.join(", ")));
    }
    sections.push(user_prompt.trim().to_string());
    sections.join("\n\n")
}

async fn ensure_expert_session(
    ctx: &RpcContext,
    project: &SessionMeta,
    bot_id: &str,
    is_control_plane: bool,
) -> Result<(String, usize, Option<String>), String> {
    let data_dir = ctx.data_dir.clone();
    let project_sid = project.id.clone();
    let bot_id_owned = bot_id.to_string();

    let existing = tokio::task::spawn_blocking(move || -> Result<Option<(String, usize, Option<String>)>, String> {
        let store = Store::open(&data_dir)?;
        let attachment = store.get_expert_attachment(&project_sid, &bot_id_owned);
        if let Some(att) = attachment
            && let Some(meta) = store.get_session(&att.expert_session_id)
        {
            return Ok(Some((meta.id, att.last_synced_seq, meta.model_id)));
        }
        if is_control_plane {
            let main_session = store
                .sorted_sessions()
                .into_iter()
                .find(|s| {
                    !s.archived
                        && s.bot_id.as_deref() == Some(bot_id_owned.as_str())
                        && s.channel_id.is_none()
                });
            if let Some(meta) = main_session {
                return Ok(Some((meta.id, 0, meta.model_id)));
            }
        }
        Ok(None)
    })
    .await
    .map_err(|error| error.to_string())??;

    if let Some((expert_sid, last_synced_seq, model_id)) = existing {
        // Ensure the reused expert session is loaded in pig-core (e.g., after daemon restart).
        let mut rx = ctx.control_plane.subscribe_events();
        ctx.agent_ops
            .send(Op::OpenSession {
                session_id: expert_sid.clone(),
            })
            .await
            .map_err(|error| error.to_string())?;
        let open_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut configured_model = model_id;
        loop {
            let remaining = open_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::SessionConfigured {
                    session_id, model, ..
                })) if session_id == expert_sid => {
                    if !model.trim().is_empty() {
                        configured_model = Some(model);
                    }
                    break;
                }
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                _ => break,
            }
        }
        return Ok((expert_sid, last_synced_seq, configured_model));
    }

    let mut rx = ctx.control_plane.subscribe_events();
    let (cwd, global, channel_id, remote_device_id) = if is_control_plane {
        (PathBuf::new(), true, None, None)
    } else {
        (
            project.cwd.clone(),
            project.global,
            Some(format!("__expert__:{}", project.id)),
            project.remote_device_id.clone(),
        )
    };
    ctx.agent_ops
        .send(Op::NewSession {
            cwd,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: Some(ExecMode::Auto.permissions()),
            plan_enabled: Some(false),
            bot_id: Some(bot_id.to_string()),
            global,
            remote_device_id,
            worktree: false,
            channel_id,
        })
        .await
        .map_err(|error| error.to_string())?;

    let deadline = tokio::time::Instant::now() + EXPERT_SESSION_CREATE_TIMEOUT;
    let (expert_sid, configured_model) = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("timed out creating attached expert session".to_string());
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(Event::SessionConfigured {
                session_id,
                bot_id: cfg_bot,
                model,
                ..
            })) if cfg_bot.as_deref() == Some(bot_id) => {
                break (session_id, (!model.is_empty()).then_some(model));
            }
            Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return Err("daemon event stream closed".to_string());
            }
            Err(_) => return Err("timed out creating attached expert session".to_string()),
        }
    };

    let data_dir = ctx.data_dir.clone();
    let attachment = ExpertAttachment {
        session_id: project.id.clone(),
        bot_id: bot_id.to_string(),
        expert_session_id: expert_sid.clone(),
        last_synced_seq: 0,
        updated_at_ms: now_ms(),
    };
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let store = Store::open(&data_dir)?;
        store.upsert_expert_attachment(&attachment)
    })
    .await
    .map_err(|error| error.to_string())??;

    Ok((expert_sid, 0, configured_model))
}

pub async fn invoke_project_expert(
    ctx: &RpcContext,
    session_id: String,
    bot_id: String,
    prompt: String,
    files: Vec<String>,
) -> Result<Value, String> {
    let trimmed_prompt = prompt.trim().to_string();
    if trimmed_prompt.is_empty() {
        return Err("prompt cannot be empty when invoking an @Expert Bot".to_string());
    }
    let data_dir = ctx.data_dir.clone();
    let sid_copy = session_id.clone();
    let bid_copy = bot_id.clone();
    let (project_meta, bot) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let store = Store::open(&data_dir)?;
        let project = store
            .get_session(&sid_copy)
            .ok_or_else(|| format!("Session `{sid_copy}` was not found."))?;
        let bot = store
            .get_bot(&bid_copy)
            .ok_or_else(|| format!("Bot `{bid_copy}` was not found."))?;
        Ok((project, bot))
    })
    .await
    .map_err(|error| error.to_string())??;

    let (expert_session_id, last_synced_seq, session_model) = ensure_expert_session(
        ctx,
        &project_meta,
        &bot.bot_id,
        bot.capabilities.control_plane,
    )
    .await?;

    // Extract incremental delta from the project session's rollout since the
    // previous sync watermark (skipping verbose raw tool stdout).
    let rollout_path = ctx
        .data_dir
        .join("sessions")
        .join(format!("{session_id}.jsonl"));
    let (delta_text, current_seq) = tokio::task::spawn_blocking(move || {
        let records = Rollout::load(&rollout_path).unwrap_or_default();
        extract_incremental_delta(&records, last_synced_seq)
    })
    .await
    .map_err(|error| error.to_string())?;

    let expert_input = build_expert_prompt(&project_meta, &delta_text, &trimmed_prompt, &files);
    let model_label = bot
        .model_id
        .clone()
        .or(session_model)
        .filter(|m| !m.trim().is_empty());

    // Subscribe BEFORE sending Op::SendMessage so fast completions are never missed.
    let mut rx = ctx.control_plane.subscribe_events();
    let emit_stream = |running: bool, text: String, model: Option<String>, tool_status: Option<String>| {
        (ctx.broadcast)(DaemonMessage::ExpertStream(ExpertStreamUpdate {
            session_id: session_id.clone(),
            bot_id: bot.bot_id.clone(),
            bot_name: bot.name.clone(),
            model,
            running,
            text,
            expert_session_id: Some(expert_session_id.clone()),
            tool_status,
        }));
    };
    emit_stream(true, String::new(), model_label.clone(), None);

    if let Err(error) = ctx
        .agent_ops
        .send(Op::SendMessage {
            session_id: expert_session_id.clone(),
            content: expert_input,
            files: files.clone(),
            skills: Vec::new(),
            images: Vec::new(),
            permissions: ExecMode::Auto.permissions(),
            delivery: MessageDelivery::Queue,
        })
        .await
    {
        emit_stream(false, String::new(), model_label.clone(), None);
        return Err(error.to_string());
    }

    let deadline = tokio::time::Instant::now() + EXPERT_TURN_TIMEOUT;
    let mut stream_text = String::new();
    let mut final_text = String::new();
    let mut last_broadcast = Instant::now() - STREAM_THROTTLE;
    let mut resolved_model = model_label.clone();
    let mut active_tool_status: Option<String> = None;

    let turn_result: Result<String, String> = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break Err("timed out waiting for @Expert response".to_string());
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(Event::SessionConfigured {
                session_id: sid,
                model,
                ..
            })) if sid == expert_session_id => {
                if !model.trim().is_empty() {
                    resolved_model = Some(model);
                }
            }
            Ok(Ok(Event::ToolCallBegin {
                session_id: sid,
                tool,
                ..
            })) if sid == expert_session_id => {
                active_tool_status = Some(format!("Running {tool}…"));
                last_broadcast = Instant::now();
                emit_stream(
                    true,
                    stream_text.clone(),
                    resolved_model.clone(),
                    active_tool_status.clone(),
                );
            }
            Ok(Ok(Event::ToolCallEnd {
                session_id: sid, ..
            })) if sid == expert_session_id => {
                if active_tool_status.is_some() {
                    active_tool_status = None;
                    last_broadcast = Instant::now();
                    emit_stream(true, stream_text.clone(), resolved_model.clone(), None);
                }
            }
            Ok(Ok(Event::ApprovalRequested {
                session_id: sid,
                tool,
                ..
            })) if sid == expert_session_id => {
                active_tool_status = Some(format!("Waiting for approval ({tool}) in Needs You"));
                last_broadcast = Instant::now();
                emit_stream(
                    true,
                    stream_text.clone(),
                    resolved_model.clone(),
                    active_tool_status.clone(),
                );
            }
            Ok(Ok(Event::QuestionRequested {
                session_id: sid, ..
            })) if sid == expert_session_id => {
                active_tool_status = Some("Waiting for answer in Needs You".to_string());
                last_broadcast = Instant::now();
                emit_stream(
                    true,
                    stream_text.clone(),
                    resolved_model.clone(),
                    active_tool_status.clone(),
                );
            }
            Ok(Ok(Event::ApprovalResolved {
                session_id: sid, ..
            }))
            | Ok(Ok(Event::QuestionResolved {
                session_id: sid, ..
            })) if sid == expert_session_id => {
                active_tool_status = None;
                last_broadcast = Instant::now();
                emit_stream(true, stream_text.clone(), resolved_model.clone(), None);
            }
            Ok(Ok(Event::TextDelta {
                session_id: sid,
                delta,
                ..
            })) if sid == expert_session_id => {
                stream_text.push_str(&delta);
                if last_broadcast.elapsed() >= STREAM_THROTTLE {
                    last_broadcast = Instant::now();
                    emit_stream(
                        true,
                        stream_text.clone(),
                        resolved_model.clone(),
                        active_tool_status.clone(),
                    );
                }
            }
            Ok(Ok(Event::TextDone {
                session_id: sid,
                full_text,
                ..
            })) if sid == expert_session_id => {
                if !final_text.is_empty() {
                    final_text.push('\n');
                }
                final_text.push_str(&full_text);
                stream_text = final_text.clone();
                last_broadcast = Instant::now();
                emit_stream(
                    true,
                    stream_text.clone(),
                    resolved_model.clone(),
                    active_tool_status.clone(),
                );
            }
            Ok(Ok(Event::TurnComplete {
                session_id: sid, ..
            })) if sid == expert_session_id => {
                let text = if !final_text.trim().is_empty() {
                    final_text
                } else {
                    stream_text
                };
                break Ok(text);
            }
            Ok(Ok(Event::TurnAborted {
                session_id: sid, ..
            })) if sid == expert_session_id => {
                break Err("expert consultation was stopped".to_string());
            }
            Ok(Ok(Event::Error {
                session_id: Some(sid),
                error,
                ..
            })) if sid == expert_session_id => {
                break Err(format!("{error:?}"));
            }
            Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                break Err("daemon event stream closed".to_string());
            }
            Err(_) => break Err("timed out waiting for @Expert response".to_string()),
        }
    };

    emit_stream(false, String::new(), resolved_model.clone(), None);

    let reply_text = turn_result?;

    // Append-only writeback into the main project session (Prompt Cache safe!).
    ctx.agent_ops
        .send(Op::AppendExpertTurn {
            session_id: session_id.clone(),
            bot_id: bot.bot_id.clone(),
            bot_name: bot.name.clone(),
            model: resolved_model.clone(),
            user_prompt: trimmed_prompt.clone(),
            files: files.clone(),
            reply_text: reply_text.clone(),
        })
        .await
        .map_err(|error| error.to_string())?;

    let updated_at_ms = now_ms();
    let data_dir = ctx.data_dir.clone();
    let attachment = ExpertAttachment {
        session_id: session_id.clone(),
        bot_id: bot.bot_id.clone(),
        expert_session_id: expert_session_id.clone(),
        // Advance watermark past the newly appended ExpertTurn record as well.
        last_synced_seq: current_seq.saturating_add(1),
        updated_at_ms,
    };
    let participation = BotParticipation {
        id: format!("{}:{}:expert_mention", bot.bot_id, session_id),
        bot_id: bot.bot_id.clone(),
        session_id: session_id.clone(),
        session_title: project_meta.title.clone(),
        cwd: project_meta.cwd.display().to_string(),
        worktree_branch: project_meta.worktree_branch.clone(),
        kind: "expert_mention".to_string(),
        summary: preview_chars(&reply_text, 160),
        updated_at_ms,
    };
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(store) = Store::open(&data_dir) {
            let _ = store.upsert_expert_attachment(&attachment);
            let _ = store.upsert_bot_participation(&participation);
        }
    })
    .await;

    Ok(json!({
        "session_id": session_id,
        "expert_session_id": expert_session_id,
        "bot_id": bot.bot_id,
        "bot_name": bot.name,
        "model": resolved_model,
        "reply": reply_text,
        "synced_delta": !delta_text.trim().is_empty(),
    }))
}

pub async fn list_bot_participations(
    ctx: &RpcContext,
    bot_id: String,
    limit: usize,
) -> Result<Value, String> {
    let data_dir = ctx.data_dir.clone();
    let bid = bot_id.clone();
    let list = tokio::task::spawn_blocking(move || -> Result<Vec<BotParticipation>, String> {
        let store = Store::open(&data_dir)?;
        Ok(store.list_bot_participations(&bid, limit))
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(json!({
        "bot_id": bot_id,
        "participations": list,
    }))
}
