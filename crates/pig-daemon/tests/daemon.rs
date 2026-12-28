use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use pig_daemon::{DaemonClient, DaemonEndpoint, DaemonMessage, snapshot_events};
use pig_protocol::{
    ApprovalDecision, ConversationItem, ConversationToolStatus, Event, EventCursor, ExecMode,
    MessageDelivery, Op, SessionStateSnapshot,
};
use pig_provider::mock;

struct DaemonProcess {
    root: PathBuf,
    child: std::process::Child,
}

impl DaemonProcess {
    fn spawn() -> (Self, PathBuf, PathBuf) {
        static NEXT_DIR: AtomicU64 = AtomicU64::new(1);
        let port = mock::start_mock_server();
        let seq = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pig-daemon-test-{}-{}-{seq}",
            std::process::id(),
            pig_core::model_io::now_ms()
        ));
        let workspace = root.join("workspace");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&workspace).expect("create daemon test workspace");
        std::fs::write(
            workspace.join(mock::MOCK_FILE_NAME),
            mock::MOCK_FILE_CONTENT,
        )
        .expect("write daemon mock fixture");
        let trusted_workspace = std::fs::canonicalize(&workspace).unwrap_or_else(|_| workspace.clone());
        let config = root.join("config.toml");
        std::fs::write(
            &config,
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
        .expect("write daemon test config");
        let child = daemon_command()
            .arg(format!("--data-dir={}", data_dir.display()))
            .arg(format!("--cwd={}", workspace.display()))
            .arg(format!("--config={}", config.display()))
            .env("PIG_SELFTEST", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn pig-daemon");
        let process = Self { root, child };
        (process, workspace, data_dir)
    }

    fn endpoint(&self, data_dir: &Path) -> DaemonEndpoint {
        let path = data_dir.join("daemon").join("endpoint.json");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(bytes) = std::fs::read(&path)
                && let Ok(endpoint) = serde_json::from_slice::<DaemonEndpoint>(&bytes)
            {
                return endpoint;
            }
            assert!(
                Instant::now() < deadline,
                "daemon endpoint was not published"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for DaemonProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn daemon_command() -> std::process::Command {
    std::process::Command::new(env!("CARGO_BIN_EXE_pig-daemon"))
}

struct Harness {
    name: &'static str,
    client: DaemonClient,
    events: VecDeque<(Event, EventCursor)>,
    snapshots: VecDeque<SessionStateSnapshot>,
    seen: HashSet<(String, u64)>,
    subscribed_cursor: Option<EventCursor>,
}

impl Harness {
    async fn connect(endpoint: &DaemonEndpoint, name: &'static str) -> Self {
        let client = DaemonClient::connect(endpoint.clone(), None)
            .await
            .expect("connect authenticated daemon client");
        Self {
            name,
            client,
            events: VecDeque::new(),
            snapshots: VecDeque::new(),
            seen: HashSet::new(),
            subscribed_cursor: None,
        }
    }

    fn receive(&mut self, message: DaemonMessage) {
        if std::env::var_os("PIG_DAEMON_TEST_TRACE").is_some() {
            eprintln!("{}: {message:?}", self.name);
        }
        match message {
            DaemonMessage::Subscription { cursor, .. } => {
                self.subscribed_cursor = Some(cursor);
            }
            DaemonMessage::RpcResult { .. }
            | DaemonMessage::PluginEvent { .. }
            | DaemonMessage::RoutineRunFinished { .. }
            | DaemonMessage::RoutinesUpdated
            | DaemonMessage::TeamUpdated { .. }
            | DaemonMessage::TeamStream(_)
            | DaemonMessage::ExpertStream(_)
            | DaemonMessage::DispatchState(_)
            | DaemonMessage::TerminalOutput { .. }
            | DaemonMessage::TerminalExit { .. } => {}
            DaemonMessage::Batch(batch) => {
                // Initial subscribe hydration batches (e.g. cached PluginSnapshot and
                // pending approval/question hydration) intentionally reuse the
                // subscription cursor sequence; assert strict uniqueness for live and
                // replayed journal batches beyond the subscription cursor.
                let is_initial_hydration = self.subscribed_cursor.as_ref().is_some_and(|sub| {
                    sub.epoch == batch.epoch && batch.sequence <= sub.sequence
                });
                if !is_initial_hydration {
                    assert!(
                        self.seen.insert((batch.epoch.clone(), batch.sequence)),
                        "duplicate daemon cursor {}",
                        batch.sequence
                    );
                }
                let cursor = batch.cursor();
                self.events.extend(
                    batch
                        .events
                        .into_iter()
                        .map(|event| (event, cursor.clone())),
                );
            }
            DaemonMessage::Snapshot(snapshot) => {
                let cursor = snapshot.cursor.clone();
                self.events.extend(
                    snapshot_events(&snapshot)
                        .into_iter()
                        .map(|event| (event, cursor.clone())),
                );
                self.snapshots.push_back(snapshot);
            }
            DaemonMessage::Error { detail } => panic!("daemon error: {detail}"),
        }
    }

    async fn until_event(
        &mut self,
        mut predicate: impl FnMut(&Event) -> bool,
    ) -> (Event, EventCursor) {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            if let Some(index) = self.events.iter().position(|(event, _)| predicate(event)) {
                return self.events.remove(index).expect("matching event");
            }
            assert!(
                Instant::now() < deadline,
                "{} timed out waiting for event",
                self.name
            );
            let Ok(message) =
                tokio::time::timeout(Duration::from_secs(1), self.client.recv()).await
            else {
                continue;
            };
            self.receive(message.expect("daemon event stream closed"));
        }
    }

    async fn until_snapshot(&mut self) -> SessionStateSnapshot {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(snapshot) = self.snapshots.pop_front() {
                return snapshot;
            }
            assert!(Instant::now() < deadline, "timed out waiting for snapshot");
            let Ok(message) =
                tokio::time::timeout(Duration::from_secs(1), self.client.recv()).await
            else {
                continue;
            };
            self.receive(message.expect("daemon snapshot stream closed"));
        }
    }
}

fn new_session(cwd: &Path) -> Op {
    Op::NewSession {
        cwd: cwd.to_path_buf(),
        provider_id: None,
        model_id: None,
        reasoning_level: None,
        permissions: Some(ExecMode::Auto.permissions()),
        plan_enabled: Some(false),
        bot_id: None,
        global: false,
        remote_device_id: None,
        worktree: false,
        channel_id: None,
    }
}

fn send(session_id: &str, content: &str) -> Op {
    Op::SendMessage {
        session_id: session_id.to_string(),
        content: content.to_string(),
        files: Vec::new(),
        skills: Vec::new(),
        images: Vec::new(),
        permissions: ExecMode::Auto.permissions(),
        delivery: MessageDelivery::Queue,
    }
}

fn configured_id(event: &Event) -> Option<String> {
    match event {
        Event::SessionConfigured { session_id, .. } => Some(session_id.clone()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_client_attach_resolution_and_background_survival() {
    if !pig_core::job::platform_sandbox_status().supported {
        eprintln!("skipping daemon background test: native sandbox unavailable");
        return;
    }
    let (mut daemon, workspace, data_dir) = DaemonProcess::spawn();
    let endpoint = daemon.endpoint(&data_dir);

    let second = daemon_command()
        .arg(format!("--data-dir={}", data_dir.display()))
        .arg(format!("--cwd={}", workspace.display()))
        .env("PIG_SELFTEST", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn competing daemon");
    let mut second = second;
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = second.try_wait().expect("inspect competing daemon") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = second.kill();
            let _ = second.wait();
            panic!("second daemon did not exit");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert!(!status.success(), "a second writer must be rejected");

    let mut invalid = endpoint.clone();
    invalid.token = "invalid-token".to_string();
    assert!(DaemonClient::connect(invalid, None).await.is_err());

    let mut a = Harness::connect(&endpoint, "A").await;
    let mut b = Harness::connect(&endpoint, "B").await;
    a.client.send_op(new_session(&workspace)).unwrap();
    let configured = a
        .until_event(|event| matches!(event, Event::SessionConfigured { .. }))
        .await
        .0;
    let session_id = configured_id(&configured).expect("session id");
    let configured = b
        .until_event(|event| matches!(event, Event::SessionConfigured { .. }))
        .await
        .0;
    let b_id = configured_id(&configured).expect("second client session id");
    assert_eq!(session_id, b_id);

    b.client
        .send_op(Op::OpenSession {
            session_id: session_id.clone(),
        })
        .unwrap();
    let attached = b.until_snapshot().await;
    assert_eq!(attached.session_id, session_id);
    assert!(attached.configuration.is_some());

    a.client
        .send_op(send(&session_id, mock::SCENARIO_Q_TRIGGER))
        .unwrap();
    let (question, _) = a
        .until_event(|event| matches!(event, Event::QuestionRequested { .. }))
        .await;
    let question_id = match question {
        Event::QuestionRequested { request_id, .. } => request_id,
        _ => unreachable!(),
    };
    let b_question = b
        .until_event(|event| matches!(event, Event::QuestionRequested { .. }))
        .await;
    let b_question_id = match b_question.0 {
        Event::QuestionRequested { request_id, .. } => request_id,
        _ => unreachable!(),
    };
    assert_eq!(question_id, b_question_id);

    let mut c = Harness::connect(&endpoint, "C").await;
    c.client
        .send_op(Op::OpenSession {
            session_id: session_id.clone(),
        })
        .unwrap();
    let pending = c.until_snapshot().await;
    assert!(
        pending
            .pending_questions
            .iter()
            .any(|question| question.request_id == question_id)
    );

    a.client
        .send_op(Op::QuestionReply {
            request_id: question_id.clone(),
            answers: Some(vec![vec!["Option A".to_string()], vec!["Yes".to_string()]]),
        })
        .unwrap();
    for client in [&mut b, &mut c] {
        client
            .until_event(|event| {
                matches!(
                    event,
                    Event::QuestionResolved { request_id, .. } if request_id == &question_id
                )
            })
            .await;
    }
    a.until_event(|event| matches!(event, Event::TurnComplete { .. }))
        .await;

    a.client.send_op(new_session(&workspace)).unwrap();
    let configured = a
        .until_event(|event| matches!(event, Event::SessionConfigured { .. }))
        .await
        .0;
    let danger_session = configured_id(&configured).expect("danger session id");
    b.until_event(|event| {
        matches!(
            event,
            Event::SessionConfigured { session_id, .. } if session_id == &danger_session
        )
    })
    .await;
    a.client
        .send_op(send(&danger_session, mock::SCENARIO_DANGER_TRIGGER))
        .unwrap();
    let (approval, _) = a
        .until_event(|event| matches!(event, Event::ApprovalRequested { .. }))
        .await;
    let approval_id = match approval {
        Event::ApprovalRequested { request_id, .. } => request_id,
        _ => unreachable!(),
    };
    b.until_event(|event| matches!(event, Event::ApprovalRequested { .. }))
        .await;
    a.client
        .send_op(Op::ApprovalReply {
            request_id: approval_id.clone(),
            decision: ApprovalDecision::Allow,
            feedback: None,
        })
        .unwrap();
    b.until_event(|event| {
        matches!(
            event,
            Event::ApprovalResolved { request_id, .. } if request_id == &approval_id
        )
    })
    .await;
    a.client
        .send_op(Op::Interrupt {
            session_id: danger_session.clone(),
        })
        .unwrap();
    a.until_event(|event| matches!(event, Event::TurnAborted { .. }))
        .await;

    a.client.send_op(new_session(&workspace)).unwrap();
    let configured = a
        .until_event(|event| matches!(event, Event::SessionConfigured { .. }))
        .await
        .0;
    let slow_session = configured_id(&configured).expect("slow session id");
    b.until_event(|event| {
        matches!(
            event,
            Event::SessionConfigured { session_id, .. } if session_id == &slow_session
        )
    })
    .await;
    a.client
        .send_op(send(&slow_session, mock::SCENARIO_SLOW_TRIGGER))
        .unwrap();
    for client in [&mut a, &mut b] {
        client
            .until_event(|event| {
                matches!(
                    event,
                    Event::ConversationUpdate {
                        item: ConversationItem::Tool {
                            summary,
                            status: ConversationToolStatus::Running,
                            ..
                        },
                        ..
                    } if summary.contains("sleep 30")
                )
            })
            .await;
    }
    drop(a);
    drop(b);
    drop(c);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(daemon.child.try_wait().unwrap().is_none());

    let mut reopened = Harness::connect(&endpoint, "reopened").await;
    reopened
        .client
        .send_op(Op::OpenSession {
            session_id: slow_session.clone(),
        })
        .unwrap();
    let restored = reopened.until_snapshot().await;
    assert!(restored.running);
    assert!(restored.items.iter().any(|item| matches!(
        item,
        ConversationItem::Tool {
            tool,
            summary,
            status: ConversationToolStatus::Running,
            ..
        } if tool == "ExecCommand" && summary.contains("sleep 30")
    )));
    let restored_cursor = restored.cursor.clone();
    reopened
        .client
        .send_op(Op::Interrupt {
            session_id: slow_session.clone(),
        })
        .unwrap();
    let (_, aborted_cursor) = reopened
        .until_event(|event| matches!(event, Event::TurnAborted { .. }))
        .await;
    assert_eq!(aborted_cursor.epoch, restored_cursor.epoch);
    assert!(aborted_cursor.sequence > restored_cursor.sequence);
    drop(reopened);
    assert!(daemon.child.try_wait().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn websocket_ping_frames_stay_connected_and_client_reconnects_after_daemon_restart() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use pig_daemon::{DaemonConnectConfig, DaemonRequest};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

    let (mut daemon, workspace, data_dir) = DaemonProcess::spawn();
    let endpoint = daemon.endpoint(&data_dir);

    // Raw WebSocket client sends Ping before and after Subscribe and must receive Pong without dropping.
    let url = format!("ws://{}/", endpoint.address);
    let mut request = url.into_client_request().expect("client request");
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", endpoint.token)).expect("auth header"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("connect raw websocket");
    ws.send(Message::Ping(b"pre".to_vec().into()))
        .await
        .expect("send pre-subscribe ping");
    let pong = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("pong timeout")
        .expect("ws open")
        .expect("pong frame");
    assert!(matches!(pong, Message::Pong(payload) if payload.as_ref() == b"pre"));

    let subscribe = serde_json::to_string(&DaemonRequest::Subscribe {
        after: None,
        session_ids: None,
    })
    .expect("encode subscribe");
    ws.send(Message::text(subscribe))
        .await
        .expect("send subscribe");
    let subscribed = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("subscription timeout")
        .expect("ws open")
        .expect("subscription frame");
    assert!(matches!(subscribed, Message::Text(_)));

    ws.send(Message::Ping(b"post".to_vec().into()))
        .await
        .expect("send post-subscribe ping");
    // Startup/subscription broadcasts may interleave Text frames ahead of the Pong.
    let pong = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws
                .next()
                .await
                .expect("ws open")
                .expect("post pong frame")
            {
                Message::Text(_) => continue,
                frame => break frame,
            }
        }
    })
    .await
    .expect("post pong timeout");
    assert!(matches!(pong, Message::Pong(payload) if payload.as_ref() == b"post"));
    drop(ws);

    // Managed client via connect_or_spawn automatically reconnects and signals resync after daemon crash.
    let config_path = daemon.root.join("config.toml");
    // Point connect_or_spawn to the compiled pig-daemon binary via PIG_DAEMON_BIN only when needed:
    // here we manually kill and respawn on the same data_dir so reconnect discovers the fresh daemon.
    let client = tokio::task::spawn_blocking({
        let data_dir = data_dir.clone();
        let workspace = workspace.clone();
        let config_path = config_path.clone();
        move || {
            DaemonClient::connect_or_spawn(DaemonConnectConfig {
                data_dir,
                cwd: workspace,
                config_path: Some(config_path),
            })
        }
    })
    .await
    .expect("join connect_or_spawn")
    .expect("connect managed client");

    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), client.recv())
            .await
            .expect("initial subscription"),
        Ok(DaemonMessage::Subscription {
            resync_required: false,
            ..
        })
    ));

    // Kill the running daemon and launch a fresh one on the same data_dir.
    let _ = daemon.child.kill();
    let _ = daemon.child.wait();
    let _ = std::fs::remove_file(data_dir.join("daemon").join("endpoint.json"));
    daemon.child = daemon_command()
        .arg(format!("--data-dir={}", data_dir.display()))
        .arg(format!("--cwd={}", workspace.display()))
        .arg(format!("--config={}", config_path.display()))
        .env("PIG_SELFTEST", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("respawn pig-daemon");
    let _ = daemon.endpoint(&data_dir);

    let reconnect_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let reconnected = loop {
        let remaining = reconnect_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "reconnect subscription timeout");
        let msg = tokio::time::timeout(remaining, client.recv())
            .await
            .expect("reconnect subscription timeout")
            .expect("client stream remained open across reconnect");
        if matches!(msg, DaemonMessage::Subscription { .. }) {
            break msg;
        }
    };
    assert!(matches!(
        reconnected,
        DaemonMessage::Subscription {
            resync_required: true,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selftest_cli_and_rpc_methods_work_over_websocket() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use pig_daemon::DaemonRequest;
    use std::io::BufRead as _;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

    let mut child = daemon_command()
        .arg("--selftest")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn pig-daemon --selftest");

    let stdout = child.stdout.take().expect("piped stdout");
    let endpoint = tokio::task::spawn_blocking(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read endpoint line");
        serde_json::from_str::<DaemonEndpoint>(line.trim()).expect("parse endpoint json")
    })
    .await
    .expect("join stdout reader");

    let url = format!("ws://{}/", endpoint.address);
    let mut request = url.into_client_request().expect("client request");
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", endpoint.token)).expect("auth header"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("connect to selftest daemon");
    ws.send(Message::text(
        serde_json::to_string(&DaemonRequest::Subscribe {
            after: None,
            session_ids: None,
        })
        .unwrap(),
    ))
    .await
    .expect("subscribe");

    async fn call_rpc(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        ws.send(Message::text(
            serde_json::to_string(&DaemonRequest::Rpc {
                id: id.to_string(),
                method: method.to_string(),
                params,
            })
            .unwrap(),
        ))
        .await
        .expect("send rpc");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "timed out waiting for rpc {method}");
            let frame = tokio::time::timeout(Duration::from_secs(2), ws.next())
                .await
                .expect("ws frame timeout")
                .expect("ws open")
                .expect("ws ok");
            let Message::Text(text) = frame else { continue };
            let message: DaemonMessage = serde_json::from_str(&text).expect("parse daemon msg");
            if let DaemonMessage::RpcResult {
                id: reply_id,
                result,
                error,
            } = message
                && reply_id == id
            {
                assert!(error.is_none(), "rpc {method} failed: {error:?}");
                return result.expect("rpc result");
            }
        }
    }

    let info = call_rpc(&mut ws, "1", "daemon.info", serde_json::json!({})).await;
    assert_eq!(info["selftest"], serde_json::json!(true));
    let cwd = info["cwd"].as_str().expect("cwd string").to_string();
    assert!(Path::new(&cwd).is_dir());

    let dir = call_rpc(
        &mut ws,
        "2",
        "fs.list_directory",
        serde_json::json!({ "path": cwd, "include_files": true }),
    )
    .await;
    assert!(
        dir["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .any(|e| e["name"] == mock::MOCK_FILE_NAME)
    );

    let spans = call_rpc(
        &mut ws,
        "3",
        "code.highlight",
        serde_json::json!({ "code": "fn main() {}", "language": "rs" }),
    )
    .await;
    assert!(!spans.as_array().expect("spans array").is_empty());

    let sample = call_rpc(&mut ws, "4", "system.process_sample", serde_json::json!({})).await;
    assert!(sample["memory"].as_u64().unwrap_or(0) > 0);

    let sandbox = call_rpc(&mut ws, "5", "system.sandbox_status", serde_json::json!({})).await;
    assert!(sandbox["backend"].is_string());
    assert!(sandbox["capabilities"]["write_confine"].is_boolean());
    assert!(sandbox["capabilities"]["read_deny"].is_boolean());
    assert!(sandbox["capabilities"]["network_block"].is_boolean());
    assert!(sandbox["capabilities"]["domain_proxy"].is_boolean());
    assert!(sandbox["allow_degraded"].is_boolean());
    assert!(sandbox["full_supported"].is_boolean());
    assert!(sandbox["degraded_available"].is_boolean());

    let term = call_rpc(
        &mut ws,
        "6",
        "terminal.open",
        serde_json::json!({ "cwd": info["cwd"] }),
    )
    .await;
    let terminal_id = term["terminal_id"].as_str().expect("terminal_id").to_string();
    let closed = call_rpc(
        &mut ws,
        "7",
        "terminal.close",
        serde_json::json!({ "terminal_id": terminal_id }),
    )
    .await;
    assert_eq!(closed, serde_json::json!(true));

    let _ = child.kill();
    let _ = child.wait();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn control_plane_worktree_dispatch_and_expert_consultation_loop() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use pig_daemon::DaemonRequest;
    use std::io::{BufRead as _, BufReader};
    use std::process::Stdio;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

    let dir = std::env::temp_dir().join(format!(
        "pig-daemon-wt-expert-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    let other_dir = dir.join("other-allowed");
    std::fs::create_dir_all(&repo).expect("create repo dir");
    std::fs::create_dir_all(&other_dir).expect("create other dir");

    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Pig Test"]);
    git(&["config", "user.email", "pig-test@local"]);
    std::fs::write(repo.join("README.md"), "# Test Repo\n").expect("write readme");
    git(&["add", "README.md"]);
    git(&["commit", "-q", "-m", "init"]);

    let data_dir = dir.join("data");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_pig-daemon"))
        .arg("--selftest")
        .arg("--cwd")
        .arg(&repo)
        .arg("--data-dir")
        .arg(&data_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pig-daemon --selftest");

    let mut stdout = BufReader::new(child.stdout.take().expect("stdout pipe"));
    let mut line = String::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    let endpoint: DaemonEndpoint = loop {
        assert!(Instant::now() < deadline, "timed out waiting for endpoint");
        line.clear();
        let n = stdout.read_line(&mut line).expect("read stdout");
        assert!(n > 0, "daemon exited before printing endpoint");
        if let Ok(ep) = serde_json::from_str::<DaemonEndpoint>(line.trim()) {
            break ep;
        }
    };

    let url = format!("ws://{}/", endpoint.address);
    let mut request = url.into_client_request().expect("client request");
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", endpoint.token)).expect("auth header"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("connect to selftest daemon");
    ws.send(Message::text(
        serde_json::to_string(&DaemonRequest::Subscribe {
            after: None,
            session_ids: None,
        })
        .unwrap(),
    ))
    .await
    .expect("subscribe");
    ws.send(Message::text(
        serde_json::to_string(&DaemonRequest::Op {
            op: Op::TrustWorkspace {
                workspace: repo.clone(),
            },
        })
        .unwrap(),
    ))
    .await
    .expect("trust workspace");

    async fn call_rpc_raw(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        ws.send(Message::text(
            serde_json::to_string(&DaemonRequest::Rpc {
                id: id.to_string(),
                method: method.to_string(),
                params,
            })
            .unwrap(),
        ))
        .await
        .expect("send rpc");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < deadline, "timed out waiting for rpc {method}");
            let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("ws frame timeout")
                .expect("ws open")
                .expect("ws ok");
            let Message::Text(text) = frame else { continue };
            let message: DaemonMessage = serde_json::from_str(&text).expect("parse daemon msg");
            if let DaemonMessage::RpcResult {
                id: reply_id,
                result,
                error,
            } = message
                && reply_id == id
            {
                return match error {
                    Some(err) => Err(err),
                    None => Ok(result.unwrap_or(serde_json::Value::Null)),
                };
            }
        }
    }

    async fn upsert_bot_and_wait(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        id: &str,
        bot: &pig_protocol::BotProfile,
    ) {
        call_rpc_raw(ws, id, "bot.upsert", serde_json::json!({ "bot": bot }))
            .await
            .expect("bot.upsert");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let list = call_rpc_raw(ws, &format!("{id}-poll"), "bot.list", serde_json::json!({}))
                .await
                .expect("bot.list");
            if let Some(found) = list
                .as_array()
                .and_then(|arr| arr.iter().find(|b| b["bot_id"] == bot.bot_id))
            {
                let parsed: pig_protocol::BotProfile =
                    serde_json::from_value(found.clone()).expect("parse bot");
                if parsed.allowed_folders == bot.allowed_folders {
                    return;
                }
            }
            assert!(Instant::now() < deadline, "bot.upsert did not persist in time");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    // 1. Restrict Orchestrator's allowed_folders to `other_dir` and verify guardrail blocks `repo`.
    let bots_res = call_rpc_raw(&mut ws, "1", "bot.list", serde_json::json!({}))
        .await
        .expect("bot.list");
    let mut orchestrator: pig_protocol::BotProfile = serde_json::from_value(
        bots_res
            .as_array()
            .expect("bots array")
            .iter()
            .find(|b| b["bot_id"] == "pig-orchestrator")
            .expect("orchestrator")
            .clone(),
    )
    .expect("parse orchestrator");
    orchestrator.allowed_folders = vec![other_dir.display().to_string()];
    upsert_bot_and_wait(&mut ws, "2", &orchestrator).await;

    let blocked = call_rpc_raw(
        &mut ws,
        "3",
        "control_plane.session_create",
        serde_json::json!({
            "cwd": repo.display().to_string(),
            "worktree": true,
            "caller_bot_id": "pig-orchestrator",
        }),
    )
    .await;
    assert!(
        blocked
            .as_ref()
            .is_err_and(|e| e.contains("allowed_folders")),
        "expected allowed_folders rejection, got {blocked:?}"
    );

    // 2. Allow `repo` and create an isolated Worktree project session.
    orchestrator.allowed_folders = vec![repo.display().to_string()];
    upsert_bot_and_wait(&mut ws, "4", &orchestrator).await;

    let wt_session = call_rpc_raw(
        &mut ws,
        "5",
        "control_plane.session_create",
        serde_json::json!({
            "cwd": repo.display().to_string(),
            "worktree": true,
            "branch_name": "oauth-fix",
            "caller_bot_id": "pig-orchestrator",
        }),
    )
    .await
    .expect("create worktree session");
    let wt_sid = wt_session["session_id"]
        .as_str()
        .expect("wt session_id")
        .to_string();
    assert!(
        wt_session["worktree_branch"]
            .as_str()
            .is_some_and(|b| b.contains("oauth-fix")),
        "expected worktree_branch containing oauth-fix, got {wt_session}"
    );

    let wt_list = call_rpc_raw(
        &mut ws,
        "6",
        "control_plane.worktrees",
        serde_json::json!({ "repo_root": repo.display().to_string() }),
    )
    .await
    .expect("worktrees list");
    assert!(
        wt_list["worktrees"]
            .as_array()
            .expect("worktrees array")
            .iter()
            .any(|w| w["session_id"] == wt_sid),
        "worktree list should include newly created session: {wt_list}"
    );

    // 3. Create caller Bot session and dispatch with notify_on_complete=true.
    let bot_session = call_rpc_raw(
        &mut ws,
        "7",
        "control_plane.session_create",
        serde_json::json!({
            "bot_id": "pig-orchestrator",
            "global": true,
        }),
    )
    .await
    .expect("create bot session");
    let bot_sid = bot_session["session_id"]
        .as_str()
        .expect("bot session_id")
        .to_string();

    let send_res = call_rpc_raw(
        &mut ws,
        "8",
        "control_plane.session_send",
        serde_json::json!({
            "session_id": wt_sid,
            "content": "Say hello from worktree",
            "notify_on_complete": true,
            "caller_session_id": bot_sid,
            "caller_bot_id": "pig-orchestrator",
        }),
    )
    .await
    .expect("dispatch to worktree session");
    assert_eq!(send_res["notify_on_complete"], serde_json::json!(true));

    // Wait for the completion notification to land in `bot_sid`'s conversation stream.
    let notify_deadline = Instant::now() + Duration::from_secs(20);
    let mut saw_dispatched_notification = false;
    while !saw_dispatched_notification && Instant::now() < notify_deadline {
        let Ok(Some(Ok(Message::Text(text)))) =
            tokio::time::timeout(Duration::from_secs(2), ws.next()).await
        else {
            continue;
        };
        let Ok(msg) = serde_json::from_str::<DaemonMessage>(&text) else {
            continue;
        };
        if let DaemonMessage::Batch(batch) = msg {
            for event in batch.events {
                if let Event::ConversationUpdate {
                    session_id,
                    item: pig_protocol::ConversationItem::Notification { notifications, .. },
                    ..
                } = event
                    && session_id == bot_sid
                    && notifications.iter().any(|n| {
                        n.status == pig_protocol::NotificationStatus::Completed
                            && matches!(
                                &n.source,
                                pig_protocol::NotificationSource::DispatchedSession { target_session_id, .. }
                                    if target_session_id == &wt_sid
                            )
                    })
                {
                    saw_dispatched_notification = true;
                }
            }
        }
    }
    assert!(
        saw_dispatched_notification,
        "caller Bot session did not receive DispatchedSession notification"
    );

    // 4. Deterministically invoke @Architect inside the worktree project session.
    let expert_res = call_rpc_raw(
        &mut ws,
        "9",
        "session.invoke_expert",
        serde_json::json!({
            "session_id": wt_sid,
            "bot_id": "pig-architect",
            "prompt": "Review architecture invariants",
        }),
    )
    .await
    .expect("invoke @Architect");
    assert_eq!(expert_res["bot_id"], serde_json::json!("pig-architect"));
    assert!(
        expert_res["reply"]
            .as_str()
            .is_some_and(|r| !r.trim().is_empty()),
        "expert reply should be non-empty: {expert_res}"
    );

    // 5. Verify BotInspector recent participations for both Orchestrator and Architect.
    let arch_parts = call_rpc_raw(
        &mut ws,
        "10",
        "bot.participations",
        serde_json::json!({ "bot_id": "pig-architect" }),
    )
    .await
    .expect("architect participations");
    assert!(
        arch_parts["participations"]
            .as_array()
            .expect("participations")
            .iter()
            .any(|p| p["session_id"] == wt_sid && p["kind"] == "expert_mention"),
        "expected Architect expert_mention participation: {arch_parts}"
    );

    let orch_parts = call_rpc_raw(
        &mut ws,
        "11",
        "bot.participations",
        serde_json::json!({ "bot_id": "pig-orchestrator" }),
    )
    .await
    .expect("orchestrator participations");
    assert!(
        orch_parts["participations"]
            .as_array()
            .expect("participations")
            .iter()
            .any(|p| p["session_id"] == wt_sid && p["kind"] == "worktree_dispatch"),
        "expected Orchestrator worktree_dispatch participation: {orch_parts}"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatched_question_triage_escalation_and_human_takeover_loop() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use pig_daemon::DaemonRequest;
    use std::io::{BufRead as _, BufReader};
    use std::process::{Command, Stdio};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

    type TestWs = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    async fn send_request(ws: &mut TestWs, req: &DaemonRequest) {
        ws.send(Message::text(serde_json::to_string(req).unwrap()))
            .await
            .expect("send ws request");
    }

    async fn next_message(
        ws: &mut TestWs,
        buffered: &mut std::collections::VecDeque<DaemonMessage>,
    ) -> DaemonMessage {
        if let Some(msg) = buffered.pop_front() {
            return msg;
        }
        loop {
            let frame = ws.next().await.expect("ws open").expect("ws ok");
            if let Message::Text(text) = frame {
                return serde_json::from_str(&text).expect("parse daemon msg");
            }
        }
    }

    async fn call_rpc_raw(
        ws: &mut TestWs,
        buffered: &mut std::collections::VecDeque<DaemonMessage>,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        send_request(
            ws,
            &DaemonRequest::Rpc {
                id: id.to_string(),
                method: method.to_string(),
                params,
            },
        )
        .await;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < deadline, "timed out waiting for rpc {method}");
            let message = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let frame = ws.next().await.expect("ws open").expect("ws ok");
                    if let Message::Text(text) = frame {
                        return serde_json::from_str::<DaemonMessage>(&text)
                            .expect("parse daemon msg");
                    }
                }
            })
            .await
            .expect("ws frame timeout");
            if let DaemonMessage::RpcResult {
                id: reply_id,
                result,
                error,
            } = &message
                && reply_id == id
            {
                return match error {
                    Some(err) => Err(err.clone()),
                    None => Ok(result.clone().unwrap_or(serde_json::Value::Null)),
                };
            }
            buffered.push_back(message);
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "pig-daemon-dispatch-q-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    let data = dir.join("data");
    std::fs::create_dir_all(&repo).expect("create repo");
    std::fs::create_dir_all(&data).expect("create data");

    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test User"][..],
    ] {
        let st = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .expect("git init");
        assert!(st.success(), "git {args:?} failed");
    }
    std::fs::write(repo.join("README.md"), "# Dispatch Question Repo\n").expect("write readme");
    for args in [&["add", "."][..], &["commit", "-m", "init"][..]] {
        let st = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .expect("git commit");
        assert!(st.success(), "git {args:?} failed");
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_pig-daemon"))
        .arg("--selftest")
        .arg("--cwd")
        .arg(&repo)
        .arg("--data-dir")
        .arg(&data)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pig-daemon --selftest");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout pipe"));
    let mut line = String::new();
    let ep_deadline = Instant::now() + Duration::from_secs(15);
    let endpoint: DaemonEndpoint = loop {
        assert!(Instant::now() < ep_deadline, "timed out waiting for endpoint");
        line.clear();
        let n = stdout.read_line(&mut line).expect("read stdout");
        assert!(n > 0, "daemon exited before printing endpoint");
        if let Ok(ep) = serde_json::from_str::<DaemonEndpoint>(line.trim()) {
            break ep;
        }
    };
    let url = format!("ws://{}/", endpoint.address);
    let mut request = url.into_client_request().expect("client request");
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", endpoint.token)).expect("auth header"),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("connect to selftest daemon");
    let mut buffered = std::collections::VecDeque::new();
    send_request(
        &mut ws,
        &DaemonRequest::Subscribe {
            after: None,
            session_ids: None,
        },
    )
    .await;
    let _ = next_message(&mut ws, &mut buffered).await;

    // Trust repo so dispatched project sessions run tools smoothly.
    send_request(
        &mut ws,
        &DaemonRequest::Op {
            op: Op::TrustWorkspace {
                workspace: repo.clone(),
            },
        },
    )
    .await;

    // 1. Verify built-in bots are slimmed to Architect + Orchestrator (no Pig Coder),
    // and both default to session_dispatch=true, subagents=false.
    let bots_res = call_rpc_raw(&mut ws, &mut buffered, "q1", "bot.list", serde_json::json!({}))
        .await
        .expect("bot.list");
    let bots = bots_res.as_array().expect("bots array");
    assert_eq!(bots.len(), 2, "expected only 2 builtin bots: {bots_res}");
    assert!(
        bots.iter().all(|b| b["bot_id"] != "pig-coder"),
        "retired pig-coder must not exist: {bots_res}"
    );
    let architect = bots
        .iter()
        .find(|b| b["bot_id"] == "pig-architect")
        .expect("pig-architect");
    assert_eq!(architect["capabilities"]["session_dispatch"], true);
    assert_eq!(architect["capabilities"]["control_plane"], false);
    assert_eq!(architect["capabilities"]["subagents"], false);

    // 2. Open Architect's global session as the origin specialist Bot.
    send_request(
        &mut ws,
        &DaemonRequest::Op {
            op: Op::NewSession {
                cwd: PathBuf::new(),
                provider_id: None,
                model_id: None,
                reasoning_level: None,
                permissions: None,
                plan_enabled: None,
                bot_id: Some("pig-architect".to_string()),
                global: true,
                remote_device_id: None,
                worktree: false,
                channel_id: None,
            },
        },
    )
    .await;
    let arch_sid = loop {
        match next_message(&mut ws, &mut buffered).await {
            DaemonMessage::Batch(batch) => {
                if let Some(sid) = batch.events.iter().find_map(|ev| match ev {
                    Event::SessionConfigured {
                        session_id,
                        bot_id: Some(bot),
                        ..
                    } if bot == "pig-architect" => Some(session_id.clone()),
                    _ => None,
                }) {
                    break sid;
                }
            }
            _ => continue,
        }
    };

    // 3. Specialist Bot dispatches a project worktree session that triggers AskUserQuestion.
    let created = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q2",
        "control_plane.session_create",
        serde_json::json!({
            "cwd": repo.display().to_string(),
            "worktree": true,
            "branch_name": "wt-question-triage",
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("create worktree session");
    let wt_sid = created["session_id"].as_str().expect("wt_sid").to_string();

    let sent = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q3",
        "control_plane.session_send",
        serde_json::json!({
            "session_id": wt_sid,
            "content": pig_provider::mock::SCENARIO_Q_TRIGGER,
            "notify_on_complete": true,
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("dispatch question turn");
    assert_eq!(sent["notify_on_complete"], true);

    // 4. Observe DispatchState (awaiting_dispatcher_question_ids) AND routed
    // DispatchedSessionQuestion notification to Architect.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut question_request_id: Option<String> = None;
    let mut saw_awaiting_dispatch_state = false;
    let mut saw_routed_question_notification = false;
    while !(question_request_id.is_some()
        && saw_awaiting_dispatch_state
        && saw_routed_question_notification)
    {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for dispatched question triage (req={question_request_id:?}, awaiting={saw_awaiting_dispatch_state}, routed={saw_routed_question_notification})"
        );
        let msg = tokio::time::timeout(remaining, next_message(&mut ws, &mut buffered))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "ws msg timeout (req={question_request_id:?}, awaiting={saw_awaiting_dispatch_state}, routed={saw_routed_question_notification})"
                )
            });
        match msg {
            DaemonMessage::DispatchState(ds) if ds.session_id == wt_sid => {
                if !ds.awaiting_dispatcher_question_ids.is_empty() {
                    saw_awaiting_dispatch_state = true;
                    if question_request_id.is_none() {
                        question_request_id = ds.awaiting_dispatcher_question_ids.first().cloned();
                    }
                }
            }
            DaemonMessage::Batch(batch) => {
                for ev in &batch.events {
                    match ev {
                        Event::QuestionRequested {
                            session_id,
                            request_id,
                            ..
                        } if session_id == &wt_sid => {
                            question_request_id = Some(request_id.clone());
                        }
                        Event::ConversationUpdate {
                            session_id,
                            item:
                                pig_protocol::ConversationItem::Notification { notifications, .. },
                            ..
                        } if session_id == &arch_sid => {
                            if notifications.iter().any(|n| {
                                matches!(
                                    &n.source,
                                    pig_protocol::NotificationSource::DispatchedSessionQuestion {
                                        target_session_id,
                                        ..
                                    } if target_session_id == &wt_sid
                                )
                            }) {
                                saw_routed_question_notification = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let q_req_id = question_request_id.clone().expect("question request_id");

    // 5. Origin Bot replies via control_plane.question_reply -> dispatched session
    // finishes in-place and notifies Architect of completion!
    let reply_res = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q4",
        "control_plane.question_reply",
        serde_json::json!({
            "session_id": wt_sid,
            "request_id": q_req_id,
            "answers": [["PostgreSQL"]],
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("question_reply");
    assert_eq!(reply_res["accepted"], true);

    // Wait for completion callback to Architect.
    let done_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut saw_completed = false;
    while !saw_completed {
        let remaining = done_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for dispatched session completion");
        let msg = tokio::time::timeout(remaining, next_message(&mut ws, &mut buffered))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "ws msg timeout (req={question_request_id:?}, awaiting={saw_awaiting_dispatch_state}, routed={saw_routed_question_notification})"
                )
            });
        if let DaemonMessage::Batch(batch) = msg {
            for ev in &batch.events {
                if let Event::ConversationUpdate {
                    session_id,
                    item: pig_protocol::ConversationItem::Notification { notifications, .. },
                    ..
                } = ev
                    && session_id == &arch_sid
                    && notifications.iter().any(|n| {
                        matches!(
                            &n.source,
                            pig_protocol::NotificationSource::DispatchedSession {
                                target_session_id,
                                ..
                            } if target_session_id == &wt_sid
                        ) && n.status == pig_protocol::NotificationStatus::Completed
                    })
                {
                    saw_completed = true;
                }
            }
        }
    }

    // 6. Dispatch a second worktree session that asks a question, verify explicit escalation AND human takeover.
    let created2 = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q5a",
        "control_plane.session_create",
        serde_json::json!({
            "cwd": repo.display().to_string(),
            "worktree": true,
            "branch_name": "wt-question-escalate",
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("create second worktree session");
    let wt_sid_2 = created2["session_id"].as_str().expect("wt_sid_2").to_string();

    let _ = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q5",
        "control_plane.session_send",
        serde_json::json!({
            "session_id": wt_sid_2,
            "content": pig_provider::mock::SCENARIO_Q_TRIGGER,
            "notify_on_complete": true,
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("dispatch second question turn");

    let q2_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let q2_req_id = loop {
        let remaining = q2_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for second QuestionRequested");
        let msg = tokio::time::timeout(remaining, next_message(&mut ws, &mut buffered))
            .await
            .expect("second QuestionRequested ws msg");
        if let DaemonMessage::Batch(batch) = msg
            && let Some(req_id) = batch.events.iter().find_map(|ev| match ev {
                Event::QuestionRequested {
                    session_id,
                    request_id,
                    ..
                } if session_id == &wt_sid_2 => Some(request_id.clone()),
                _ => None,
            })
        {
            break req_id;
        }
    };

    let esc_res = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q6",
        "control_plane.question_escalate",
        serde_json::json!({
            "session_id": wt_sid_2,
            "request_id": q2_req_id,
            "reason": "Need human product preference",
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("question_escalate");
    assert_eq!(esc_res["escalated"], true);

    // Inspect session via control_plane.session_read -> waiting_question=true, awaiting_dispatcher=false.
    let read_res = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q7",
        "control_plane.session_read",
        serde_json::json!({ "session_id": wt_sid_2, "limit": 5 }),
    )
    .await
    .expect("session_read");
    assert_eq!(read_res["waiting_question"], true);
    let pq = read_res["pending_questions"]
        .as_array()
        .expect("pending_questions");
    assert_eq!(pq.len(), 1);
    assert_eq!(pq[0]["awaiting_dispatcher"], false);
    assert_eq!(pq[0]["escalated_reason"], "Need human product preference");
    assert_eq!(
        pq[0]["dispatch_provenance"]["origin_bot_id"],
        "pig-architect"
    );
    assert_eq!(
        pq[0]["dispatch_provenance"]["origin_bot_name"],
        "Architect"
    );

    // Human answers the escalated question directly via Op::QuestionReply ->
    // clears escalation and finishes the turn while preserving Bot supervision
    // (`human_taken_over == false`).
    send_request(
        &mut ws,
        &DaemonRequest::Op {
            op: Op::QuestionReply {
                request_id: q2_req_id.clone(),
                answers: Some(vec![vec!["SQLite".to_string()]]),
            },
        },
    )
    .await;

    let esc_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut saw_escalation_cleared = false;
    let mut saw_turn_complete = false;
    while !(saw_escalation_cleared && saw_turn_complete) {
        let remaining = esc_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for escalation_cleared={saw_escalation_cleared}, complete={saw_turn_complete}"
        );
        let msg = tokio::time::timeout(remaining, next_message(&mut ws, &mut buffered))
            .await
            .expect("escalated question reply ws msg");
        match msg {
            DaemonMessage::DispatchState(ds) if ds.session_id == wt_sid_2 => {
                assert!(
                    !ds.human_taken_over,
                    "answering an escalated question must preserve Bot supervision"
                );
                if ds.escalated_question_id.is_none() {
                    saw_escalation_cleared = true;
                }
            }
            DaemonMessage::Batch(batch) => {
                if batch.events.iter().any(|ev| {
                    matches!(ev, Event::TurnComplete { session_id, .. } if session_id == &wt_sid_2)
                }) {
                    saw_turn_complete = true;
                }
            }
            _ => {}
        }
    }

    // 7. Architect dispatches a third worktree session; before Architect escalates its question,
    // human preempts the bot-triaged question directly via Op::QuestionReply ->
    // triggers human_taken_over=true!
    let created3 = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q8a",
        "control_plane.session_create",
        serde_json::json!({
            "cwd": repo.display().to_string(),
            "worktree": true,
            "branch_name": "wt-question-preempt",
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("create third worktree session");
    let wt_sid_3 = created3["session_id"].as_str().expect("wt_sid_3").to_string();

    let _ = call_rpc_raw(
        &mut ws,
        &mut buffered,
        "q8",
        "control_plane.session_send",
        serde_json::json!({
            "session_id": wt_sid_3,
            "content": pig_provider::mock::SCENARIO_Q_TRIGGER,
            "notify_on_complete": true,
            "caller_bot_id": "pig-architect",
            "caller_session_id": arch_sid,
        }),
    )
    .await
    .expect("dispatch third question turn");

    let q3_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let q3_req_id = loop {
        let remaining = q3_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for third QuestionRequested");
        let msg = tokio::time::timeout(remaining, next_message(&mut ws, &mut buffered))
            .await
            .expect("third QuestionRequested ws msg");
        if let DaemonMessage::Batch(batch) = msg
            && let Some(req_id) = batch.events.iter().find_map(|ev| match ev {
                Event::QuestionRequested {
                    session_id,
                    request_id,
                    ..
                } if session_id == &wt_sid_3 => Some(request_id.clone()),
                _ => None,
            })
        {
            break req_id;
        }
    };

    send_request(
        &mut ws,
        &DaemonRequest::Op {
            op: Op::QuestionReply {
                request_id: q3_req_id,
                answers: Some(vec![vec!["PostgreSQL".to_string()]]),
            },
        },
    )
    .await;

    let take_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut saw_human_takeover_state = false;
    let mut saw_takeover_turn_complete = false;
    while !(saw_human_takeover_state && saw_takeover_turn_complete) {
        let remaining = take_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for takeover={saw_human_takeover_state}, complete={saw_takeover_turn_complete}"
        );
        let msg = tokio::time::timeout(remaining, next_message(&mut ws, &mut buffered))
            .await
            .expect("human takeover ws msg");
        match msg {
            DaemonMessage::DispatchState(ds)
                if ds.session_id == wt_sid_3 && ds.human_taken_over =>
            {
                saw_human_takeover_state = true;
            }
            DaemonMessage::Batch(batch) => {
                if batch.events.iter().any(|ev| {
                    matches!(ev, Event::TurnComplete { session_id, .. } if session_id == &wt_sid_3)
                }) {
                    saw_takeover_turn_complete = true;
                }
            }
            _ => {}
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
