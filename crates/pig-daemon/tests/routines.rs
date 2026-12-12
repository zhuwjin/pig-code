use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::store::Store;
use pig_daemon::routines::RoutineManager;
use pig_daemon::{DaemonClient, DaemonConfig, DaemonMessage, serve_with_ready};
use pig_protocol::{
    ApprovalDecision, Event, ExecMode, Op, Routine, RoutineChannel, RoutineRun, RoutineRunStatus,
    RoutineSchedule,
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

#[tokio::test]
async fn routine_manager_quiet_run_and_approval_timeout_denies_without_auto_approve() {
    let root = temp_root("pig-routine-unit");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");

    let (ops_tx, ops_rx) = async_channel::unbounded::<Op>();
    let manager = RoutineManager::new(data_dir.clone(), ops_tx);

    // 1. Quiet routine test: model replies `[ROUTINE_NO_UPDATE]` -> status=Quiet, scratch session archived.
    let quiet_routine = manager
        .upsert(Routine {
            routine_id: "quiet-check".to_string(),
            name: "Quiet CI Check".to_string(),
            prompt: "Check CI status.".to_string(),
            bot_id: Some("pig-architect".to_string()),
            cwd: None,
            team_channel_id: None,
            team_thread_id: None,
            target_session_id: None,
            schedule: RoutineSchedule::Cron {
                expression: "*/30 * * * *".to_string(),
            },
            channel: RoutineChannel::Alongside,
            precheck_command: None,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            quiet_when_no_update: true,
            approval_timeout_secs: 2,
            expires_at_ms: None,
            enabled: true,
            next_run_at_ms: None,
            last_run_at_ms: None,
            last_status: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("upsert quiet routine");

    let sim_manager = manager.clone();
    let sim_rx = ops_rx.clone();
    let sim_quiet = tokio::spawn(async move {
        let mut saw_archived = false;
        while let Ok(op) = sim_rx.recv().await {
            match op {
                Op::NewSession { .. } => {
                    sim_manager.handle_core_event(&Event::SessionConfigured {
                        session_id: "sess-quiet-1".to_string(),
                        cwd: PathBuf::new(),
                        model: "mock-model".to_string(),
                        provider_name: "Mock".to_string(),
                        provider_id: None,
                        model_id: None,
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: Some("pig-architect".to_string()),
                        global: true,
                        remote_device_id: None,
                        channel_id: None,
                    });
                }
                Op::SendMessage { session_id, .. } => {
                    sim_manager.handle_core_event(&Event::TextDone {
                        session_id: session_id.clone(),
                        item_id: "item-1".to_string(),
                        full_text: "[ROUTINE_NO_UPDATE]".to_string(),
                    });
                    sim_manager.handle_core_event(&Event::TurnComplete {
                        session_id,
                        duration_ms: 12,
                        stats: None,
                        finish_reason: None,
                        run: None,
                    });
                }
                Op::UpdateSessionMeta {
                    session_id,
                    archived: Some(true),
                    ..
                } if session_id == "sess-quiet-1" => {
                    saw_archived = true;
                    break;
                }
                _ => {}
            }
        }
        saw_archived
    });

    let quiet_run = manager
        .run_now(quiet_routine.routine_id.clone())
        .await
        .expect("run quiet routine");
    assert_eq!(quiet_run.status, RoutineRunStatus::Quiet);
    assert!(quiet_run.quiet);
    assert!(quiet_run.summary.is_empty());
    assert!(
        sim_quiet.await.expect("sim task"),
        "Alongside scratch session must be archived after completion"
    );

    // 2. Approval timeout safety test: unanswered ApprovalRequested -> auto-Deny + Interrupt + TimedOut.
    let risky_routine = manager
        .upsert(Routine {
            routine_id: "risky-check".to_string(),
            name: "Risky Deploy Check".to_string(),
            prompt: "Run risky cleanup.".to_string(),
            bot_id: None,
            cwd: Some(root.display().to_string()),
            team_channel_id: None,
            team_thread_id: None,
            target_session_id: None,
            schedule: RoutineSchedule::Interval { every_secs: 60 },
            channel: RoutineChannel::Alongside,
            precheck_command: None,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            quiet_when_no_update: true,
            approval_timeout_secs: 1,
            expires_at_ms: None,
            enabled: true,
            next_run_at_ms: None,
            last_run_at_ms: None,
            last_status: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("upsert risky routine");

    let sim_manager2 = manager.clone();
    let sim_rx2 = ops_rx.clone();
    let sim_timeout = tokio::spawn(async move {
        let mut saw_deny = false;
        let mut saw_interrupt = false;
        while let Ok(op) = sim_rx2.recv().await {
            match op {
                Op::NewSession { .. } => {
                    sim_manager2.handle_core_event(&Event::SessionConfigured {
                        session_id: "sess-risky-1".to_string(),
                        cwd: PathBuf::new(),
                        model: "mock-model".to_string(),
                        provider_name: "Mock".to_string(),
                        provider_id: None,
                        model_id: None,
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: None,
                        global: false,
                        remote_device_id: None,
                        channel_id: None,
                    });
                }
                Op::SendMessage { session_id, .. } => {
                    sim_manager2.handle_core_event(&Event::ApprovalRequested {
                        session_id,
                        request_id: "appr-99".to_string(),
                        tool: "ExecCommand".to_string(),
                        detail: "rm -rf /tmp/something".to_string(),
                        danger_key: Some("rm_rf_root".to_string()),
                        requested_write_roots: Vec::new(),
                        available_decisions: vec![
                            ApprovalDecision::Allow,
                            ApprovalDecision::Reject,
                        ],
                    });
                }
                Op::ApprovalReply {
                    request_id,
                    decision,
                    ..
                } if request_id == "appr-99" => {
                    assert_eq!(
                        decision,
                        ApprovalDecision::Reject,
                        "unattended routine must NEVER auto-approve"
                    );
                    saw_deny = true;
                }
                Op::Interrupt { session_id } if session_id == "sess-risky-1" => {
                    saw_interrupt = true;
                }
                Op::UpdateSessionMeta {
                    session_id,
                    archived: Some(true),
                    ..
                } if session_id == "sess-risky-1" => {
                    break;
                }
                _ => {}
            }
        }
        (saw_deny, saw_interrupt)
    });

    let timed_out_run = manager
        .run_now(risky_routine.routine_id.clone())
        .await
        .expect("run risky routine");
    assert_eq!(timed_out_run.status, RoutineRunStatus::TimedOut);
    let (saw_deny, saw_interrupt) = sim_timeout.await.expect("sim timeout task");
    assert!(saw_deny, "must explicitly Deny timed-out approval");
    assert!(saw_interrupt, "must interrupt timed-out turn");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn routine_crud_persistence_restart_project_and_bot_scopes_and_webhook_dedup() {
    let port = mock::start_mock_server();
    let root = temp_root("pig-routine-daemon");
    let workspace = root.join("workspace");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::create_dir_all(&data_dir).expect("data_dir");
    std::fs::write(workspace.join(mock::MOCK_FILE_NAME), mock::MOCK_FILE_CONTENT).expect("fixture");

    let trusted_workspace = std::fs::canonicalize(&workspace).unwrap_or_else(|_| workspace.clone());
    let config_path = root.join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            r#"default_provider = "mock"
default_model = "mock-model"

[security]
trusted_projects = [{trusted:?}]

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
    let http_origin = format!("http://{}", endpoint.address);

    let client = DaemonClient::connect(endpoint, None)
        .await
        .expect("connect daemon");

    // 1. Upsert a Bot routine AND a standalone Project routine.
    let bot_routine: Routine = serde_json::from_value(
        call_rpc(
            &client,
            "routine.upsert",
            json!({
                "routine": {
                    "routine_id": "bot-daily-check",
                    "name": "Daily Bot Check",
                    "prompt": "Check README and report summary.",
                    "bot_id": "pig-architect",
                    "cwd": workspace.display().to_string(),
                    "schedule": { "kind": "cron", "expression": "0 9 * * *" },
                    "channel": "alongside",
                    "quiet_when_no_update": true,
                    "approval_timeout_secs": 1800,
                    "enabled": true
                }
            }),
        )
        .await
        .expect("upsert bot routine"),
    )
    .expect("parse bot routine");
    assert!(bot_routine.next_run_at_ms.is_some());

    let project_routine: Routine = serde_json::from_value(
        call_rpc(
            &client,
            "routine.upsert",
            json!({
                "routine": {
                    "routine_id": "proj-webhook-audit",
                    "name": "Project Webhook Audit",
                    "prompt": "Audit incoming CI event.",
                    "bot_id": null,
                    "cwd": workspace.display().to_string(),
                    "schedule": { "kind": "webhook", "secret_token": "whsec_test_123456" },
                    "channel": "alongside",
                    "quiet_when_no_update": true,
                    "approval_timeout_secs": 1800,
                    "enabled": true
                }
            }),
        )
        .await
        .expect("upsert project routine"),
    )
    .expect("parse project routine");
    assert_eq!(project_routine.bot_id, None);

    // Verify scoped filtering (Bot mode vs Project mode).
    let bot_only: Vec<Routine> = serde_json::from_value(
        call_rpc(&client, "routine.list", json!({ "bot_id": "pig-architect" }))
            .await
            .expect("list bot routines"),
    )
    .expect("parse list");
    assert_eq!(bot_only.len(), 1);
    assert_eq!(bot_only[0].routine_id, "bot-daily-check");

    let project_only: Vec<Routine> = serde_json::from_value(
        call_rpc(
            &client,
            "routine.list",
            json!({ "cwd": workspace.display().to_string(), "project_only": true }),
        )
        .await
        .expect("list project routines"),
    )
    .expect("parse project list");
    assert_eq!(project_only.len(), 1);
    assert_eq!(project_only[0].routine_id, "proj-webhook-audit");

    // 2. Toggle pause / resume.
    let paused: Routine = serde_json::from_value(
        call_rpc(
            &client,
            "routine.toggle",
            json!({ "routine_id": "bot-daily-check", "enabled": false }),
        )
        .await
        .expect("pause routine"),
    )
    .expect("parse paused");
    assert!(!paused.enabled);
    assert!(paused.next_run_at_ms.is_none());

    let resumed: Routine = serde_json::from_value(
        call_rpc(
            &client,
            "routine.toggle",
            json!({ "routine_id": "bot-daily-check", "enabled": true }),
        )
        .await
        .expect("resume routine"),
    )
    .expect("parse resumed");
    assert!(resumed.enabled);
    assert!(resumed.next_run_at_ms.is_some());

    // 3. Manual test run against real mock provider -> Succeeded + run history recorded.
    let manual_run: RoutineRun = serde_json::from_value(
        call_rpc(
            &client,
            "routine.run_now",
            json!({ "routine_id": "bot-daily-check" }),
        )
        .await
        .expect("run_now"),
    )
    .expect("parse run_now");
    assert_eq!(manual_run.status, RoutineRunStatus::Succeeded);
    assert!(manual_run.summary.contains(mock::MOCK_REPLY_MARKER));

    let runs: Vec<RoutineRun> = serde_json::from_value(
        call_rpc(&client, "routine.runs", json!({ "routine_id": "bot-daily-check" }))
            .await
            .expect("routine.runs"),
    )
    .expect("parse runs");
    assert_eq!(runs.len(), 1);

    // 4. Webhook trigger: reject wrong token, accept valid token once, deduplicate replay.
    let bad_token = call_rpc(
        &client,
        "routine.trigger_webhook",
        json!({
            "routine_id": "proj-webhook-audit",
            "token": "wrong_token_000",
            "delivery_id": "deliv-1",
            "payload": "{\"build\":\"red\"}"
        }),
    )
    .await;
    assert!(bad_token.is_err(), "bad webhook token must be rejected");

    let first_delivery = call_rpc(
        &client,
        "routine.trigger_webhook",
        json!({
            "routine_id": "proj-webhook-audit",
            "token": "whsec_test_123456",
            "delivery_id": "deliv-1",
            "payload": "{\"build\":\"red\"}"
        }),
    )
    .await
    .expect("first webhook delivery");
    assert_eq!(first_delivery["accepted"], Value::Bool(true));
    assert_eq!(first_delivery["duplicate"], Value::Bool(false));

    let duplicate_delivery = call_rpc(
        &client,
        "routine.trigger_webhook",
        json!({
            "routine_id": "proj-webhook-audit",
            "token": "whsec_test_123456",
            "delivery_id": "deliv-1",
            "payload": "{\"build\":\"red\"}"
        }),
    )
    .await
    .expect("duplicate webhook delivery");
    assert_eq!(duplicate_delivery["accepted"], Value::Bool(false));
    assert_eq!(duplicate_delivery["duplicate"], Value::Bool(true));

    // 4b. Direct localhost HTTP webhook endpoint (`POST /webhooks/routines/{id}`) + global recent runs RPC.
    let http = reqwest::Client::new();
    let bad_http = http
        .post(format!("{http_origin}/webhooks/routines/proj-webhook-audit"))
        .header("Authorization", "Bearer wrong_token_999")
        .body("{\"event\":\"push\"}")
        .send()
        .await
        .expect("http bad token");
    assert_eq!(bad_http.status().as_u16(), 401);

    let ok_http = http
        .post(format!("{http_origin}/webhooks/routines/proj-webhook-audit"))
        .header("Authorization", "Bearer whsec_test_123456")
        .header("X-Delivery-Id", "http-deliv-2")
        .body("{\"event\":\"ci_failed\"}")
        .send()
        .await
        .expect("http valid webhook");
    assert_eq!(ok_http.status().as_u16(), 200);
    let ok_json: Value = ok_http.json().await.expect("parse http webhook json");
    assert_eq!(ok_json["accepted"], Value::Bool(true));
    assert_eq!(ok_json["duplicate"], Value::Bool(false));

    let recent_runs: Vec<RoutineRun> = serde_json::from_value(
        call_rpc(&client, "routine.runs_recent", json!({ "limit": 20 }))
            .await
            .expect("routine.runs_recent"),
    )
    .expect("parse recent runs");
    assert!(recent_runs.len() >= 3, "expected global recent runs across bot + webhook routines");

    // 5. Persistence across restart: reopen SQLite store and verify both routines + runs + dedup survived.
    drop(client);
    daemon_task.abort();
    let _ = daemon_task.await;

    let store = Store::open(&data_dir).expect("reopen store");
    assert!(store.get_routine("bot-daily-check").is_some());
    assert!(store.get_routine("proj-webhook-audit").is_some());
    assert_eq!(store.list_routine_runs("bot-daily-check", 10).len(), 1);
    assert!(
        !store
            .claim_webhook_delivery("proj-webhook-audit", "deliv-1", 12345)
            .expect("check dedup after restart"),
        "webhook delivery_id deduplication must survive daemon restart"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn routine_phase3_structured_tools_precheck_model_override_and_team_delivery() {
    let root = temp_root("pig-routine-phase3");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");

    // Seed a Team Channel so routine delivery and channel-scoped listing work end-to-end.
    {
        let store = Store::open(&data_dir).expect("store");
        store
            .upsert_team_channel(&pig_protocol::TeamChannel {
                channel_id: "ch-ops".to_string(),
                name: "Ops".to_string(),
                description: "Ops monitoring".to_string(),
                member_bot_ids: vec!["pig-architect".to_string()],
                lead_bot_id: Some("pig-architect".to_string()),
                workspaces: vec![pig_protocol::TeamWorkspaceBinding {
                    device_id: None,
                    cwd: root.display().to_string(),
                }],
                shared_memory_scope: "ops".to_string(),
                max_mention_hops: 2,
                max_turns_per_trigger: 4,
                created_at_ms: 1000,
                updated_at_ms: 1000,
            })
            .expect("seed channel");
    }

    let (ops_tx, ops_rx) = async_channel::unbounded::<Op>();
    let broadcasts = std::sync::Arc::new(std::sync::Mutex::new(Vec::<DaemonMessage>::new()));
    let broadcasts_clone = broadcasts.clone();
    let manager = RoutineManager::new(data_dir.clone(), ops_tx).with_broadcast(
        std::sync::Arc::new(move |msg| {
            broadcasts_clone
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(msg);
        }),
    );

    // 1. Zero-token precheck gate: failing precheck on webhook skips without creating a session.
    let failing_cmd = if cfg!(windows) {
        "exit /b 1".to_string()
    } else {
        "exit 1".to_string()
    };
    manager
        .upsert(Routine {
            routine_id: "rt-precheck".to_string(),
            name: "Precheck Watcher".to_string(),
            prompt: "Inspect repo changes.".to_string(),
            bot_id: None,
            cwd: Some(root.display().to_string()),
            team_channel_id: Some("ch-ops".to_string()),
            team_thread_id: None,
            target_session_id: None,
            schedule: RoutineSchedule::Webhook {
                secret_token: "whsec_precheck_1234".to_string(),
            },
            channel: RoutineChannel::Alongside,
            precheck_command: Some(failing_cmd),
            provider_id: Some("fast-provider".to_string()),
            model_id: Some("fast-model".to_string()),
            reasoning_level: Some("low".to_string()),
            quiet_when_no_update: true,
            approval_timeout_secs: 60,
            expires_at_ms: None,
            enabled: true,
            next_run_at_ms: None,
            last_run_at_ms: None,
            last_status: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .await
        .expect("upsert precheck routine");

    let skipped = manager
        .trigger_webhook(
            "rt-precheck".to_string(),
            "whsec_precheck_1234".to_string(),
            "deliv-skip-1".to_string(),
            None,
        )
        .await
        .expect("webhook precheck skip");
    let skipped_run = skipped.run.expect("run record");
    assert_eq!(skipped_run.status, RoutineRunStatus::SkippedPrecheck);
    assert!(skipped_run.quiet);
    assert_eq!(skipped_run.precheck_exit_code, Some(1));
    assert!(skipped_run.session_id.is_none());
    assert!(ops_rx.try_recv().is_err(), "precheck skip must consume zero LLM turns");

    // Team channel scoped listing returns the channel routine and excludes it from project_only.
    let channel_routines = manager
        .list_filtered(None, None, Some("ch-ops".to_string()), false)
        .await
        .expect("list channel routines");
    assert_eq!(channel_routines.len(), 1);
    let project_only = manager
        .list_filtered(None, Some(root.display().to_string()), None, true)
        .await
        .expect("list project_only");
    assert!(project_only.is_empty());

    // 2. Manual run_now bypasses precheck, passes model/reasoning/channel_id into NewSession,
    //    and delivers non-quiet output into the bound Team Channel.
    let sim_manager = manager.clone();
    let sim_rx = ops_rx.clone();
    let sim_delivery = tokio::spawn(async move {
        let mut saw_override = false;
        while let Ok(op) = sim_rx.recv().await {
            match op {
                Op::NewSession {
                    provider_id,
                    model_id,
                    reasoning_level,
                    channel_id,
                    ..
                } => {
                    assert_eq!(provider_id.as_deref(), Some("fast-provider"));
                    assert_eq!(model_id.as_deref(), Some("fast-model"));
                    assert_eq!(reasoning_level.as_deref(), Some("low"));
                    assert_eq!(channel_id.as_deref(), Some("ch-ops"));
                    saw_override = true;
                    sim_manager.handle_core_event(&Event::SessionConfigured {
                        session_id: "sess-team-1".to_string(),
                        cwd: PathBuf::new(),
                        model: "fast-model".to_string(),
                        provider_name: "Fast".to_string(),
                        provider_id,
                        model_id,
                        reasoning_level,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: Some("pig-architect".to_string()),
                        global: false,
                        remote_device_id: None,
                        channel_id,
                    });
                }
                Op::SendMessage { session_id, .. } => {
                    sim_manager.handle_core_event(&Event::TextDone {
                        session_id: session_id.clone(),
                        item_id: "txt-1".to_string(),
                        full_text: "2 failing integration tests detected on main.".to_string(),
                    });
                    sim_manager.handle_core_event(&Event::TurnComplete {
                        session_id,
                        duration_ms: 42,
                        stats: None,
                        finish_reason: None,
                        run: None,
                    });
                }
                Op::UpdateSessionMeta {
                    session_id,
                    archived: Some(true),
                    ..
                } if session_id == "sess-team-1" => break,
                _ => {}
            }
        }
        saw_override
    });

    let delivered_run = manager
        .run_now("rt-precheck".to_string())
        .await
        .expect("manual run bypasses precheck");
    assert!(sim_delivery.await.expect("sim delivery"));
    assert_eq!(delivered_run.status, RoutineRunStatus::Succeeded);
    assert!(delivered_run.delivered_message_id.is_some());

    {
        let store = Store::open(&data_dir).expect("store");
        let msgs = store.list_team_messages_in_thread("ch-ops", None, 10);
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].content.contains("Precheck Watcher"));
        assert!(msgs[0].content.contains("2 failing integration tests"));
    }

    // 3. Structured RoutineNoUpdate tool -> Quiet status (no new Team Channel spam).
    let sim_manager2 = manager.clone();
    let sim_rx2 = ops_rx.clone();
    let sim_quiet_tool = tokio::spawn(async move {
        while let Ok(op) = sim_rx2.recv().await {
            match op {
                Op::NewSession { .. } => {
                    sim_manager2.handle_core_event(&Event::SessionConfigured {
                        session_id: "sess-quiet-tool".to_string(),
                        cwd: PathBuf::new(),
                        model: "fast-model".to_string(),
                        provider_name: "Fast".to_string(),
                        provider_id: None,
                        model_id: None,
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: Some("pig-architect".to_string()),
                        global: false,
                        remote_device_id: None,
                        channel_id: Some("ch-ops".to_string()),
                    });
                }
                Op::SendMessage { session_id, content, .. } => {
                    // Verify previous run handoff context was injected!
                    assert!(content.contains("<previous-routine-run>"));
                    assert!(content.contains("2 failing integration tests"));
                    sim_manager2.handle_core_event(&Event::ToolCallBegin {
                        session_id: session_id.clone(),
                        item_id: "tc-quiet".to_string(),
                        tool: "RoutineFinish".to_string(),
                        input_summary: "quiet: all green".to_string(),
                        detail: r#"{"outcome":"quiet","reason":"all green"}"#.to_string(),
                    });
                    sim_manager2.handle_core_event(&Event::ToolCallEnd {
                        session_id: session_id.clone(),
                        item_id: "tc-quiet".to_string(),
                        output: r#"{"outcome":"quiet","reason":"all green"}"#.to_string(),
                        is_error: false,
                        stopped: false,
                        edit: None,
                        image_nums: Vec::new(),
                    });
                    sim_manager2.handle_core_event(&Event::TextDone {
                        session_id: session_id.clone(),
                        item_id: "txt-2".to_string(),
                        full_text: "Everything looks healthy today.".to_string(),
                    });
                    sim_manager2.handle_core_event(&Event::TurnComplete {
                        session_id,
                        duration_ms: 15,
                        stats: None,
                        finish_reason: None,
                        run: None,
                    });
                }
                Op::UpdateSessionMeta {
                    session_id,
                    archived: Some(true),
                    ..
                } if session_id == "sess-quiet-tool" => break,
                _ => {}
            }
        }
    });

    let quiet_tool_run = manager
        .run_now("rt-precheck".to_string())
        .await
        .expect("quiet tool run");
    sim_quiet_tool.await.expect("sim quiet tool");
    assert_eq!(quiet_tool_run.status, RoutineRunStatus::Quiet);
    assert!(quiet_tool_run.quiet);
    assert_eq!(quiet_tool_run.summary, "all green");
    assert!(quiet_tool_run.delivered_message_id.is_none());

    // 4. Structured RoutineReportFailure tool -> Failed status + delivered failure notice.
    let sim_manager3 = manager.clone();
    let sim_rx3 = ops_rx.clone();
    let sim_fail_tool = tokio::spawn(async move {
        while let Ok(op) = sim_rx3.recv().await {
            match op {
                Op::NewSession { .. } => {
                    sim_manager3.handle_core_event(&Event::SessionConfigured {
                        session_id: "sess-fail-tool".to_string(),
                        cwd: PathBuf::new(),
                        model: "fast-model".to_string(),
                        provider_name: "Fast".to_string(),
                        provider_id: None,
                        model_id: None,
                        reasoning_level: None,
                        permissions: ExecMode::Auto.permissions(),
                        plan_enabled: false,
                        bot_id: Some("pig-architect".to_string()),
                        global: false,
                        remote_device_id: None,
                        channel_id: Some("ch-ops".to_string()),
                    });
                }
                Op::SendMessage { session_id, .. } => {
                    sim_manager3.handle_core_event(&Event::ToolCallBegin {
                        session_id: session_id.clone(),
                        item_id: "tc-fail".to_string(),
                        tool: "RoutineFinish".to_string(),
                        input_summary: "failed: API 503".to_string(),
                        detail: r#"{"outcome":"failed","reason":"API 503","details":"upstream unavailable"}"#.to_string(),
                    });
                    sim_manager3.handle_core_event(&Event::ToolCallEnd {
                        session_id: session_id.clone(),
                        item_id: "tc-fail".to_string(),
                        output: r#"{"outcome":"failed","reason":"API 503","details":"upstream unavailable"}"#.to_string(),
                        is_error: false,
                        stopped: false,
                        edit: None,
                        image_nums: Vec::new(),
                    });
                    sim_manager3.handle_core_event(&Event::TurnComplete {
                        session_id,
                        duration_ms: 10,
                        stats: None,
                        finish_reason: None,
                        run: None,
                    });
                }
                Op::UpdateSessionMeta {
                    session_id,
                    archived: Some(true),
                    ..
                } if session_id == "sess-fail-tool" => break,
                _ => {}
            }
        }
    });

    let fail_tool_run = manager
        .run_now("rt-precheck".to_string())
        .await
        .expect("fail tool run");
    sim_fail_tool.await.expect("sim fail tool");
    assert_eq!(fail_tool_run.status, RoutineRunStatus::Failed);
    assert_eq!(
        fail_tool_run.error.as_deref(),
        Some("API 503: upstream unavailable")
    );
    assert!(fail_tool_run.delivered_message_id.is_some());

    {
        let store = Store::open(&data_dir).expect("store");
        let msgs = store.list_team_messages_in_thread("ch-ops", None, 10);
        // Only the Succeeded run and the Failed run should have posted — Quiet & SkippedPrecheck stayed silent.
        assert_eq!(msgs.len(), 2);
        assert!(msgs[1].content.contains("Routine Failed: Precheck Watcher"));
        assert!(msgs[1].content.contains("API 503"));
    }

    let _ = std::fs::remove_dir_all(&root);
}
