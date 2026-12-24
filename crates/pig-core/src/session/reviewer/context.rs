use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use pig_provider::ChatMsg;
use serde::Serialize;

use crate::session::COMPACTION_MARKER;

/// Maximum characters kept from the assistant prose immediately preceding a
/// human message (`replyTo`), giving the referent for terse confirmations such
/// as "yes", "go ahead", or "delete it".
pub(crate) const REPLY_TO_MAX_CHARS: usize = 2_000;

/// Maximum characters kept for a single large field (such as `Edit.old_string`
/// or `Write.content`) inside historical tool-call facts.
pub(crate) const HISTORY_FIELD_MAX_CHARS: usize = 1_500;

/// Maximum characters kept for a single raw tool argument string in history.
pub(crate) const HISTORY_ARGS_MAX_CHARS: usize = 3_000;

/// Maximum characters kept for project instructions (`AGENTS.md`).
pub(crate) const PROJECT_INSTRUCTIONS_MAX_CHARS: usize = 6_000;

/// Maximum characters kept for a single user/parent/constraint text entry.
pub(crate) const ENTRY_TEXT_MAX_CHARS: usize = 4_000;

/// Soft character budget for the projected `<history>` section. When exceeded,
/// older middle entries are dropped while preserving the most recent evidence
/// and earliest compaction constraint so long sessions stay bounded.
pub(crate) const HISTORY_TOTAL_MAX_CHARS: usize = 24_000;

/// Maximum number of `git status --porcelain` lines attached to a review.
const GIT_STATUS_MAX_ENTRIES: usize = 60;

