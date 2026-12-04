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
            bot_id: Some("pig-coder".to_string()),
            cwd: None,
            target_session_id: None,
            schedule: RoutineSchedule::Cron {
                expression: "*/30 * * * *".to_string(),
            },
            channel: RoutineChannel::Alongside,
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
                        bot_id: Some("pig-coder".to_string()),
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
            target_session_id: None,
            schedule: RoutineSchedule::Interval { every_secs: 60 },
            channel: RoutineChannel::Alongside,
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
                    "bot_id": "pig-coder",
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
        call_rpc(&client, "routine.list", json!({ "bot_id": "pig-coder" }))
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
