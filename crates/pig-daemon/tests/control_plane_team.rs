use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::store::Store;
use pig_daemon::team::TeamManager;
use pig_daemon::{DaemonClient, DaemonConfig, DaemonMessage, serve_with_ready};
use pig_protocol::{
    Assignment, AssignmentEvent, AssignmentKind, AssignmentStatus, ControlPlaneLimits, Event,
    ExecMode, Op, TeamChannel, TeamMessage, TeamMessageSearchHit, TeamSendOutcome, TeamSenderKind,
    TeamStepKind, TeamStepStatus, TeamStreamUpdate, Task, TaskStatus, TeamWorkspaceBinding,
};
use pig_provider::mock;
use serde_json::{Value, json};

fn temp_root(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn call_rpc(
    client: &DaemonClient,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let request_id = format!("req-{}", uuid::Uuid::new_v4().simple());
    client
        .send_rpc(request_id.clone(), method.to_string(), params)
        .map_err(|error| error.to_string())?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("timed out waiting for RPC `{method}`"));
        }
        let msg = tokio::time::timeout(remaining, client.recv())
            .await
            .map_err(|_| format!("timed out waiting for RPC `{method}`"))?
            .map_err(|error| error.to_string())?;
        if let DaemonMessage::RpcResult { id, result, error } = msg
            && id == request_id
        {
            return match error {
                Some(err) => Err(err),
                None => Ok(result.unwrap_or(Value::Null)),
            };
        }
    }
}