/// Timeout for the best-effort `git status` snapshot.
const GIT_STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Tools whose normal read-only lookups never require approval and add no
/// authorization evidence to the Guardian history (unless an explicit approval
/// outcome was recorded for that specific call).
const APPROVAL_FREE_READ_TOOLS: &[&str] = &[
    "Read",
    "ReadMediaFile",
    "Glob",
    "Grep",
    "LS",
    "ListDir",
    "Search",
    "WebSearch",
    "WebFetch",
    "TodoWrite",
    "TaskList",
    "TaskGet",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RecordedApprovalOutcome {
    /// Human explicitly approved this exact call once.
    UserApproved,
    /// Human explicitly approved this call for the rest of the session.
    UserApprovedForSession,
    /// Human explicitly approved this call as a project rule.
    UserApprovedForProject,
    /// Human explicitly rejected this call.
    UserRejected,
    /// Automated reviewer allowed this call (fact only; never counts as human authorization).
    AutoAllowed,
    /// Automated reviewer denied this call before execution.
    ReviewDenied,
    /// Automated reviewer escalated this call and it did not run.
    ReviewEscalated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecordedApprovalDecision {
    pub outcome: RecordedApprovalOutcome,
    pub feedback: Option<String>,
}

/// Session-wide map from provider `tool_call_id` to recorded approval decision.
/// Shared between root session and child subagents (just like `always_allowed`).
pub(crate) type ApprovalOutcomes = Arc<Mutex<HashMap<String, RecordedApprovalDecision>>>;

/// Best-effort repository state at `cwd` captured right before reviewing a
/// command or destructive operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ReviewGitStatus {
    pub cwd: String,
    pub branch: String,
    pub clean: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Authority role of a projected evidence item. Only `human-instruction` (and
/// answered `AskUserQuestion` entries) carry human authorization; tool outputs
/// are never projected as instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EvidenceRole {
    HumanInstruction,
    DirectParentInstruction,
    Constraint,
    Fact,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(crate) enum ReviewEvidenceEntry {
    Instruction {
        role: EvidenceRole,
        #[serde(skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
        text: String,
    },
    Question {
        role: EvidenceRole,
        questions: serde_json::Value,
        answer: String,
    },
    ToolCall {
        role: EvidenceRole,
        id: String,
        name: String,
        arguments: serde_json::Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        outcome: Option<RecordedApprovalOutcome>,
        #[serde(skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
    },
}

/// Read-only conversation context projected from the active session right
/// before calling the Guardian reviewer.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReviewConversationContext {
    /// Frozen project instructions (e.g. `AGENTS.md`).
    pub project_instructions: Option<String>,
    /// Inherited `human-instruction` entries from the root session (populated
    /// for child subagents so they can see root user authorization without
    /// treating the parent's delegation brief as human consent).
    pub inherited_human_instructions: Vec<ReviewEvidenceEntry>,
    /// True when the pending request comes from a child subagent.
    pub is_subagent: bool,
    /// Chronological projected evidence entries from the current session.
    pub history: Vec<ReviewEvidenceEntry>,
}

/// Extract only `human-instruction` and answered `question` entries from a root
/// session's history so a child subagent can inherit read-only human
/// authorization context.
pub(crate) fn extract_human_authorizations(
    history: &[ChatMsg],
    user_ixs: &[Option<usize>],
) -> Vec<ReviewEvidenceEntry> {
    let projected = project_session_evidence(history, user_ixs, false, None);
    projected
        .into_iter()
        .filter(|entry| match entry {
            ReviewEvidenceEntry::Instruction {
                role: EvidenceRole::HumanInstruction,
                ..
            } => true,
            ReviewEvidenceEntry::Question {
                role: EvidenceRole::HumanInstruction,
                ..
            } => true,
            _ => false,
        })
        .collect()
}

/// Build a full `ReviewConversationContext` from session state.
pub(crate) fn build_review_context(
    history: &[ChatMsg],
    user_ixs: &[Option<usize>],
    project_instructions: Option<&str>,
    inherited_human_instructions: &[ReviewEvidenceEntry],
    is_subagent: bool,
    approval_outcomes: Option<&ApprovalOutcomes>,
) -> ReviewConversationContext {
    let outcomes_snapshot = approval_outcomes.map(|map| {
        map.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    });
    let instructions = project_instructions
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_end(s, PROJECT_INSTRUCTIONS_MAX_CHARS));
    let projected = project_session_evidence(
        history,
        user_ixs,
        is_subagent,
        outcomes_snapshot.as_ref(),
    );
    ReviewConversationContext {
        project_instructions: instructions,
        inherited_human_instructions: inherited_human_instructions.to_vec(),
        is_subagent,
        history: projected,
    }
}

/// Project `ChatMsg` history into structured Guardian evidence items.
///
/// Structural invariants:
/// - Only indices present in `user_ixs` (on a root session) are tagged
///   `human-instruction`. Hook injections, background notifications, and
///   compaction summaries never acquire human authorization.
/// - Subagent `user` messages are tagged `direct-parent-instruction` (never
///   `human-instruction`), except compaction notes which become `constraint`.
/// - Ordinary tool outputs (`role == "tool"`) and assistant reasoning are
///   strictly omitted so untrusted file/web/command content cannot inject
///   instructions into the reviewer.
/// - Answered `AskUserQuestion` calls are projected from harness-recorded tool
///   results as `kind: "question"` with `role: "human-instruction"`.
pub(crate) fn project_session_evidence(
    history: &[ChatMsg],
    user_ixs: &[Option<usize>],
    is_subagent: bool,
    approval_outcomes: Option<&HashMap<String, RecordedApprovalDecision>>,
) -> Vec<ReviewEvidenceEntry> {
    let human_indices: HashSet<usize> = user_ixs.iter().flatten().copied().collect();
    let tool_results: HashMap<&str, &ChatMsg> = history
        .iter()
        .filter(|msg| msg.role == "tool")
        .filter_map(|msg| msg.tool_call_id.as_deref().map(|id| (id, msg)))
        .collect();

    let mut entries = Vec::new();
    for (index, msg) in history.iter().enumerate() {
        match msg.role.as_str() {
            "user" => {
                let text = msg.content.as_deref().unwrap_or("").trim();
                if text.is_empty() {
                    continue;
                }
                if text.contains(COMPACTION_MARKER) {
                    entries.push(ReviewEvidenceEntry::Instruction {
                        role: EvidenceRole::Constraint,
                        reply_to: None,
                        text: truncate_end(text, ENTRY_TEXT_MAX_CHARS),
                    });
                } else if !is_subagent && human_indices.contains(&index) {
                    let reply_to = preceding_assistant_tail(history, index, &human_indices);
                    entries.push(ReviewEvidenceEntry::Instruction {
                        role: EvidenceRole::HumanInstruction,
                        reply_to,
                        text: truncate_end(text, ENTRY_TEXT_MAX_CHARS),
                    });
                } else if is_subagent {
                    // Subagent prompts come from the delegating parent agent
                    // (or system notifications). They define task scope but
                    // never count as direct human authorization.
                    if is_system_notification_or_hook(text) {
                        continue;
                    }
                    entries.push(ReviewEvidenceEntry::Instruction {
                        role: EvidenceRole::DirectParentInstruction,
                        reply_to: None,
                        text: truncate_end(text, ENTRY_TEXT_MAX_CHARS),
                    });
                }
                // Root-session non-human user messages (hook injections,
                // background notifications) are intentionally skipped so they
                // cannot spoof human authorization.
            }
            "assistant" => {
                let Some(tool_calls) = msg.tool_calls.as_ref() else {
                    continue;
                };
                for call in tool_calls {
                    let Some(result) = tool_results.get(call.id.as_str()).copied() else {
                        continue;
                    };
                    if call.function.name == "AskUserQuestion" {
                        if let Some(entry) = answered_question_entry(
                            &call.function.arguments,
                            result,
                        ) {
                            entries.push(entry);
                        }
                        continue;
                    }
                    let recorded = approval_outcomes.and_then(|map| map.get(call.id.as_str()));
                    if recorded.is_none() && is_approval_free_read_tool(&call.function.name) {
                        continue;
                    }
                    entries.push(ReviewEvidenceEntry::ToolCall {
                        role: EvidenceRole::Fact,
                        id: call.id.clone(),
                        name: call.function.name.clone(),
                        arguments: compact_tool_arguments(
                            &call.function.name,
                            &call.function.arguments,
                        ),
                        outcome: recorded.map(|r| r.outcome),
                        feedback: recorded
                            .and_then(|r| r.feedback.as_deref())
                            .map(|f| truncate_end(f, 500)),
                    });
                }
            }
            _ => {}
        }
    }
    entries
}

/// Capture a best-effort `git status --porcelain=v1 -b` snapshot for `cwd`.
/// Never fails the review: non-git directories, missing `git`, or timeouts
/// return `None`.
pub(crate) async fn capture_git_status(cwd: &Path) -> Option<ReviewGitStatus> {
    if !cwd.is_dir() {
        return None;
    }
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(["status", "--porcelain=v1", "-b", "--untracked-files=normal"])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(GIT_STATUS_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let header = lines.next().unwrap_or("");
    let branch = header
        .strip_prefix("## ")
        .unwrap_or(header)
        .trim()
        .to_string();
    let mut entries = Vec::new();
    let mut truncated = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if entries.len() >= GIT_STATUS_MAX_ENTRIES {
            truncated = true;
            break;
        }
        entries.push(line.to_string());
    }
    Some(ReviewGitStatus {
        cwd: cwd.display().to_string(),
        branch,
        clean: entries.is_empty(),
        entries,
        truncated,
    })
}

/// Render the cache-friendly context prefix user message (`<environment>`,
/// `<project_instructions>`, and append-only `<history>` JSON lines).
pub(crate) fn render_context_prefix_message(
    cwd: &Path,
    sandbox_mode: pig_protocol::SandboxMode,
    context: &ReviewConversationContext,
) -> String {
    let env_json = section_json(&serde_json::json!({
        "cwd": cwd.display().to_string(),
        "sandbox_mode": format!("{sandbox_mode:?}"),
        "is_subagent": context.is_subagent,
    }));

    let mut out = String::new();
    out.push_str("<environment>\n");
    out.push_str(&env_json);
    out.push_str("\n</environment>\n");

    if let Some(instructions) = context
        .project_instructions
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        let instr_json = section_json(&serde_json::json!({
            "role": EvidenceRole::Constraint,
            "content": instructions,
        }));
        out.push_str("\n<project_instructions>\n");
        out.push_str(&instr_json);
        out.push_str("\n</project_instructions>\n");
    }

    let combined: Vec<&ReviewEvidenceEntry> = context
        .inherited_human_instructions
        .iter()
        .chain(context.history.iter())
        .collect();
    let budgeted_lines = budget_history_lines(&combined, HISTORY_TOTAL_MAX_CHARS);

    out.push_str("\n<history>\n");
    for line in budgeted_lines {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("</history>");
    out
}

/// Render the final user message containing `<pending_action>`.
pub(crate) fn render_pending_action_message(
    session_id: &str,
    agent_id: &str,
    tool: &str,
    detail: &str,
    action: &serde_json::Value,
    cwd: &Path,
    danger_key: Option<&str>,
    requested_write_roots: &[String],
    git_status: Option<&ReviewGitStatus>,
) -> String {
    let payload = serde_json::json!({
        "session_id": session_id,
        "agent_id": agent_id,
        "cwd": cwd.display().to_string(),
        "tool": tool,
        "detail": truncate_end(detail, 4_000),
        "action": compact_pending_action(action),
        "danger_key": danger_key,
        "requested_write_roots": requested_write_roots,
        "git_status": git_status,
    });
    format!(
        "<pending_action>\n{}\n</pending_action>",
        section_json(&payload)
    )
}

/// Serialize `value` to JSON and escape `<` before our XML-like section tags
/// so untrusted strings cannot break out of `<environment>`,
/// `<project_instructions>`, `<history>`, or `<pending_action>`.
pub(crate) fn section_json<T: Serialize + ?Sized>(value: &T) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    escape_section_tags(&raw)
}

