use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::store::Store;
use pig_daemon::team::TeamManager;
use pig_daemon::{DaemonClient, DaemonConfig, DaemonMessage, serve_with_ready};
use pig_protocol::{
    Assignment, AssignmentEvent, AssignmentKind, AssignmentStatus, ControlPlaneLimits, Event,
    ExecMode, Op, TeamChannel, TeamMessage, TeamSendOutcome, TeamSenderKind, TeamTask,
    TeamTaskStatus, TeamWorkspaceBinding,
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
        target_bot_id: Some("pig-coder".to_string()),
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
    std::fs::create_dir_all(&data_dir).expect("data dir");

    let (ops_tx, ops_rx) = async_channel::unbounded::<Op>();
    let manager = TeamManager::new(data_dir.clone(), ops_tx);

    let channel = manager
        .upsert_channel(TeamChannel {
            channel_id: "ch-release".to_string(),
            name: "Release War Room".to_string(),
            description: "Coordinate coding and architecture review.".to_string(),
            member_bot_ids: vec!["pig-coder".to_string(), "pig-architect".to_string()],
            workspaces: vec![TeamWorkspaceBinding {
                device_id: None,
                cwd: root.display().to_string(),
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
        .upsert_task(TeamTask {
            task_id: "t1".to_string(),
            channel_id: "ch-release".to_string(),
            title: "Ship checklist".to_string(),
            description: "Complete release checklist items".to_string(),
            assignee_bot_id: Some("pig-coder".to_string()),
            status: TeamTaskStatus::Todo,
            result_summary: None,
            assignment_id: None,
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
                Op::NewSession { bot_id, .. } => {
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
                    });
                }
                Op::SendMessage { session_id, .. } => {
                    let turn_count = sim_turns.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let bot = session_bots
                        .get(&session_id)
                        .cloned()
                        .unwrap_or_default();
                    let reply = match (bot.as_str(), turn_count) {
                        ("pig-coder", 1) => {
                            "Implemented release checklist.\n[TASK_UPDATE: id=t1 status=done summary=All checks passed]\n@pig-architect please review."
                        }
                        ("pig-architect", 2) => {
                            "Reviewed checklist; one tweak needed. @pig-coder please verify."
                        }
                        ("pig-coder", 3) => {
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
            "@pig-coder please complete the release checklist".to_string(),
        )
        .await
        .expect("send human message");

    assert_eq!(outcome.bot_messages.len(), 3, "expected hop 0 + hop 1 + hop 2");
    assert_eq!(outcome.bot_messages[0].sender_id, "pig-coder");
    assert_eq!(outcome.bot_messages[1].sender_id, "pig-architect");
    assert_eq!(outcome.bot_messages[2].sender_id, "pig-coder");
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

    // Verify Shared Task Board captured [TASK_UPDATE: id=t1 status=done ...].
    let tasks: Vec<TeamTask> = manager
        .list_tasks("ch-release".to_string())
        .await
        .expect("list tasks");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_id, "t1");
    assert_eq!(tasks[0].status, TeamTaskStatus::Done);
    assert_eq!(tasks[0].title, "Ship checklist");
    assert_eq!(
        tasks[0].result_summary.as_deref(),
        Some("All checks passed")
    );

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

    let config_path = root.join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            r#"default_provider = "mock"
default_model = "mock-model"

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
"#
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

    let workspaces = call_rpc(&client, "control_plane.workspaces", json!({}))
        .await
        .expect("control_plane.workspaces");
    assert!(
        workspaces["workspaces"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "default workspace must be listed"
    );

    // 2. Control-Plane session create + send + wait + read + stop + depth-limit guard.
    let created = call_rpc(
        &client,
        "control_plane.session_create",
        json!({
            "cwd": workspace.display().to_string(),
            "bot_id": "pig-coder",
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
                    "member_bot_ids": ["pig-coder", "pig-architect"],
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

    let task: TeamTask = serde_json::from_value(
        call_rpc(
            &client,
            "team.task.upsert",
            json!({
                "task": {
                    "task_id": "task-1",
                    "channel_id": "ch-e2e",
                    "title": "Audit API surface",
                    "description": "Focus on RPC schema",
                    "status": "todo",
                    "assignee_bot_id": "pig-coder"
                }
            }),
        )
        .await
        .expect("team.task.upsert"),
    )
    .expect("parse task");
    assert_eq!(task.status, TeamTaskStatus::Todo);

    let send_out: TeamSendOutcome = serde_json::from_value(
        call_rpc(
            &client,
            "team.message.send",
            json!({
                "channel_id": "ch-e2e",
                "content": "@pig-coder hello team!"
            }),
        )
        .await
        .expect("team.message.send"),
    )
    .expect("parse send outcome");
    assert_eq!(send_out.human_message.sender_kind, TeamSenderKind::Human);
    assert!(
        !send_out.bot_messages.is_empty(),
        "expected @pig-coder to respond"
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
        "team.task.delete",
        json!({ "task_id": "task-1" }),
    )
    .await
    .expect("team.task.delete");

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