#[test]
fn assignment_restart_recovery_never_replays_external_side_effect() {
    let root = temp_root("pig-assignment-recovery");
    let mut store = Store::open(&root).expect("open store");
    let now = 1_700_000_000_000_u64;

    let mut side_effect = Assignment {
        assignment_id: "asgn-side-effect".to_string(),
        kind: AssignmentKind::ChannelMemberTurn,
        parent_assignment_id: None,
        channel_id: Some("ch-ops".to_string()),
        device_id: None,
        target_session_id: Some("sess-1".to_string()),
        source_bot_id: None,
        target_bot_id: Some("pig-architect".to_string()),
        prompt: "Deploy build".to_string(),
        status: AssignmentStatus::Queued,
        depth: 0,
        hop: 1,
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
    store
        .create_assignment(&side_effect, "queued by test")
        .expect("create side_effect assignment");
    side_effect = store
        .transition_assignment(
            &side_effect.assignment_id,
            AssignmentStatus::Running,
            now + 10,
            "turn started",
            |_| {},
        )
        .expect("transition running");
    store
        .mark_assignment_external_side_effect(&side_effect.assignment_id, now + 20, "git push")
        .expect("mark side effect");

    let safe_turn = Assignment {
        assignment_id: "asgn-read-only".to_string(),
        kind: AssignmentKind::ControlPlaneDispatch,
        parent_assignment_id: None,
        channel_id: None,
        device_id: None,
        target_session_id: Some("sess-2".to_string()),
        source_bot_id: Some("pig-orchestrator".to_string()),
        target_bot_id: Some("pig-architect".to_string()),
        prompt: "Review diff".to_string(),
        status: AssignmentStatus::Queued,
        depth: 1,
        hop: 0,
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
    store
        .create_assignment(&safe_turn, "queued by test")
        .expect("create read-only assignment");
    store
        .transition_assignment(
            &safe_turn.assignment_id,
            AssignmentStatus::Running,
            now + 15,
            "turn started",
            |_| {},
        )
        .expect("transition running");

    let recovered = store.recover_interrupted_assignments(now + 100);
    assert_eq!(recovered.len(), 2);

    let after_side = store
        .get_assignment("asgn-side-effect")
        .expect("get side_effect");
    assert_eq!(after_side.status, AssignmentStatus::Failed);
    assert!(after_side.has_external_side_effect);
    assert!(
        after_side
            .error
            .as_deref()
            .unwrap_or("")
            .contains("irreversible external side effect"),
        "expected explicit non-replay explanation, got: {:?}",
        after_side.error
    );

    let after_safe = store
        .get_assignment("asgn-read-only")
        .expect("get read-only");
    assert_eq!(after_safe.status, AssignmentStatus::Failed);
    assert!(!after_safe.has_external_side_effect);

    let events: Vec<AssignmentEvent> = store.list_assignment_events("asgn-side-effect");
    assert!(events.len() >= 3, "expected full append-only audit log");
    assert_eq!(events.last().unwrap().to_status, AssignmentStatus::Failed);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn team_channel_mention_handoff_hop_limit_and_task_board() {
    let root = temp_root("pig-team-handoff");
    let data_dir = root.join("data");
    let workspace_dir = root.join("workspace");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    std::fs::create_dir_all(&workspace_dir).expect("workspace dir");

    let (ops_tx, ops_rx) = async_channel::unbounded::<Op>();
    let manager = TeamManager::new(data_dir.clone(), ops_tx);

    // Reject binding Pig Code's internal data directory as a channel workspace.
    let bad = manager
        .upsert_channel(TeamChannel {
            channel_id: "ch-bad".to_string(),
            name: "Bad".to_string(),
            description: String::new(),
            member_bot_ids: vec!["pig-architect".to_string()],
            lead_bot_id: None,
            workspaces: vec![TeamWorkspaceBinding {
                device_id: None,
                cwd: data_dir.display().to_string(),
            }],
            shared_memory_scope: String::new(),
            max_mention_hops: 2,
            max_turns_per_trigger: 4,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await;
    assert!(bad.is_err(), "data_dir must be rejected as a channel workspace");

    let channel = manager
        .upsert_channel(TeamChannel {
            channel_id: "ch-release".to_string(),
            name: "Release War Room".to_string(),
            description: "Coordinate coding and architecture review.".to_string(),
            member_bot_ids: vec!["pig-orchestrator".to_string(), "pig-architect".to_string()],
            lead_bot_id: None,
            workspaces: vec![TeamWorkspaceBinding {
                device_id: None,
                cwd: workspace_dir.display().to_string(),
            }],
            shared_memory_scope: String::new(),
            max_mention_hops: 2,
            max_turns_per_trigger: 6,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("upsert channel");
    assert!(!channel.shared_memory_scope.is_empty());

    // Seed a shared task on the board so the Bot can update it via [TASK_UPDATE: ...].
    manager
        .upsert_task(Task {
            task_id: "t1".to_string(),
            channel_id: "ch-release".to_string(),
            number: 0,
            title: "Ship checklist".to_string(),
            description: "Complete release checklist items".to_string(),
            assignee_bot_id: Some("pig-orchestrator".to_string()),
            status: TaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
            depends_on: Vec::new(),
            parent_task_id: None,
            thread_id: None,
            execution_mode: Default::default(),
            base_branch: None,
            worktree_id: None,
            workspace_cwd: None,
            active_session_id: None,
            attachments: Vec::new(),
            creator_name: Some("User".to_string()),
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("seed task t1");

    let sim_manager = manager.clone();
    let sim_rx = ops_rx.clone();
    let turn_counter = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let sim_turns = turn_counter.clone();
    let sim_task = tokio::spawn(async move {
        let mut session_seq = 0_u32;
        let mut session_bots = std::collections::HashMap::<String, String>::new();
        while let Ok(op) = sim_rx.recv().await {
            match op {
                Op::NewSession { bot_id, channel_id, .. } => {
                    session_seq += 1;
                    let sid = format!("team-sess-{session_seq}");
                    if let Some(bid) = bot_id.clone() {
                        session_bots.insert(sid.clone(), bid);
                    }
                    sim_manager.handle_core_event(&Event::SessionConfigured {
                        session_id: sid,
                        cwd: PathBuf::new(),
                        model: "mock-model".to_string(),
                        provider_name: "Mock".to_string(),
                        provider_id: None,
                        model_id: None,
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id,
                        global: false,
                        remote_device_id: None,
                        channel_id,
                    });
                }
                Op::OpenSession { session_id } => {
                    let bid = session_bots.get(&session_id).cloned();
                    sim_manager.handle_core_event(&Event::SessionConfigured {
                        session_id: session_id.clone(),
                        cwd: PathBuf::new(),
                        model: "mock-model".to_string(),
                        provider_name: "Mock".to_string(),
                        provider_id: None,
                        model_id: None,
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: bid,
                        global: false,
                        remote_device_id: None,
                        channel_id: Some("ch-release".to_string()),
                    });
                    sim_manager.handle_core_event(&Event::SessionReplayComplete { session_id });
                }
                Op::SendMessage { session_id, .. } => {
                    let turn_count = sim_turns.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let bot = session_bots
                        .get(&session_id)
                        .cloned()
                        .unwrap_or_default();
                    let reply = match (bot.as_str(), turn_count) {
                        ("pig-orchestrator", 1) => {
                            "Implemented release checklist.\n[TASK_UPDATE: id=t1 status=done summary=All checks passed]\n@pig-architect please review."
                        }
                        ("pig-architect", 2) => {
                            "Reviewed checklist; one tweak needed. @pig-orchestrator please verify."
                        }
                        ("pig-orchestrator", 3) => {
                            // Hop 2 -> mentions @pig-architect again, which must hit max_mention_hops=2 and halt!
                            "Verified tweak. @pig-architect final signoff?"
                        }
                        _ => "Unexpected turn beyond hop limit!",
                    };
                    sim_manager.handle_core_event(&Event::TextDone {
                        session_id: session_id.clone(),
                        item_id: format!("item-{turn_count}"),
                        full_text: reply.to_string(),
                    });
                    sim_manager.handle_core_event(&Event::TurnComplete {
                        session_id,
                        duration_ms: 5,
                        stats: None,
                        finish_reason: None,
                        run: None,
                    });
                }
                _ => {}
            }
        }
    });

    let outcome: TeamSendOutcome = manager
        .send_human_message(
            "ch-release".to_string(),
            "@pig-orchestrator please complete the release checklist".to_string(),
        )
        .await
        .expect("send human message");

    assert_eq!(outcome.bot_messages.len(), 3, "expected hop 0 + hop 1 + hop 2");
    assert_eq!(outcome.bot_messages[0].sender_id, "pig-orchestrator");
    assert_eq!(outcome.bot_messages[1].sender_id, "pig-architect");
    assert_eq!(outcome.bot_messages[2].sender_id, "pig-orchestrator");
    assert!(
        outcome
            .halted_reason
            .as_deref()
            .unwrap_or("")
            .contains("hop limit"),
        "expected deterministic hop-limit halted_reason, got: {:?}",
        outcome.halted_reason
    );

    // Verify a System notice was appended to channel messages.
    let all_messages = manager
        .list_messages("ch-release".to_string(), 50)
        .await
        .expect("list messages");
    assert!(
        all_messages
            .iter()
            .any(|m| m.sender_kind == TeamSenderKind::System && m.content.contains("hop limit")),
        "expected System notice in channel transcript"
    );

    // Verify Shared Task Board captured [TASK_UPDATE: id=t1 status=done ...] and auto-numbered #1.
    let tasks: Vec<Task> = manager
        .list_tasks("ch-release".to_string())
        .await
        .expect("list tasks");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_id, "t1");
    assert_eq!(tasks[0].number, 1);
    assert_eq!(tasks[0].status, TaskStatus::Done);
    assert_eq!(tasks[0].title, "Ship checklist");
    assert_eq!(
        tasks[0].result_summary.as_deref(),
        Some("All checks passed")
    );

    // Verify monotonic numbering (#2, #3), cycle rejection, and System unlock notice when #2 reaches InReview.
    let task2 = manager
        .upsert_task(Task {
            task_id: "t2".to_string(),
            channel_id: "ch-release".to_string(),
            number: 0,
            title: "Run staging smoke".to_string(),
            description: String::new(),
            assignee_bot_id: Some("pig-orchestrator".to_string()),
            status: TaskStatus::InProgress,
            result_summary: None,
            assignment_id: None,
            depends_on: vec!["t1".to_string()],
            parent_task_id: None,
            thread_id: None,
            execution_mode: Default::default(),
            base_branch: None,
            worktree_id: None,
            workspace_cwd: None,
            active_session_id: None,
            attachments: Vec::new(),
            creator_name: None,
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create t2");
    assert_eq!(task2.number, 2);

    let task3 = manager
        .upsert_task(Task {
            task_id: "t3".to_string(),
            channel_id: "ch-release".to_string(),
            number: 0,
            title: "Tag production release".to_string(),
            description: String::new(),
            assignee_bot_id: Some("pig-architect".to_string()),
            status: TaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
            depends_on: vec!["t2".to_string()],
            parent_task_id: None,
            thread_id: None,
            execution_mode: Default::default(),
            base_branch: None,
            worktree_id: None,
            workspace_cwd: None,
            active_session_id: None,
            attachments: Vec::new(),
            creator_name: None,
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create t3");
    assert_eq!(task3.number, 3);

    // Adding cyclic dependency t2 -> t3 must be rejected.
    let mut cyclic = task2.clone();
    cyclic.depends_on.push("t3".to_string());
    assert!(
        manager.upsert_task(cyclic).await.is_err(),
        "cyclic depends_on must be rejected"
    );

    // Moving t2 to InReview satisfies t3's dependency and posts a System unlock notice.
    let mut review_t2 = task2.clone();
    review_t2.status = TaskStatus::InReview;
    review_t2.result_summary = Some("Staging green".to_string());
    let saved_t2 = manager.upsert_task(review_t2).await.expect("review t2");
    assert_eq!(saved_t2.status, TaskStatus::InReview);

    let messages_after_unlock = manager
        .list_messages("ch-release".to_string(), 60)
        .await
        .expect("list messages after unlock");
    assert!(
        messages_after_unlock.iter().any(|m| {
            m.sender_kind == TeamSenderKind::System
                && m.content.contains("#2")
                && m.content.contains("#3")
                && m.content.contains("unlocked")
        }),
        "expected System unlock notice for #3 when #2 reached in_review"
    );

    // Verify list_all_tasks, attachment upload/read, and issue comments with comment_count sync.
    let all_tasks = manager.list_all_tasks().await.expect("list_all_tasks");
    assert_eq!(all_tasks.len(), 3);

    let uploaded = manager
        .upload_task_attachment(
            "screenshot.png".to_string(),
            "image/png".to_string(),
            pig_utils::image::base64_encode(b"\x89PNG\r\n\x1a\nfake"),
        )
        .await
        .expect("upload attachment");
    assert_eq!(uploaded.kind, pig_protocol::TeamTaskAttachmentKind::Image);
    let data_url = manager
        .read_task_attachment_data_url(uploaded.path.clone(), Some(uploaded.mime.clone()))
        .await
        .expect("read data url");
    assert!(data_url.starts_with("data:image/png;base64,"));

    let comment = manager
        .add_task_comment(
            "t2".to_string(),
            "Looks great, verified staging logs.".to_string(),
            vec![uploaded],
            false,
            TeamSenderKind::Human,
        )
        .await
        .expect("add comment");
    let comments = manager
        .list_task_comments("t2".to_string())
        .await
        .expect("list comments");
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].author_kind, TeamSenderKind::System);
    assert!(comments[0].content.contains("Status changed: in_progress -> in_review"));
    assert_eq!(comments[1].comment_id, comment.comment_id);
    assert_eq!(comments[1].attachments.len(), 1);
    let refreshed_tasks = manager
        .list_tasks("ch-release".to_string())
        .await
        .expect("list refreshed tasks");
    let refreshed_t2 = refreshed_tasks
        .iter()
        .find(|t| t.task_id == "t2")
        .expect("t2 exists");
    assert_eq!(refreshed_t2.comment_count, 2);

    // Verify standalone / project-mode task (channel_id = "", workspace_cwd = Some, active_session_id = Some).
    let project_task = manager
        .upsert_task(Task {
            task_id: "proj-t1".to_string(),
            channel_id: String::new(),
            number: 0,
            title: "Refactor auth middleware".to_string(),
            description: "Standalone project task".to_string(),
            assignee_bot_id: None,
            status: TaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
            depends_on: Vec::new(),
            parent_task_id: None,
            thread_id: None,
            execution_mode: Default::default(),
            base_branch: None,
            worktree_id: None,
            workspace_cwd: Some(root.join("workspace").to_string_lossy().to_string()),
            active_session_id: Some("sess-proj-1".to_string()),
            attachments: Vec::new(),
            creator_name: Some("User".to_string()),
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create project task");
    assert_eq!(project_task.number, 1);
    assert!(project_task.channel_id.is_empty());
    assert_eq!(project_task.active_session_id.as_deref(), Some("sess-proj-1"));
    let all_with_proj = manager.list_all_tasks().await.expect("list_all_tasks with project");
    assert_eq!(all_with_proj.len(), 4);

    // Verify Assignments were recorded in SQLite.
    let assignments = manager
        .list_assignments(Some("ch-release".to_string()), 20)
        .await
        .expect("list assignments");
    assert_eq!(assignments.len(), 3);
    assert!(assignments.iter().all(|a| a.status == AssignmentStatus::Completed));

    sim_task.abort();
    assert_eq!(
        turn_counter.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "must not execute turns beyond hop limit"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn control_plane_and_team_rpcs_end_to_end_on_live_daemon() {
    let port = mock::start_mock_server();
    let root = temp_root("pig-cp-daemon");
    let workspace = root.join("workspace");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::create_dir_all(&data_dir).expect("data_dir");
    std::fs::write(workspace.join(mock::MOCK_FILE_NAME), mock::MOCK_FILE_CONTENT)
        .expect("fixture");

    let trusted_workspace = std::fs::canonicalize(&workspace).unwrap_or_else(|_| workspace.clone());
    let config_path = root.join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            r#"default_provider = "mock"
default_model = "mock-model"

[security]
trusted_projects = [{trusted:?}]

[memory]
enabled = true

[[providers]]
id = "mock"
name = "Mock"
base_url = "http://127.0.0.1:{port}/v1"
api_key = "mock-key"
api_format = "OpenAiChat"
enabled = true

[[providers.models]]
id = "mock-model"
context_window = 128000
max_output_tokens = 8192
"#,
            trusted = trusted_workspace.to_string_lossy()
        ),
    )
    .expect("config");

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let daemon_cfg = DaemonConfig {
        data_dir: data_dir.clone(),
        cwd: workspace.clone(),
        config_path: Some(config_path.clone()),
        selftest: true,
    };
    let daemon_task = tokio::spawn(async move { serve_with_ready(daemon_cfg, Some(ready_tx)).await });
    let endpoint = ready_rx.await.expect("daemon ready");

    let client = DaemonClient::connect(endpoint, None)
        .await
        .expect("connect daemon");

    // 1. Control-Plane discovery RPCs.
    let devices = call_rpc(&client, "control_plane.devices", json!({}))
        .await
        .expect("control_plane.devices");
    assert!(
        devices["devices"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "local device must be listed"
    );

    let workspaces_before = call_rpc(&client, "control_plane.workspaces", json!({}))
        .await
        .expect("control_plane.workspaces");
    assert!(
        workspaces_before["workspaces"]
            .as_array()
            .is_some_and(|arr| arr.is_empty()),
        "unregistered daemon launch directory must not be injected into workspaces"
    );

    Store::open(&data_dir)
        .expect("open store")
        .add_workspace(&workspace);
    let workspaces_after = call_rpc(&client, "control_plane.workspaces", json!({}))
        .await
        .expect("control_plane.workspaces after add_workspace");
    assert!(
        workspaces_after["workspaces"]
            .as_array()
            .is_some_and(|arr| arr.len() == 1),
        "explicitly registered project workspace should be listed"
    );

    // 2. Control-Plane session create + send + wait + read + stop + depth-limit guard.
    let created = call_rpc(
        &client,
        "control_plane.session_create",
        json!({
            "cwd": workspace.display().to_string(),
            "bot_id": "pig-architect",
            "title": "Orchestrated Worker"
        }),
    )
    .await
    .expect("session_create");
    let session_id = created["session_id"]
        .as_str()
        .expect("session_id")
        .to_string();

    // Exceeding max_dispatch_depth must be rejected.
    let limits = ControlPlaneLimits::default();
    let depth_err = call_rpc(
        &client,
        "control_plane.session_send",
        json!({
            "session_id": session_id,
            "content": "Recursive orchestration",
            "depth": limits.max_dispatch_depth + 1
        }),
    )
    .await;
    assert!(
        depth_err.is_err(),
        "depth > max_dispatch_depth must be rejected"
    );

    // Valid send + wait + read.
    let sent = call_rpc(
        &client,
        "control_plane.session_send",
        json!({
            "session_id": session_id,
            "content": "Say hello briefly.",
            "depth": 1
        }),
    )
    .await
    .expect("session_send");
    assert_eq!(sent["accepted"], true);
    assert!(sent["assignment_id"].as_str().is_some());

    let waited = call_rpc(
        &client,
        "control_plane.session_wait",
        json!({
            "session_id": session_id,
            "timeout_secs": 15
        }),
    )
    .await
    .expect("session_wait");
    assert_eq!(waited["status"], "completed");

    let transcript = call_rpc(
        &client,
        "control_plane.session_read",
        json!({
            "session_id": session_id,
            "limit": 10
        }),
    )
    .await
    .expect("session_read");
    assert!(
        transcript["messages"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "transcript should contain recent messages"
    );

    let stopped = call_rpc(
        &client,
        "control_plane.session_stop",
        json!({ "session_id": session_id }),
    )
    .await
    .expect("session_stop");
    assert_eq!(stopped["stopped"], true);

    // 3. Team Channel RPCs end-to-end.
    let ch: TeamChannel = serde_json::from_value(
        call_rpc(
            &client,
            "team.channel.upsert",
            json!({
                "channel": {
                    "channel_id": "ch-e2e",
                    "name": "Engineering Sync",
                    "description": "Multi-bot engineering channel",
                    "member_bot_ids": ["pig-orchestrator", "pig-architect"],
                    "workspaces": [{ "cwd": workspace.display().to_string() }],
                    "max_mention_hops": 3,
                    "max_turns_per_trigger": 6
                }
            }),
        )
        .await
        .expect("team.channel.upsert"),
    )
    .expect("parse channel");
    assert_eq!(ch.channel_id, "ch-e2e");

    let channels: Vec<TeamChannel> = serde_json::from_value(
        call_rpc(&client, "team.channel.list", json!({}))
            .await
            .expect("team.channel.list"),
    )
    .expect("parse channels");
    assert_eq!(channels.len(), 1);

    let task: Task = serde_json::from_value(
        call_rpc(
            &client,
            "task.upsert",
            json!({
                "task": {
                    "task_id": "task-1",
                    "channel_id": "ch-e2e",
                    "title": "Audit API surface",
                    "description": "Focus on RPC schema",
                    "status": "todo",
                    "assignee_bot_id": "pig-orchestrator"
                }
            }),
        )
        .await
        .expect("task.upsert"),
    )
    .expect("parse task");
    assert_eq!(task.status, TaskStatus::Todo);

    let send_out: TeamSendOutcome = serde_json::from_value(
        call_rpc(
            &client,
            "team.message.send",
            json!({
                "channel_id": "ch-e2e",
                "content": "@pig-orchestrator hello team!",
                "wait": true
            }),
        )
        .await
        .expect("team.message.send"),
    )
    .expect("parse send outcome");
    assert_eq!(send_out.human_message.sender_kind, TeamSenderKind::Human);
    assert!(!send_out.queued);
    assert!(
        !send_out.bot_messages.is_empty(),
        "expected @pig-orchestrator to respond"
    );

    let messages: Vec<TeamMessage> = serde_json::from_value(
        call_rpc(
            &client,
            "team.message.list",
            json!({ "channel_id": "ch-e2e", "limit": 50 }),
        )
        .await
        .expect("team.message.list"),
    )
    .expect("parse messages");
    assert!(messages.len() >= 2);

    let assignments: Vec<Assignment> = serde_json::from_value(
        call_rpc(
            &client,
            "assignment.list",
            json!({ "channel_id": "ch-e2e", "limit": 20 }),
        )
        .await
        .expect("assignment.list"),
    )
    .expect("parse assignments");
    assert!(!assignments.is_empty());

    let events: Vec<AssignmentEvent> = serde_json::from_value(
        call_rpc(
            &client,
            "assignment.events",
            json!({ "assignment_id": assignments[0].assignment_id }),
        )
        .await
        .expect("assignment.events"),
    )
    .expect("parse assignment events");
    assert!(!events.is_empty());

    let _ = call_rpc(
        &client,
        "task.delete",
        json!({ "task_id": "task-1" }),
    )
    .await
    .expect("task.delete");

    let _ = call_rpc(
        &client,
        "team.channel.delete",
        json!({ "channel_id": "ch-e2e" }),
    )
    .await
    .expect("team.channel.delete");

    drop(client);
    daemon_task.abort();
    let _ = std::fs::remove_dir_all(&root);
}

fn sse_frame(delta: Value, finish_reason: Option<&str>) -> String {
    let payload = json!({
        "id": "chatcmpl-cp-test",
        "object": "chat.completion.chunk",
        "model": "mock-model",
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason,
        }]
    });
    format!("data: {payload}\n\n")
}

async fn read_http_body(stream: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt as _;
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut header_end = None;
    let mut content_len = 0_usize;
    loop {
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let headers = String::from_utf8_lossy(&buf[..pos]);
            for line in headers.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            return String::from_utf8_lossy(&buf[end..end + content_len]).into_owned();
        }
    }
    String::new()
}

fn start_scripted_orchestrator_server(
    captured_tool_results: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> u16 {
    use tokio::io::AsyncWriteExt as _;
    let (port_tx, port_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("scripted mock rt");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind scripted mock");
            port_tx
                .send(listener.local_addr().expect("addr").port())
                .expect("send port");
            let created_bot_id = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let captured = captured_tool_results.clone();
                let bot_id_slot = created_bot_id.clone();
                tokio::spawn(async move {
                    let body = read_http_body(&mut stream).await;
                    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let tool_msgs: Vec<String> = req["messages"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|m| m["role"].as_str() == Some("tool"))
                        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
                        .collect();
                    *captured.lock().expect("capture lock") = tool_msgs.clone();

                    if tool_msgs.len() >= 3
                        && bot_id_slot.lock().expect("bot id lock").is_empty()
                        && let Ok(parsed) = serde_json::from_str::<Value>(&tool_msgs[2])
                        && let Some(id) = parsed["bot"]["bot_id"].as_str()
                    {
                        *bot_id_slot.lock().expect("bot id lock") = id.to_string();
                    }
                    let custom_bot_id = bot_id_slot.lock().expect("bot id lock").clone();

                    let mut sse = String::new();
                    match tool_msgs.len() {
                        0 => {
                            let calls = [
                                ("call_cp_1", "ControlPlaneDevicesList", json!({})),
                                ("call_cp_2", "ControlPlaneBotsList", json!({})),
                                (
                                    "call_cp_3",
                                    "ControlPlaneBotUpsert",
                                    json!({
                                        "name": "代码审查",
                                        "description": "Reviews PRs carefully",
                                        "system_prompt": "Focus on correctness and edge cases."
                                    }),
                                ),
                            ];
                            for (idx, (id, name, args)) in calls.iter().enumerate() {
                                sse.push_str(&sse_frame(
                                    json!({
                                        "tool_calls": [{
                                            "index": idx,
                                            "id": id,
                                            "type": "function",
                                            "function": {
                                                "name": name,
                                                "arguments": args.to_string(),
                                            }
                                        }]
                                    }),
                                    None,
                                ));
                            }
                            sse.push_str(&sse_frame(json!({}), Some("tool_calls")));
                        }
                        3 => {
                            let calls = [
                                (
                                    "call_cp_4",
                                    "ControlPlaneChannelUpsert",
                                    json!({
                                        "channel_id": "ch-orch-room",
                                        "name": "Review Room",
                                        "description": "Multi-bot review channel",
                                        "member_bot_ids": ["pig-architect", custom_bot_id]
                                    }),
                                ),
                                ("call_cp_5", "ControlPlaneChannelsList", json!({})),
                            ];
                            for (idx, (id, name, args)) in calls.iter().enumerate() {
                                sse.push_str(&sse_frame(
                                    json!({
                                        "tool_calls": [{
                                            "index": idx,
                                            "id": id,
                                            "type": "function",
                                            "function": {
                                                "name": name,
                                                "arguments": args.to_string(),
                                            }
                                        }]
                                    }),
                                    None,
                                ));
                            }
                            sse.push_str(&sse_frame(json!({}), Some("tool_calls")));
                        }
                        5 => {
                            let calls = [
                                (
                                    "call_cp_6",
                                    "ControlPlaneChannelDelete",
                                    json!({ "channel_id": "ch-orch-room" }),
                                ),
                                (
                                    "call_cp_7",
                                    "ControlPlaneBotDelete",
                                    json!({ "bot_id": custom_bot_id }),
                                ),
                                (
                                    "call_mem_8",
                                    "MemoryUpdate",
                                    json!({
                                        "action": "append",
                                        "topic": "control-plane-lessons",
                                        "text": "Always use ControlPlaneBotsList for authoritative bot inventory."
                                    }),
                                ),
                            ];
                            for (idx, (id, name, args)) in calls.iter().enumerate() {
                                sse.push_str(&sse_frame(
                                    json!({
                                        "tool_calls": [{
                                            "index": idx,
                                            "id": id,
                                            "type": "function",
                                            "function": {
                                                "name": name,
                                                "arguments": args.to_string(),
                                            }
                                        }]
                                    }),
                                    None,
                                ));
                            }
                            sse.push_str(&sse_frame(json!({}), Some("tool_calls")));
                        }
                        8 => {
                            sse.push_str(&sse_frame(
                                json!({
                                    "tool_calls": [{
                                        "index": 0,
                                        "id": "call_mem_9",
                                        "type": "function",
                                        "function": {
                                            "name": "MemorySearch",
                                            "arguments": json!({ "query": "ControlPlaneBotsList" }).to_string(),
                                        }
                                    }]
                                }),
                                None,
                            ));
                            sse.push_str(&sse_frame(json!({}), Some("tool_calls")));
                        }
                        _ => {
                            sse.push_str(&sse_frame(
                                json!({ "content": "Orchestrator verified all control-plane tools." }),
                                None,
                            ));
                            sse.push_str(&sse_frame(json!({}), Some("stop")));
                        }
                    }
                    sse.push_str("data: [DONE]\n\n");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
    });
    port_rx.recv().expect("scripted mock port")
}

#[tokio::test]
async fn orchestrator_session_executes_control_plane_bot_channel_and_remote_device_tools() {
    let captured_results = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let port = start_scripted_orchestrator_server(captured_results.clone());

    let root = temp_root("pig-orch-tools");
    let workspace = root.join("workspace");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::create_dir_all(&data_dir).expect("data_dir");

    let trusted_workspace = std::fs::canonicalize(&workspace).unwrap_or_else(|_| workspace.clone());
    let config_path = root.join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            r#"default_provider = "mock"
default_model = "mock-model"

[security]
trusted_projects = [{trusted:?}]

[memory]
enabled = true

[[providers]]
id = "mock"
name = "Mock"
base_url = "http://127.0.0.1:{port}/v1"
api_key = "mock-key"
api_format = "OpenAiChat"
enabled = true

[[providers.models]]
id = "mock-model"
context_window = 128000
max_output_tokens = 8192
"#,
            trusted = trusted_workspace.to_string_lossy()
        ),
    )
    .expect("config");

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let daemon_cfg = DaemonConfig {
        data_dir: data_dir.clone(),
        cwd: workspace.clone(),
        config_path: Some(config_path.clone()),
        selftest: true,
    };
    let daemon_task = tokio::spawn(async move { serve_with_ready(daemon_cfg, Some(ready_tx)).await });
    let endpoint = ready_rx.await.expect("daemon ready");

    let client = DaemonClient::connect(endpoint, None)
        .await
        .expect("connect daemon");

    // Configure an SSH remote device so ControlPlaneDevicesList must surface it too.
    let added_remote = call_rpc(
        &client,
        "remote_devices.add",
        json!({
            "name": "Staging Linux",
            "kind": "ssh",
            "host": "10.0.0.42",
            "username": "jin",
            "auto_connect": false
        }),
    )
    .await
    .expect("remote_devices.add");
    let remote_id = added_remote["id"].as_str().expect("remote id").to_string();

    // Create a real global Orchestrator session and drive a full LLM tool-call turn.
    let created = call_rpc(
        &client,
        "control_plane.session_create",
        json!({
            "cwd": "",
            "bot_id": "pig-orchestrator",
            "global": true
        }),
    )
    .await
    .expect("create orchestrator session");
    let orch_sid = created["session_id"]
        .as_str()
        .expect("orch session_id")
        .to_string();

    call_rpc(
        &client,
        "control_plane.session_send",
        json!({
            "session_id": orch_sid,
            "content": "Inspect devices/bots and test managing bots and channels.",
            "depth": 0
        }),
    )
    .await
    .expect("send to orchestrator");

    let waited = call_rpc(
        &client,
        "control_plane.session_wait",
        json!({
            "session_id": orch_sid,
            "timeout_secs": 30
        }),
    )
    .await
    .expect("wait for orchestrator");
    assert_eq!(waited["status"], "completed", "unexpected wait result: {waited}");
    assert!(
        waited["reply"]
            .as_str()
            .unwrap_or("")
            .contains("Orchestrator verified all control-plane tools."),
        "expected final reply, got: {waited}"
    );

    let results = captured_results.lock().expect("captured results").clone();
    assert_eq!(results.len(), 9, "expected all 9 tool results: {results:?}");

    let r0: Value = serde_json::from_str(&results[0]).expect("devices json");
    let devices = r0["devices"].as_array().expect("devices array");
    assert!(
        devices.iter().any(|d| d["local"] == true),
        "expected local host in ControlPlaneDevicesList: {r0}"
    );
    assert!(
        devices
            .iter()
            .any(|d| d["device_id"].as_str() == Some(remote_id.as_str())
                && d["transport"].as_str() == Some("ssh")
                && d["name"].as_str() == Some("Staging Linux")),
        "expected configured SSH remote device in ControlPlaneDevicesList: {r0}"
    );

    let r1: Value = serde_json::from_str(&results[1]).expect("bots json");
    let bots = r1["bots"].as_array().expect("bots array");
    assert!(
        bots.iter()
            .any(|b| b["bot_id"].as_str() == Some("pig-orchestrator")),
        "expected builtin orchestrator in ControlPlaneBotsList: {r1}"
    );

    let r2: Value = serde_json::from_str(&results[2]).expect("bot upsert json");
    assert_eq!(r2["bot"]["name"].as_str(), Some("代码审查"));
    let created_bot_id = r2["bot"]["bot_id"].as_str().expect("created bot_id");
    assert!(
        created_bot_id.starts_with("bot-"),
        "expected derived slug for non-ASCII name, got: {created_bot_id}"
    );

    let r3: Value = serde_json::from_str(&results[3]).expect("channel upsert json");
    assert_eq!(r3["channel"]["channel_id"].as_str(), Some("ch-orch-room"));
    assert_eq!(
        r3["channel"]["member_bot_ids"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );

    let r4: Value = serde_json::from_str(&results[4]).expect("channels list json");
    assert!(
        r4["channels"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|c| c["channel_id"] == "ch-orch-room")),
        "expected ch-orch-room in ControlPlaneChannelsList: {r4}"
    );

    let r5: Value = serde_json::from_str(&results[5]).expect("channel delete json");
    assert_eq!(r5["deleted"], true);

    let r6: Value = serde_json::from_str(&results[6]).expect("bot delete json");
    assert_eq!(r6["deleted"], true);

    let r7: Value = serde_json::from_str(&results[7]).expect("memory update json");
    assert_eq!(r7["scope"], "bot");
    assert_eq!(r7["file"], "control-plane-lessons.md");

    let r8: Value = serde_json::from_str(&results[8]).expect("memory search json");
    assert!(
        r8["matches"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "expected MemorySearch hit for newly written lesson: {r8}"
    );

    drop(client);
    daemon_task.abort();
    let _ = std::fs::remove_dir_all(&root);
}

fn start_scripted_team_process_server(readme_path: String) -> u16 {
    use tokio::io::AsyncWriteExt as _;
    let (port_tx, port_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("scripted team process rt");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind scripted team process mock");
            port_tx
                .send(listener.local_addr().expect("addr").port())
                .expect("send port");
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let readme = readme_path.clone();
                tokio::spawn(async move {
                    let body = read_http_body(&mut stream).await;
                    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let tool_msgs = req["messages"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|m| m["role"].as_str() == Some("tool"))
                        .count();
                    let mut sse = String::new();
                    if tool_msgs == 0 {
                        sse.push_str(&sse_frame(
                            json!({ "reasoning_content": "Let me inspect README.md before replying." }),
                            None,
                        ));
                        sse.push_str(&sse_frame(
                            json!({
                                "tool_calls": [{
                                    "index": 0,
                                    "id": "call_read_readme",
                                    "type": "function",
                                    "function": {
                                        "name": "Read",
                                        "arguments": json!({ "path": readme }).to_string(),
                                    }
                                }]
                            }),
                            None,
                        ));
                        sse.push_str(&sse_frame(json!({}), Some("tool_calls")));
                    } else {
                        sse.push_str(&sse_frame(
                            json!({ "content": "Checked README and everything looks good." }),
                            None,
                        ));
                        sse.push_str(&sse_frame(json!({}), Some("stop")));
                    }
                    sse.push_str("data: [DONE]\n\n");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
    });
    port_rx.recv().expect("scripted team process port")
}

#[tokio::test]
async fn team_channel_captures_and_persists_bot_reasoning_and_tool_steps() {
    let root = temp_root("pig-team-process");
    let workspace = root.join("workspace");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&workspace).expect("create workspace");
    std::fs::create_dir_all(&data_dir).expect("create data_dir");
    let readme_path = workspace.join("README.md");
    std::fs::write(
        &readme_path,
        "Hello team process trace\ntoken=sk-proj-TEAMSECRET1234567890ABCDEF\n",
    )
    .expect("write README.md");

    let trusted_workspace = std::fs::canonicalize(&workspace).unwrap_or_else(|_| workspace.clone());
    let mock_port = start_scripted_team_process_server(readme_path.display().to_string());
    let config_path = root.join("config.toml");
    let config_toml = format!(
        r#"default_provider = "mock"
default_model = "mock-model"

[security]
trusted_projects = [{trusted:?}]

[[providers]]
id = "mock"
name = "Mock"
api_format = "OpenAiChat"
base_url = "http://127.0.0.1:{mock_port}/v1"
api_key = "test-key"
enabled = true

[[providers.models]]
id = "mock-model"
context_window = 128000
max_output_tokens = 4096
"#,
        trusted = trusted_workspace.to_string_lossy()
    );
    std::fs::write(&config_path, config_toml).expect("write config.toml");

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let cfg = DaemonConfig {
        data_dir: data_dir.clone(),
        cwd: workspace.clone(),
        config_path: Some(config_path),
        selftest: true,
    };
    let daemon_task = tokio::spawn(async move {
        let _ = serve_with_ready(cfg, Some(ready_tx)).await;
    });
    let endpoint = ready_rx.await.expect("daemon ready");
    let client = DaemonClient::connect(endpoint, None)
        .await
        .expect("connect daemon");

    call_rpc(
        &client,
        "team.channel.upsert",
        json!({
            "channel": {
                "channel_id": "ch-trace",
                "name": "Trace Room",
                "description": "Verify process step capture",
                "member_bot_ids": ["pig-architect"],
                "workspaces": [{ "cwd": workspace.display().to_string() }]
            }
        }),
    )
    .await
    .expect("team.channel.upsert");

    // Send message and collect live TeamStream frames until RPC resolves.
    let request_id = format!("req-{}", uuid::Uuid::new_v4().simple());
    client
        .send_rpc(
            request_id.clone(),
            "team.message.send".to_string(),
            json!({
                "channel_id": "ch-trace",
                "content": "@pig-architect please read README.md",
                "wait": true
            }),
        )
        .expect("send team.message.send");

    let mut stream_frames: Vec<TeamStreamUpdate> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let outcome: TeamSendOutcome = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for team.message.send");
        let msg = tokio::time::timeout(remaining, client.recv())
            .await
            .expect("recv timeout")
            .expect("recv msg");
        match msg {
            DaemonMessage::TeamStream(update) if update.channel_id == "ch-trace" => {
                stream_frames.push(update);
            }
            DaemonMessage::RpcResult { id, result, error } if id == request_id => {
                assert!(error.is_none(), "RPC failed: {error:?}");
                break serde_json::from_value(result.expect("rpc result")).expect("parse outcome");
            }
            _ => {}
        }
    };

    assert!(
        stream_frames
            .iter()
            .any(|f| f.running && f.started_at_ms.is_some() && !f.steps.is_empty()),
        "expected live TeamStream frames with captured steps, got: {stream_frames:?}"
    );

    assert_eq!(outcome.bot_messages.len(), 1, "unexpected outcome: {outcome:?}");
    let bot_msg = &outcome.bot_messages[0];
    assert!(
        bot_msg.content.contains("Checked README"),
        "unexpected bot content: {}",
        bot_msg.content
    );
    assert!(bot_msg.duration_ms.is_some(), "expected persisted turn duration_ms");
    let reasoning = bot_msg
        .steps
        .iter()
        .find(|s| s.kind == TeamStepKind::Reasoning)
        .expect("expected reasoning step");
    assert_eq!(reasoning.status, TeamStepStatus::Done);
    assert!(reasoning.detail.contains("Let me inspect README.md"));

    let read_step = bot_msg
        .steps
        .iter()
        .find(|s| s.kind == TeamStepKind::Tool && s.tool == "Read")
        .expect("expected Read tool step");
    assert_eq!(read_step.status, TeamStepStatus::Done);
    assert!(read_step.duration_ms.is_some());
    assert!(
        read_step.output.contains("Hello team process trace"),
        "expected README preview in tool output: {}",
        read_step.output
    );
    assert!(
        !read_step.output.contains("TEAMSECRET1234567890ABCDEF"),
        "expected secrets to be redacted from persisted step output: {}",
        read_step.output
    );

    // Reload from SQLite via team.message.list and ensure steps survive persistence.
    let listed: Vec<TeamMessage> = serde_json::from_value(
        call_rpc(
            &client,
            "team.message.list",
            json!({ "channel_id": "ch-trace", "limit": 20 }),
        )
        .await
        .expect("team.message.list"),
    )
    .expect("parse listed messages");
    let reloaded = listed
        .iter()
        .find(|m| m.message_id == bot_msg.message_id)
        .expect("reloaded bot message");
    assert_eq!(reloaded.steps, bot_msg.steps);
    assert_eq!(reloaded.duration_ms, bot_msg.duration_ms);

    // Verify full-text search across Team Channel messages via team.message.search RPC.
    let search_hits: Vec<TeamMessageSearchHit> = serde_json::from_value(
        call_rpc(
            &client,
            "team.message.search",
            json!({ "query": "Checked README", "limit": 10 }),
        )
        .await
        .expect("team.message.search"),
    )
    .expect("parse search hits");
    assert_eq!(search_hits.len(), 1, "expected 1 hit, got: {search_hits:?}");
    assert_eq!(search_hits[0].channel_id, "ch-trace");
    assert_eq!(search_hits[0].message_id, bot_msg.message_id);
    assert_eq!(search_hits[0].hit, "Checked README");

    let empty_hits: Vec<TeamMessageSearchHit> = serde_json::from_value(
        call_rpc(
            &client,
            "team.message.search",
            json!({ "query": "nonexistent-needle-xyz", "limit": 10 }),
        )
        .await
        .expect("team.message.search empty"),
    )
    .expect("parse empty search hits");
    assert!(empty_hits.is_empty());

    // Verify team.memory.inspect / save (with secret redaction) / delete RPCs.
    let initial_mem: pig_protocol::BotMemoryInspection = serde_json::from_value(
        call_rpc(&client, "team.memory.inspect", json!({ "channel_id": "ch-trace" }))
            .await
            .expect("team.memory.inspect"),
    )
    .expect("parse initial team memory");
    assert!(initial_mem.files.iter().any(|f| f.path == "MEMORY.md"));

    let save_res = call_rpc(
        &client,
        "team.memory.save",
        json!({
            "channel_id": "ch-trace",
            "path": "decisions.md",
            "content": "# Team Decisions\n- Use virtual lists\n- Token: sk-1234567890abcdefghijklmnop123456\n"
        }),
    )
    .await
    .expect("team.memory.save");
    assert!(
        save_res["redacted_count"].as_u64().unwrap_or(0) >= 1,
        "expected secret redaction in team.memory.save, got: {save_res}"
    );

    let after_save: pig_protocol::BotMemoryInspection = serde_json::from_value(
        call_rpc(&client, "team.memory.inspect", json!({ "channel_id": "ch-trace" }))
            .await
            .expect("team.memory.inspect after save"),
    )
    .expect("parse saved team memory");
    let note = after_save
        .files
        .iter()
        .find(|f| f.path == "decisions.md")
        .expect("decisions.md should exist");
    assert!(note.content.contains("Use virtual lists"));
    assert!(!note.content.contains("sk-1234567890abcdefghijklmnop123456"));

    let deleted: bool = serde_json::from_value(
        call_rpc(
            &client,
            "team.memory.delete",
            json!({ "channel_id": "ch-trace", "path": "decisions.md" }),
        )
        .await
        .expect("team.memory.delete"),
    )
    .expect("parse delete bool");
    assert!(deleted);

    let after_delete: pig_protocol::BotMemoryInspection = serde_json::from_value(
        call_rpc(&client, "team.memory.inspect", json!({ "channel_id": "ch-trace" }))
            .await
            .expect("team.memory.inspect after delete"),
    )
    .expect("parse team memory after delete");
    assert!(!after_delete.files.iter().any(|f| f.path == "decisions.md"));

    drop(client);
    daemon_task.abort();
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn task_worktree_lifecycle_derived_base_and_review_acceptance() {
    let root = temp_root("pig-task-worktree");
    let data_dir = root.join("data");
    let repo_dir = root.join("repo");
    std::fs::create_dir_all(&data_dir).expect("create data_dir");
    std::fs::create_dir_all(&repo_dir).expect("create repo_dir");

    let run_git = |cwd: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&repo_dir, &["init", "-b", "main"]);
    run_git(&repo_dir, &["config", "user.name", "Test User"]);
    run_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    run_git(&repo_dir, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo_dir.join("README.md"), "base\n").expect("write readme");
    run_git(&repo_dir, &["add", "."]);
    run_git(&repo_dir, &["commit", "-m", "initial"]);

    let (ops_tx, _ops_rx) = async_channel::unbounded::<Op>();
    let manager = TeamManager::new(data_dir.clone(), ops_tx);

    // 1. Create standalone worktree task #1 and prepare its isolated worktree.
    let t1 = manager
        .upsert_task(Task {
            task_id: "wt-t1".to_string(),
            channel_id: String::new(),
            number: 0,
            title: "Add feature A".to_string(),
            description: "Implement feature A in isolated worktree".to_string(),
            assignee_bot_id: None,
            status: TaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
            depends_on: Vec::new(),
            parent_task_id: None,
            thread_id: None,
            execution_mode: pig_protocol::TaskExecutionMode::Worktree,
            base_branch: None,
            worktree_id: None,
            workspace_cwd: Some(repo_dir.to_string_lossy().to_string()),
            active_session_id: None,
            attachments: Vec::new(),
            creator_name: Some("User".to_string()),
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create wt-t1");
    assert_eq!(t1.number, 1);

    let prep1 = manager
        .prepare_task_worktree("wt-t1".to_string(), None, None, Some("sess-1".to_string()), None)
        .await
        .expect("prepare wt-t1 worktree");
    assert_eq!(prep1["reused"], false);
    assert_eq!(prep1["status"]["worktree"]["branch"], "pig/task-1");
    let wt1_path = std::path::PathBuf::from(prep1["cwd"].as_str().expect("wt1 cwd"));
    std::fs::write(wt1_path.join("feature_a.txt"), "hello A\n").expect("write feature A");
    run_git(&wt1_path, &["add", "feature_a.txt"]);
    run_git(&wt1_path, &["commit", "-m", "feat: add feature A"]);

    let status1 = manager
        .get_task_worktree_status("wt-t1".to_string())
        .await
        .expect("status wt-t1")
        .expect("status present");
    assert_eq!(status1.commits_ahead, 1);
    assert!(status1.diff_files.iter().any(|f| f.path == "feature_a.txt"));

    let diff1 = manager
        .get_task_worktree_diff("wt-t1".to_string(), "feature_a.txt".to_string())
        .await
        .expect("diff wt-t1 feature_a.txt");
    assert_eq!(diff1.path, "feature_a.txt");
    assert_eq!(diff1.old_content.as_deref(), Some(""));
    assert_eq!(diff1.new_content.as_deref(), Some("hello A\n"));
    assert!(diff1.note.is_none());
    assert!(
        manager
            .get_task_worktree_diff("wt-t1".to_string(), "../escape.txt".to_string())
            .await
            .is_err(),
        "path traversal in task.worktree_diff must be rejected"
    );

    // Move #1 to in_review with an optional status note (not yet merged into main).
    let mut t1_review = serde_json::from_value::<Task>(prep1["task"].clone()).expect("t1 task");
    t1_review.status = TaskStatus::InReview;
    manager
        .upsert_task_with_note(t1_review, Some("Self-tested locally".to_string()))
        .await
        .expect("mark #1 in_review");
    let status_comments = manager
        .list_task_comments("wt-t1".to_string())
        .await
        .expect("list status change comments");
    assert!(
        status_comments
            .iter()
            .any(|c| c.content == "Status changed: todo -> in_review — Self-tested locally"),
        "expected status change system entry with note, got: {status_comments:?}"
    );

    // 2. Create task #2 depending on #1; prepare_task_worktree must derive base branch = pig/task-1.
    let t2 = manager
        .upsert_task(Task {
            task_id: "wt-t2".to_string(),
            channel_id: String::new(),
            number: 0,
            title: "Build feature B on A".to_string(),
            description: String::new(),
            assignee_bot_id: None,
            status: TaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
            depends_on: vec!["wt-t1".to_string()],
            parent_task_id: None,
            thread_id: None,
            execution_mode: pig_protocol::TaskExecutionMode::Worktree,
            base_branch: None,
            worktree_id: None,
            workspace_cwd: Some(repo_dir.to_string_lossy().to_string()),
            active_session_id: None,
            attachments: Vec::new(),
            creator_name: Some("User".to_string()),
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create wt-t2");
    assert_eq!(t2.number, 2);

    let prep2 = manager
        .prepare_task_worktree("wt-t2".to_string(), None, None, None, None)
        .await
        .expect("prepare wt-t2 worktree");
    assert_eq!(prep2["derived_base"], "pig/task-1");
    let wt2_path = std::path::PathBuf::from(prep2["cwd"].as_str().expect("wt2 cwd"));
    assert!(
        wt2_path.join("feature_a.txt").is_file(),
        "downstream worktree should branch from #1's unmerged branch"
    );
    std::fs::write(wt2_path.join("feature_b.txt"), "hello B\n").expect("write feature B");
    run_git(&wt2_path, &["add", "feature_b.txt"]);
    run_git(&wt2_path, &["commit", "-m", "feat: add feature B"]);

    // 3. Accept #1 with merge_and_cleanup -> feature_a.txt lands on main and #1's worktree is removed.
    let accept1 = manager
        .accept_task_review(
            "wt-t1".to_string(),
            "merge_and_cleanup".to_string(),
            Some("feat(task-#1): feature A".to_string()),
        )
        .await
        .expect("accept wt-t1 merge");
    assert_eq!(accept1["task"]["status"], "done");
    assert_eq!(accept1["worktree_removed"], true);
    assert!(repo_dir.join("feature_a.txt").is_file());
    assert!(!wt1_path.exists());

    // 4. Accept #2 with keep_branch -> clean worktree directory removed, branch pig/task-2 retained.
    let accept2 = manager
        .accept_task_review("wt-t2".to_string(), "keep_branch".to_string(), None)
        .await
        .expect("accept wt-t2 keep_branch");
    assert_eq!(accept2["task"]["status"], "done");
    assert_eq!(accept2["worktree_removed"], true);
    assert_eq!(accept2["branch_retained"], true);
    assert!(!wt2_path.exists());

    let branch_check = std::process::Command::new("git")
        .current_dir(&repo_dir)
        .args(["show-ref", "--verify", "--quiet", "refs/heads/pig/task-2"])
        .status()
        .expect("check retained branch");
    assert!(branch_check.success(), "pig/task-2 branch should remain retained");

    let comments1 = manager
        .list_task_comments("wt-t1".to_string())
        .await
        .expect("list wt-t1 comments");
    assert!(comments1.iter().any(|c| c.content.contains("pig/task-1")));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn channel_task_dispatch_isolated_session_milestone_cards_and_loop_guard() {
    let root = temp_root("pig-channel-task-linkage");
    let data_dir = root.join("data");
    let repo_dir = root.join("repo");
    std::fs::create_dir_all(&data_dir).expect("data_dir");
    std::fs::create_dir_all(&repo_dir).expect("repo_dir");

    let run_git = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&repo_dir, &["init"]);
    run_git(&repo_dir, &["config", "user.name", "Test"]);
    run_git(&repo_dir, &["config", "user.email", "test@example.com"]);
    run_git(&repo_dir, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo_dir.join("README.md"), "base\n").expect("write readme");
    run_git(&repo_dir, &["add", "."]);
    run_git(&repo_dir, &["commit", "-m", "initial"]);

    // Seed store with a Bot profile and a Team Channel bound to the Git repo.
    {
        let store = Store::open(&data_dir).expect("open store");
        let bot = pig_protocol::BotProfile {
            bot_id: "pig-coder".to_string(),
            name: "Pig Coder".to_string(),
            description: "Coder".to_string(),
            avatar: None,
            system_prompt: String::new(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            allowed_folders: Vec::new(),
            capabilities: pig_protocol::BotCapabilities::default(),
            skill_mode: pig_protocol::BotSkillMode::All,
            allowed_skills: Vec::new(),
            mcp_mode: pig_protocol::BotMcpMode::All,
            allowed_mcp_servers: Vec::new(),
            builtin: false,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.upsert_bot(&bot).expect("upsert bot");
    }

    let (ops_tx, ops_rx) = async_channel::unbounded::<Op>();
    let manager = TeamManager::new(data_dir.clone(), ops_tx);

    // Mock core event responder for Op::NewSession / Op::OpenSession / Op::SendMessage.
    let manager_bg = manager.clone();
    let data_dir_bg = data_dir.clone();
    let sent_messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let created_sessions = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, PathBuf)>::new()));
    let sent_bg = sent_messages.clone();
    let created_bg = created_sessions.clone();
    let responder = tokio::spawn(async move {
        let mut seq = 0u32;
        while let Ok(op) = ops_rx.recv().await {
            match op {
                Op::NewSession {
                    cwd,
                    bot_id,
                    channel_id,
                    global,
                    remote_device_id,
                    ..
                } => {
                    seq += 1;
                    let sid = format!("sess-task-{seq}");
                    if let Ok(store) = Store::open(&data_dir_bg) {
                        let meta = pig_protocol::SessionMeta {
                            id: sid.clone(),
                            title: String::new(),
                            title_source: pig_protocol::TitleSource::Seed,
                            cwd: cwd.clone(),
                            created_at: 1,
                            updated_at: 1,
                            pinned: false,
                            archived: false,
                            provider_id: None,
                            model_id: None,
                            reasoning_level: None,
                            permissions: ExecMode::Auto.permissions(),
                            plan_enabled: false,
                            bot_id: bot_id.clone(),
                            global,
                            remote_device_id,
                            channel_id: channel_id.clone(),
                            worktree_repo_root: None,
                            worktree_branch: None,
                        };
                        let _ = store.upsert_session(&meta);
                    }
                    created_bg.lock().unwrap().push((sid.clone(), cwd.clone()));
                    manager_bg.handle_core_event(&Event::SessionConfigured {
                        session_id: sid,
                        cwd,
                        model: "Mock".to_string(),
                        provider_name: "Mock".to_string(),
                        provider_id: Some("mock".to_string()),
                        model_id: Some("mock".to_string()),
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id,
                        global,
                        remote_device_id: None,
                        channel_id,
                    });
                }
                Op::OpenSession { session_id } => {
                    manager_bg.handle_core_event(&Event::SessionConfigured {
                        session_id,
                        cwd: PathBuf::new(),
                        model: "Mock".to_string(),
                        provider_name: "Mock".to_string(),
                        provider_id: Some("mock".to_string()),
                        model_id: Some("mock".to_string()),
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: Some("pig-coder".to_string()),
                        global: false,
                        remote_device_id: None,
                        channel_id: Some("ch-dev".to_string()),
                    });
                }
                Op::SendMessage {
                    session_id,
                    content,
                    ..
                } => {
                    sent_bg.lock().unwrap().push((session_id, content));
                }
                _ => {}
            }
        }
    });

    let channel = manager
        .upsert_channel(TeamChannel {
            channel_id: "ch-dev".to_string(),
            name: "Dev Channel".to_string(),
            description: String::new(),
            member_bot_ids: vec!["pig-architect".to_string()],
            lead_bot_id: Some("pig-coder".to_string()),
            workspaces: vec![TeamWorkspaceBinding {
                device_id: None,
                cwd: repo_dir.to_string_lossy().to_string(),
            }],
            shared_memory_scope: "team-ch-dev".to_string(),
            max_mention_hops: 2,
            max_turns_per_trigger: 4,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create channel");

    // 1. Creating a channel task posts a structured `created` milestone card to the channel.
    let task = manager
        .upsert_task(Task {
            task_id: "task-ch-1".to_string(),
            channel_id: channel.channel_id.clone(),
            number: 0,
            title: "Build isolated task dispatch".to_string(),
            description: "Implement dedicated session execution in worktree".to_string(),
            assignee_bot_id: Some("pig-orchestrator".to_string()),
            status: TaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
            depends_on: Vec::new(),
            parent_task_id: None,
            thread_id: None,
            execution_mode: pig_protocol::TaskExecutionMode::Worktree,
            base_branch: None,
            worktree_id: None,
            workspace_cwd: None,
            active_session_id: None,
            attachments: Vec::new(),
            creator_name: Some("User".to_string()),
            comment_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("create channel task");
    assert_eq!(task.number, 1);

    let msgs_after_create = manager
        .list_messages(channel.channel_id.clone(), 20)
        .await
        .expect("list messages");
    assert_eq!(msgs_after_create.len(), 1);
    let created_card = msgs_after_create[0]
        .task_card
        .as_ref()
        .expect("created milestone card");
    assert_eq!(created_card.task_id, "task-ch-1");
    assert_eq!(created_card.event, pig_protocol::TeamTaskCardEvent::Created);

    // 2. Group-chat Bot claims & starts the task via tool mutation -> auto-dispatches isolated worktree session!
    {
        let store = Store::open(&data_dir).expect("open store");
        let mut t = store.get_task("task-ch-1").expect("task exists");
        t.status = TaskStatus::InProgress;
        store.upsert_task(&t).expect("mark in_progress");
    }
    let dispatch_meta = manager
        .handle_task_tool_mutation(pig_core::control_plane::TaskToolMutation {
            task_id: "task-ch-1".to_string(),
            channel_id: channel.channel_id.clone(),
            caller_session_id: "sess-group-chat-1".to_string(),
            caller_bot_id: Some("pig-coder".to_string()),
            created: false,
            prev_status: Some(TaskStatus::Todo),
            new_status: TaskStatus::InProgress,
            auto_dispatch: true,
            force_dispatch: false,
            unlocked_task_ids: Vec::new(),
        })
        .await
        .expect("handle auto-dispatch")
        .expect("dispatch meta present");
    assert_eq!(dispatch_meta["dispatched"], true);
    let exec_sid = dispatch_meta["session_id"]
        .as_str()
        .expect("session_id")
        .to_string();
    assert_eq!(exec_sid, "sess-task-1");
    assert_eq!(dispatch_meta["branch"], "pig/task-1");
    assert!(dispatch_meta["hint"].as_str().unwrap_or("").contains("Do NOT duplicate"));

    // Verify dedicated session cwd points to the task worktree, NOT the primary repo!
    {
        let created = created_sessions.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_ne!(created[0].1, repo_dir);
        assert!(created[0].1.to_string_lossy().contains("task-1"));
    }
    // Verify group chat was NOT spammed with the task dispatch prompt!
    let msgs_after_dispatch = manager
        .list_messages(channel.channel_id.clone(), 20)
        .await
        .expect("list messages after dispatch");
    assert_eq!(
        msgs_after_dispatch.len(),
        1,
        "dispatching a channel task must not post raw prompt messages into group chat"
    );

    // 3. Dedicated execution session calls TaskUpdate -> loop guard prevents re-dispatch, and `in_review` posts a milestone card!
    {
        let store = Store::open(&data_dir).expect("open store");
        let mut t = store.get_task("task-ch-1").expect("task exists");
        t.status = TaskStatus::InReview;
        t.result_summary = Some("Implemented and tested cleanly.".to_string());
        store.upsert_task(&t).expect("mark in_review");
    }
    let review_meta = manager
        .handle_task_tool_mutation(pig_core::control_plane::TaskToolMutation {
            task_id: "task-ch-1".to_string(),
            channel_id: channel.channel_id.clone(),
            caller_session_id: exec_sid.clone(),
            caller_bot_id: Some("pig-coder".to_string()),
            created: false,
            prev_status: Some(TaskStatus::InProgress),
            new_status: TaskStatus::InReview,
            auto_dispatch: false,
            force_dispatch: false,
            unlocked_task_ids: Vec::new(),
        })
        .await
        .expect("handle in_review mutation");
    assert!(review_meta.is_none());
    assert_eq!(created_sessions.lock().unwrap().len(), 1);

    let msgs_after_review = manager
        .list_messages(channel.channel_id.clone(), 20)
        .await
        .expect("list messages after review");
    assert_eq!(msgs_after_review.len(), 2);
    let review_card = msgs_after_review[1]
        .task_card
        .as_ref()
        .expect("in_review milestone card");
    assert_eq!(review_card.event, pig_protocol::TeamTaskCardEvent::InReview);
    assert_eq!(
        review_card.summary.as_deref(),
        Some("Implemented and tested cleanly.")
    );

    // 4. Inline Diff Review feedback routes to the SAME dedicated active_session_id (no new session, no group chat spam).
    let fb_res = manager
        .dispatch_task(pig_daemon::team::TaskDispatchOptions {
            task_id: "task-ch-1".to_string(),
            force_handoff: false,
            resume_existing_session: true,
            feedback_note: Some("Please add edge case test for line 42.".to_string()),
            attachments: Vec::new(),
            keep_status: false,
            steer_if_running: true,
            repo_path: None,
            fallback_bot_id: None,
            permissions: None,
        })
        .await
        .expect("send feedback to task session");
    assert_eq!(fb_res["dispatched"], true);
    assert_eq!(fb_res["reused_session"], true);
    assert_eq!(fb_res["session_id"], exec_sid);
    assert_eq!(created_sessions.lock().unwrap().len(), 1);
    for _ in 0..50 {
        if sent_messages.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    {
        let sent = sent_messages.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].0, exec_sid);
        assert!(sent[1].1.contains("Please add edge case test for line 42."));
        assert!(sent[1].1.contains("kind=\"comment\""));
    }
    let msgs_after_feedback = manager
        .list_messages(channel.channel_id.clone(), 20)
        .await
        .expect("list messages after feedback");
    assert_eq!(msgs_after_feedback.len(), 2);

    // 5. Accepting the task posts a `done` milestone card.
    manager
        .accept_task_review("task-ch-1".to_string(), "keep_branch".to_string(), None)
        .await
        .expect("accept task review");
    let msgs_after_done = manager
        .list_messages(channel.channel_id.clone(), 20)
        .await
        .expect("list messages after done");
    assert_eq!(msgs_after_done.len(), 3);
    let done_card = msgs_after_done[2]
        .task_card
        .as_ref()
        .expect("done milestone card");
    assert_eq!(done_card.event, pig_protocol::TeamTaskCardEvent::Done);

    responder.abort();
    let _ = std::fs::remove_dir_all(&root);
}