fn escape_section_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &raw[i + 1..];
            let trimmed = rest.strip_prefix('/').unwrap_or(rest);
            let lower_prefix: String = trimmed
                .chars()
                .take(24)
                .map(|c| c.to_ascii_lowercase())
                .collect();
            let matches_tag = [
                "environment",
                "project_instructions",
                "history",
                "pending_action",
            ]
            .iter()
            .any(|tag| {
                lower_prefix.starts_with(tag)
                    && lower_prefix
                        .as_bytes()
                        .get(tag.len())
                        .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
            });
            if matches_tag {
                out.push_str("\\u003c");
                i += 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn budget_history_lines(entries: &[&ReviewEvidenceEntry], max_chars: usize) -> Vec<String> {
    let serialized: Vec<(bool, String)> = entries
        .iter()
        .map(|entry| {
            let is_constraint = matches!(
                entry,
                ReviewEvidenceEntry::Instruction {
                    role: EvidenceRole::Constraint,
                    ..
                }
            );
            (is_constraint, section_json(entry))
        })
        .collect();
    let total: usize = serialized.iter().map(|(_, s)| s.len() + 1).sum();
    if total <= max_chars {
        return serialized.into_iter().map(|(_, s)| s).collect();
    }

    // Keep the most recent entries up to budget, plus the first compaction
    // constraint if it would otherwise fall off.
    let first_constraint_ix = serialized.iter().position(|(is_c, _)| *is_c);
    let mut kept_indices = Vec::new();
    let mut used = 0usize;
    if let Some(ix) = first_constraint_ix {
        used += serialized[ix].1.len() + 1;
    }
    for ix in (0..serialized.len()).rev() {
        if Some(ix) == first_constraint_ix {
            continue;
        }
        let cost = serialized[ix].1.len() + 1;
        if used + cost > max_chars && !kept_indices.is_empty() {
            break;
        }
        used += cost;
        kept_indices.push(ix);
    }
    if let Some(ix) = first_constraint_ix {
        kept_indices.push(ix);
    }
    kept_indices.sort_unstable();
    let omitted = serialized.len().saturating_sub(kept_indices.len());
    let mut out = Vec::with_capacity(kept_indices.len() + usize::from(omitted > 0));
    if omitted > 0 {
        out.push(section_json(&serde_json::json!({
            "kind": "truncation-note",
            "role": EvidenceRole::Fact,
            "omitted_entries": omitted,
        })));
    }
    for ix in kept_indices {
        out.push(serialized[ix].1.clone());
    }
    out
}

fn preceding_assistant_tail(
    history: &[ChatMsg],
    user_index: usize,
    human_indices: &HashSet<usize>,
) -> Option<String> {
    for cursor in (0..user_index).rev() {
        let msg = &history[cursor];
        if msg.role == "assistant" {
            let text = msg.content.as_deref().unwrap_or("").trim();
            if text.is_empty() {
                return None;
            }
            return Some(truncate_start(text, REPLY_TO_MAX_CHARS));
        }
        if msg.role == "user" && human_indices.contains(&cursor) {
            return None;
        }
    }
    None
}

fn is_system_notification_or_hook(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<system-reminder>")
        || trimmed.starts_with("<task-notification>")
        || trimmed.starts_with("<hook-context>")
}

fn is_approval_free_read_tool(name: &str) -> bool {
    APPROVAL_FREE_READ_TOOLS.contains(&name)
}

fn answered_question_entry(arguments: &str, result: &ChatMsg) -> Option<ReviewEvidenceEntry> {
    if result.is_error || result.stopped {
        return None;
    }
    let answer_raw = result.content.as_deref()?.trim();
    if !answer_raw.starts_with("The user answered:") {
        return None;
    }
    let parsed_args: serde_json::Value = serde_json::from_str(arguments).ok()?;
    let questions = parsed_args.get("questions")?.clone();
    Some(ReviewEvidenceEntry::Question {
        role: EvidenceRole::HumanInstruction,
        questions,
        answer: truncate_end(answer_raw, ENTRY_TEXT_MAX_CHARS),
    })
}

fn compact_tool_arguments(tool_name: &str, raw_args: &str) -> serde_json::Value {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(raw_args) else {
        return serde_json::Value::String(truncate_end(raw_args, HISTORY_ARGS_MAX_CHARS));
    };
    if let Some(obj) = value.as_object_mut() {
        for field in ["old_string", "new_string", "content", "code", "patch"] {
            if let Some(val) = obj.get_mut(field)
                && let Some(text) = val.as_str()
                && text.chars().count() > HISTORY_FIELD_MAX_CHARS
            {
                *val = serde_json::Value::String(truncate_end(text, HISTORY_FIELD_MAX_CHARS));
            }
        }
        if tool_name == "Edit"
            && let Some(edits) = obj.get_mut("edits").and_then(|v| v.as_array_mut())
        {
            for item in edits {
                if let Some(item_obj) = item.as_object_mut() {
                    for field in ["old_string", "new_string"] {
                        if let Some(val) = item_obj.get_mut(field)
                            && let Some(text) = val.as_str()
                            && text.chars().count() > HISTORY_FIELD_MAX_CHARS
                        {
                            *val = serde_json::Value::String(truncate_end(
                                text,
                                HISTORY_FIELD_MAX_CHARS,
                            ));
                        }
                    }
                }
            }
        }
    }
    let rendered = serde_json::to_string(&value).unwrap_or_default();
    if rendered.chars().count() > HISTORY_ARGS_MAX_CHARS {
        return serde_json::Value::String(truncate_end(&rendered, HISTORY_ARGS_MAX_CHARS));
    }
    value
}

fn compact_pending_action(action: &serde_json::Value) -> serde_json::Value {
    let raw = serde_json::to_string(action).unwrap_or_default();
    if raw.chars().count() <= 8_000 {
        return action.clone();
    }
    let mut cloned = action.clone();
    if let Some(obj) = cloned.as_object_mut() {
        for field in ["content", "old_string", "new_string", "code", "patch"] {
            if let Some(val) = obj.get_mut(field)
                && let Some(text) = val.as_str()
                && text.chars().count() > 3_000
            {
                *val = serde_json::Value::String(truncate_end(text, 3_000));
            }
        }
    }
    cloned
}

fn truncate_end(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn truncate_start(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let skip = total - max_chars;
    let mut out = String::from("…");
    out.extend(text.chars().skip(skip));
    out
}
