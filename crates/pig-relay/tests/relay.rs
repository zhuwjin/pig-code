use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pig_daemon::{
    DaemonClient, DaemonConfig, DaemonEndpoint, DaemonMessage, RemoteConnectConfig,
    list_relay_devices,
};
use pig_protocol::{
    ConversationItem, Event, ExecMode, MessageDelivery, Op, RelayConnectionStatus, RelayDeviceInfo,
};
use pig_provider::mock;
use pig_relay::{OAuthConfig, OAuthProviderConfig, RelayServerConfig};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn new_temp_dir(label: &str) -> TempDirGuard {
    let dir = std::env::temp_dir().join(format!(
        "pig-relay-e2e-{label}-{}-{}",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    TempDirGuard(dir)
}

async fn spawn_test_daemon(root: &Path, mock_port: u16) -> (DaemonEndpoint, PathBuf, PathBuf) {
    let workspace = root.join("workspace");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&workspace).expect("create workspace");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::write(
        workspace.join(mock::MOCK_FILE_NAME),
        mock::MOCK_FILE_CONTENT,
    )
    .expect("write mock fixture");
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
base_url = "http://127.0.0.1:{mock_port}/v1"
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
    .expect("write daemon config");

    let (ready_tx, ready_rx) = oneshot::channel();
    let cfg = DaemonConfig {
        data_dir: data_dir.clone(),
        cwd: workspace.clone(),
        config_path: Some(config_path),
        selftest: true,
    };
    tokio::spawn(async move {
        let _ = pig_daemon::serve_with_ready(cfg, Some(ready_tx)).await;
    });
    let endpoint = tokio::time::timeout(Duration::from_secs(10), ready_rx)
        .await
        .expect("daemon start timeout")
        .expect("daemon ready");
    (endpoint, workspace, data_dir)
}

async fn call_rpc(client: &DaemonClient, method: &str, params: Value) -> Result<Value, String> {
    let id = Uuid::new_v4().to_string();
    client.send_rpc(id.clone(), method, params)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for RPC `{method}`"
        );
        let msg = tokio::time::timeout(Duration::from_secs(2), client.recv())
            .await
            .map_err(|_| format!("timeout waiting for rpc `{method}`"))?
            .map_err(|error| error.to_string())?;
        if let DaemonMessage::RpcResult {
            id: resp_id,
            result,
            error,
        } = msg
            && resp_id == id
        {
            if let Some(err) = error {
                return Err(err);
            }
            return Ok(result.unwrap_or(Value::Null));
        }
    }
}

async fn wait_relay_connected(client: &DaemonClient) -> RelayConnectionStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let value = call_rpc(client, "relay.status", json!({}))
            .await
            .expect("relay.status rpc");
        let status: RelayConnectionStatus =
            serde_json::from_value(value).expect("parse relay status");
        if status.connected {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not connect to relay in time: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_device_discovery_remote_session_cursor_resync_revocation_and_privacy() {
    let relay_dir = new_temp_dir("relay");
    let dev_a_dir = new_temp_dir("dev-a");
    let dev_b_dir = new_temp_dir("dev-b");

    // 1. Start standalone pig-relay server.
    let (relay_tx, relay_rx) = oneshot::channel();
    let relay_data_dir = relay_dir.0.clone();
    tokio::spawn(async move {
        let _ = pig_relay::serve_with_ready(
            RelayServerConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                data_dir: relay_data_dir,
                public_url: None,
                allow_password_registration: true,
                allow_oauth_registration: true,
                oauth: OAuthConfig::default(),
            },
            Some(relay_tx),
        )
        .await;
    });
    let relay_addr = tokio::time::timeout(Duration::from_secs(10), relay_rx)
        .await
        .expect("relay ready timeout")
        .expect("relay bound address");
    let relay_url = format!("http://{relay_addr}");

    // Verify embedded Web remote client & health endpoint.
    let http = reqwest::Client::new();
    let health: Value = http
        .get(format!("{relay_url}/health"))
        .send()
        .await
        .expect("GET /health")
        .json()
        .await
        .expect("parse health JSON");
    assert_eq!(health["ok"], true);
    let html = http
        .get(format!("{relay_url}/"))
        .send()
        .await
        .expect("GET /")
        .text()
        .await
        .expect("read index HTML");
    assert!(html.contains("Pig Relay"));
    assert!(html.contains("/api/v1/auth/providers"));
    assert!(html.contains("/api/v1/devices"));
    assert!(!html.contains("/ws/client/"));

    // 2. Start two isolated pig-daemon instances (Device A and Device B).
    let mock_port = mock::start_mock_server();
    let (ep_a, _ws_a, data_a) = spawn_test_daemon(&dev_a_dir.0, mock_port).await;
    let (ep_b, ws_b, data_b) = spawn_test_daemon(&dev_b_dir.0, mock_port).await;

    let client_a = DaemonClient::connect(ep_a, None)
        .await
        .expect("connect local daemon A");
    let client_b = DaemonClient::connect(ep_b, None)
        .await
        .expect("connect local daemon B");

    // 3. Device A registers account + connects outbound tunnel.
    let reg_val = call_rpc(
        &client_a,
        "relay.register",
        json!({
            "relay_url": relay_url,
            "username": "alice",
            "password": "password-1234",
            "device_name": "Laptop-A",
        }),
    )
    .await
    .expect("device A relay.register");
    let status_a = wait_relay_connected(&client_a).await;
    let session_token_a = status_a
        .session_token
        .clone()
        .expect("session token from register");
    let device_a_id = status_a.device_id.clone().expect("device A id");
    assert_eq!(reg_val["username"], "alice");

    // 4. Device B pairs using the Device Code flow approved by Device A.
    let challenge = call_rpc(
        &client_b,
        "relay.device_start",
        json!({
            "relay_url": relay_url,
            "device_name": "Workstation-B",
        }),
    )
    .await
    .expect("device B device_start");
    let user_code = challenge["user_code"].as_str().expect("user_code");
    let device_code = challenge["device_code"].as_str().expect("device_code");

    let pending = call_rpc(
        &client_b,
        "relay.device_poll",
        json!({
            "relay_url": relay_url,
            "device_code": device_code,
            "device_name": "Workstation-B",
        }),
    )
    .await
    .expect("device B poll pending");
    assert_eq!(pending["status"], "pending");

    let approved_flag = call_rpc(
        &client_a,
        "relay.approve_code",
        json!({ "user_code": user_code }),
    )
    .await
    .expect("device A approve_code");
    assert_eq!(approved_flag, Value::Bool(true));

    let poll_ok = call_rpc(
        &client_b,
        "relay.device_poll",
        json!({
            "relay_url": relay_url,
            "device_code": device_code,
            "device_name": "Workstation-B",
        }),
    )
    .await
    .expect("device B poll approved");
    assert_eq!(poll_ok["status"], "approved");

    let status_b = wait_relay_connected(&client_b).await;
    let device_b_id = status_b.device_id.clone().expect("device B id");
    assert_ne!(device_a_id, device_b_id);

    // 5. Verify cross-device discovery reports both devices online.
    let devices: Vec<RelayDeviceInfo> = list_relay_devices(&relay_url, &session_token_a)
        .await
        .expect("list relay devices");
    assert_eq!(devices.len(), 2);
    assert!(devices.iter().all(|d| d.online));
    assert!(devices.iter().any(|d| d.device_id == device_a_id && d.name == "Laptop-A"));
    assert!(devices.iter().any(|d| d.device_id == device_b_id && d.name == "Workstation-B"));

    // 6. Control Device B remotely through pig-relay (identical DaemonRequest/DaemonMessage protocol).
    let remote = DaemonClient::connect_remote(
        RemoteConnectConfig {
            relay_url: relay_url.clone(),
            session_token: session_token_a.clone(),
            device_id: device_b_id.clone(),
        },
        None,
        None,
    )
    .await
    .expect("connect remote to device B");

    // Remote RPC executes on Device B and returns Device B's data_dir & workspace.
    let remote_info = call_rpc(&remote, "daemon.info", json!({}))
        .await
        .expect("remote daemon.info");
    assert_eq!(
        remote_info["data_dir"].as_str(),
        Some(data_b.to_string_lossy().as_ref())
    );
    let remote_dir = call_rpc(
        &remote,
        "fs.list_directory",
        json!({ "path": ws_b.display().to_string(), "include_files": true }),
    )
    .await
    .expect("remote fs.list_directory");
    assert!(
        remote_dir["entries"]
            .as_array()
            .expect("entries array")
            .iter()
            .any(|e| e["name"] == mock::MOCK_FILE_NAME)
    );

    // Create a session on Device B using placeholder "." cwd (normalized to Device B's workspace).
    remote
        .send_op(Op::NewSession {
            cwd: PathBuf::from("."),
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
        })
        .expect("send remote NewSession");

    let session_id = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for SessionConfigured"
            );
            let msg = tokio::time::timeout(Duration::from_secs(2), remote.recv())
                .await
                .expect("recv timeout")
                .expect("stream open");
            if let DaemonMessage::Batch(batch) = msg
                && let Some((sid, cwd)) = batch.events.into_iter().find_map(|event| match event {
                    Event::SessionConfigured {
                        session_id, cwd, ..
                    } => Some((session_id, cwd)),
                    _ => None,
                })
            {
                assert_eq!(cwd, ws_b);
                break sid;
            }
        }
    };

    // Send a message to Device B via relay and stream the full assistant reply.
    remote
        .send_op(Op::SendMessage {
            session_id: session_id.clone(),
            content: "Please check the mock fixture file.".to_string(),
            files: Vec::new(),
            skills: Vec::new(),
            images: Vec::new(),
            permissions: ExecMode::Auto.permissions(),
            delivery: MessageDelivery::Queue,
        })
        .expect("send remote SendMessage");

    let mut saw_reply_text = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for TurnComplete over relay"
        );
        let msg = tokio::time::timeout(Duration::from_secs(2), remote.recv())
            .await
            .expect("recv timeout")
            .expect("remote stream open");
        if let DaemonMessage::Batch(batch) = msg {
            let mut completed = false;
            for event in batch.events {
                match event {
                    Event::ConversationUpdate {
                        item: ConversationItem::Markdown { text, .. },
                        ..
                    } => {
                        if text.contains(mock::MOCK_REPLY_MARKER) {
                            saw_reply_text = true;
                        }
                    }
                    Event::TurnComplete { .. } => {
                        completed = true;
                    }
                    _ => {}
                }
            }
            if completed {
                break;
            }
        }
    }
    assert!(saw_reply_text, "expected mock reply text streamed via relay");

    // 7. Disconnect & reconnect with saved EventCursor -> verify cursor replay / snapshot attach.
    let saved_cursor = remote.cursor().expect("recorded event cursor");
    drop(remote);

    let resumed = DaemonClient::connect_remote(
        RemoteConnectConfig {
            relay_url: relay_url.clone(),
            session_token: session_token_a.clone(),
            device_id: device_b_id.clone(),
        },
        Some(saved_cursor.clone()),
        None,
    )
    .await
    .expect("reconnect remote with cursor");
    let first_msg = tokio::time::timeout(Duration::from_secs(5), resumed.recv())
        .await
        .expect("subscription timeout")
        .expect("subscription message");
    match first_msg {
        DaemonMessage::Subscription {
            cursor,
            resync_required,
            compression,
        } => {
            assert_eq!(cursor, saved_cursor);
            assert!(!resync_required);
            assert_eq!(compression.as_deref(), Some("gzip"));
        }
        other => panic!("expected Subscription with matching cursor, got {other:?}"),
    }
    resumed
        .send_op(Op::OpenSession {
            session_id: session_id.clone(),
        })
        .expect("open session after reconnect");
    let snapshot = loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), resumed.recv())
            .await
            .expect("snapshot timeout")
            .expect("stream open");
        if let DaemonMessage::Snapshot(snapshot) = msg {
            break snapshot;
        }
    };
    assert_eq!(snapshot.session_id, session_id);
    assert!(snapshot.items.iter().any(|item| matches!(
        item,
        ConversationItem::Markdown { text, .. } if text.contains(mock::MOCK_REPLY_MARKER)
    )));
    drop(resumed);

    // 7b. Multi-device Bot & personal memory sync across Device A and Device B.
    let custom_bot = pig_protocol::BotProfile {
        bot_id: "cross-device-bot".to_string(),
        name: "Cross Device Reviewer".to_string(),
        avatar: None,
        description: "Follows user across devices".to_string(),
        system_prompt: "Focus on reliability and clear error handling.".to_string(),
        provider_id: None,
        model_id: None,
        reasoning_level: None,
        allowed_folders: Vec::new(),
        capabilities: pig_protocol::BotCapabilities::specialist(),
        skill_mode: pig_protocol::BotSkillMode::All,
        allowed_skills: Vec::new(),
        mcp_mode: pig_protocol::BotMcpMode::All,
        allowed_mcp_servers: Vec::new(),
        builtin: false,
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_100,
    };
    let upserted = call_rpc(&client_a, "bot.upsert", json!({ "bot": custom_bot }))
        .await
        .expect("bot.upsert on Device A");
    assert_eq!(upserted, Value::Bool(true));
    // Wait briefly for Device A core to persist the bot & create its personal memory directory.
    let bot_mem_a = data_a.join("memories").join("bots").join("cross-device-bot");
    let mem_deadline = Instant::now() + Duration::from_secs(5);
    while !bot_mem_a.exists() {
        assert!(Instant::now() < mem_deadline, "timed out waiting for bot memory dir on Device A");
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let personal_memory_marker = "BOT_PERSONAL_MEMORY_PREF_RUST_EXPLICIT_ERRORS";
    let leaked_secret = "sk-proj-RELAYSECRETLEAKTEST1234567890";
    // Exercise `bot.memory.save`, `bot.memory.inspect`, and `bot.memory.delete` RPCs on Device A.
    let save_report = call_rpc(
        &client_a,
        "bot.memory.save",
        json!({
            "bot_id": "cross-device-bot",
            "path": "topic-temp.md",
            "content": format!("# Temp\n- token: {leaked_secret}\n"),
        }),
    )
    .await
    .expect("bot.memory.save on Device A");
    assert!(
        save_report["redacted_count"].as_u64().unwrap_or(0) >= 1,
        "bot.memory.save must redact secrets: {save_report}"
    );
    let inspect_a: pig_protocol::BotMemoryInspection = serde_json::from_value(
        call_rpc(
            &client_a,
            "bot.memory.inspect",
            json!({ "bot_id": "cross-device-bot" }),
        )
        .await
        .expect("bot.memory.inspect on Device A"),
    )
    .expect("parse BotMemoryInspection");
    assert_eq!(inspect_a.bot_id, "cross-device-bot");
    assert!(inspect_a.files.iter().any(|f| f.path == "topic-temp.md"));
    let deleted_topic = call_rpc(
        &client_a,
        "bot.memory.delete",
        json!({ "bot_id": "cross-device-bot", "path": "topic-temp.md" }),
    )
    .await
    .expect("bot.memory.delete on Device A");
    assert_eq!(deleted_topic, Value::Bool(true));

    // Even if a raw secret is written directly to disk before sync, both client
    // collection and relay server merge must redact it before persisting/forwarding.
    std::fs::write(
        bot_mem_a.join("MEMORY.md"),
        format!("# Bot Personal Memory\n- {personal_memory_marker}\n- leaked={leaked_secret}\n"),
    )
    .expect("write bot personal memory on Device A");

    let _ = call_rpc(&client_a, "relay.sync_bots", json!({}))
        .await
        .expect("sync_bots on Device A");
    let _ = call_rpc(&client_b, "relay.sync_bots", json!({}))
        .await
        .expect("sync_bots on Device B");

    let bots_b: Vec<pig_protocol::BotProfile> = serde_json::from_value(
        call_rpc(&client_b, "bot.list", json!({}))
            .await
            .expect("bot.list on Device B"),
    )
    .expect("parse bot list on Device B");
    assert!(
        bots_b.iter().any(|b| b.bot_id == "cross-device-bot" && !b.capabilities.control_plane),
        "Device B must receive synced custom bot: {bots_b:?}"
    );
    let synced_mem_b = std::fs::read_to_string(
        data_b
            .join("memories")
            .join("bots")
            .join("cross-device-bot")
            .join("MEMORY.md"),
    )
    .expect("read synced bot personal memory on Device B");
    assert!(
        synced_mem_b.contains(personal_memory_marker),
        "Device B must receive synced bot personal memory: {synced_mem_b}"
    );
    assert!(
        !synced_mem_b.contains(leaked_secret),
        "Device B must NEVER receive unredacted secret: {synced_mem_b}"
    );
    assert!(
        synced_mem_b.contains("[redacted "),
        "Device B memory should carry redaction marker: {synced_mem_b}"
    );

    // 8. Privacy boundary audit: relay.db must NEVER contain source code, tool output, conversation text, or API keys.
    let db_bytes = std::fs::read(relay_dir.0.join("relay.db")).expect("read relay.db");
    let db_lossy = String::from_utf8_lossy(&db_bytes);
    for forbidden in [
        mock::MOCK_FILE_CONTENT,
        mock::MOCK_REPLY_MARKER,
        "Please check the mock fixture file.",
        "mock-key",
        leaked_secret,
    ] {
        assert!(
            !db_lossy.contains(forbidden),
            "relay.db leaked forbidden content `{forbidden}`"
        );
    }

    // 9. Revoke Device B -> tunnel disconnects and new remote connections are rejected.
    let revoked = call_rpc(
        &client_a,
        "relay.revoke_device",
        json!({ "device_id": device_b_id }),
    )
    .await
    .expect("revoke device B");
    assert_eq!(revoked, Value::Bool(true));

    let rejected = DaemonClient::connect_remote(
        RemoteConnectConfig {
            relay_url: relay_url.clone(),
            session_token: session_token_a,
            device_id: device_b_id,
        },
        None,
        None,
    )
    .await;
    assert!(rejected.is_err(), "revoked device must reject remote clients");

    // 10. Headless CLI login + live daemon `relay.reload` + logout.
    let headless_creds = pig_daemon::relay::login_headless(
        &data_b,
        &relay_url,
        "alice",
        "password-1234",
        Some("Headless-B"),
        false,
    )
    .await
    .expect("headless login");
    assert_eq!(headless_creds.device_name, "Headless-B");
    let _ = call_rpc(&client_b, "relay.reload", json!({}))
        .await
        .expect("relay.reload rpc");
    let reconnected = wait_relay_connected(&client_b).await;
    assert_eq!(reconnected.device_name.as_deref(), Some("Headless-B"));
    pig_daemon::relay::logout_headless(&data_b)
        .await
        .expect("headless logout");
    let after_logout: RelayConnectionStatus = serde_json::from_value(
        call_rpc(&client_b, "relay.reload", json!({}))
            .await
            .expect("relay.reload after logout"),
    )
    .expect("parse status after logout");
    assert!(!after_logout.configured);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_websocket_negotiates_gzip_and_preserves_legacy_text_clients() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use pig_protocol::{
        DaemonRequest, WS_COMPRESSION_HEADER, decode_binary_json, decode_text_json, is_gzip_payload,
    };
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

    let mock_port = mock::start_mock_server();
    let relay_dir = new_temp_dir("relay-gzip");
    let (ready_tx, ready_rx) = oneshot::channel();
    let relay_cfg = RelayServerConfig {
        bind: "127.0.0.1:0".parse().expect("bind addr"),
        data_dir: relay_dir.0.clone(),
        public_url: None,
        allow_password_registration: true,
        allow_oauth_registration: true,
        oauth: OAuthConfig::default(),
    };
    tokio::spawn(async move {
        let _ = pig_relay::serve_with_ready(relay_cfg, Some(ready_tx)).await;
    });
    let relay_addr = ready_rx.await.expect("relay ready");
    let relay_url = format!("http://{relay_addr}");

    let dev_dir = new_temp_dir("dev-gzip");
    let (endpoint, ws_dir, _data) = spawn_test_daemon(&dev_dir.0, mock_port).await;
    let large_body =
        "pub fn handle_event(ev: &Event) -> Result<(), String> { Ok(()) }\n".repeat(400);
    let large_path = ws_dir.join("large_sample.rs");
    std::fs::write(&large_path, &large_body).expect("write large sample file");
    let client = DaemonClient::connect(endpoint, None)
        .await
        .expect("connect local daemon");
    let status: RelayConnectionStatus = serde_json::from_value(
        call_rpc(
            &client,
            "relay.register",
            json!({
                "relay_url": relay_url,
                "username": "gzipuser",
                "password": "password-1234",
                "device_name": "Gzip-Box",
            }),
        )
        .await
        .expect("relay.register"),
    )
    .expect("parse relay status");
    let session_token = status.session_token.expect("session_token");
    let device_id = status.device_id.expect("device_id");
    let _ = wait_relay_connected(&client).await;

    // 1. Client negotiating gzip via `?compress=gzip` (like browser web console).
    let gz_url = format!(
        "ws://{relay_addr}/ws/client/{device_id}?token={session_token}&compress=gzip"
    );
    let (mut gz_ws, gz_resp) = tokio_tungstenite::connect_async(gz_url)
        .await
        .expect("connect compressed ws");
    assert_eq!(
        gz_resp
            .headers()
            .get(WS_COMPRESSION_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    let sub = serde_json::to_string(&DaemonRequest::Subscribe {
        after: None,
        session_ids: None,
    })
    .unwrap();
    gz_ws.send(WsMessage::text(sub.clone())).await.unwrap();
    let sub_frame = tokio::time::timeout(Duration::from_secs(5), gz_ws.next())
        .await
        .expect("sub timeout")
        .expect("sub frame")
        .expect("sub ok");
    let sub_msg: DaemonMessage = match sub_frame {
        WsMessage::Text(text) => decode_text_json(&text).expect("decode sub text"),
        other => panic!("expected small subscription text frame, got {other:?}"),
    };
    match sub_msg {
        DaemonMessage::Subscription { compression, .. } => {
            assert_eq!(compression.as_deref(), Some("gzip"));
        }
        other => panic!("expected Subscription, got {other:?}"),
    }

    // Trigger a large response (`fs.read_file` on a ~26 KiB source file) via a
    // gzip-compressed binary RPC request to verify bidirectional gzip over relay.
    let big_rpc = DaemonRequest::Rpc {
        id: "rpc-big-1".to_string(),
        method: "fs.read_file".to_string(),
        params: json!({
            "path": large_path.to_string_lossy(),
            "padding": "x".repeat(4096),
        }),
    };
    let encoded_req =
        pig_protocol::encode_json_frame(&big_rpc, pig_protocol::WireCompression::Gzip)
            .expect("encode big rpc");
    let pig_protocol::EncodedWireFrame::Binary(req_bytes) = encoded_req else {
        panic!("expected big RPC request to compress to binary");
    };
    assert!(is_gzip_payload(&req_bytes));
    gz_ws.send(WsMessage::binary(req_bytes)).await.unwrap();

    let mut saw_compressed_binary = false;
    let rpc_value = loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), gz_ws.next())
            .await
            .expect("rpc reply timeout")
            .expect("rpc frame")
            .expect("rpc ok");
        let msg: DaemonMessage = match frame {
            WsMessage::Binary(bytes) => {
                assert!(is_gzip_payload(&bytes), "binary frame should be gzip");
                let decoded: DaemonMessage =
                    decode_binary_json(&bytes).expect("decode gzip daemon msg");
                let raw_len = serde_json::to_string(&decoded).unwrap().len();
                assert!(
                    bytes.len() < raw_len,
                    "compressed bytes ({}) must be smaller than raw JSON ({raw_len})",
                    bytes.len()
                );
                saw_compressed_binary = true;
                decoded
            }
            WsMessage::Text(text) => decode_text_json(&text).expect("decode text"),
            _ => continue,
        };
        if let DaemonMessage::RpcResult { id, result, error } = msg
            && id == "rpc-big-1"
        {
            assert!(error.is_none(), "unexpected rpc error: {error:?}");
            break result.expect("rpc result");
        }
    };
    assert!(rpc_value.is_object());
    assert!(
        saw_compressed_binary,
        "large config.get response must arrive as a gzip binary frame"
    );

    // 2. Legacy client without compression negotiation must still receive plain text frames.
    let plain_url = format!("ws://{relay_addr}/ws/client/{device_id}");
    let mut plain_req = plain_url.into_client_request().unwrap();
    plain_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {session_token}")).unwrap(),
    );
    let (mut plain_ws, plain_resp) = tokio_tungstenite::connect_async(plain_req)
        .await
        .expect("connect legacy ws");
    assert!(plain_resp.headers().get(WS_COMPRESSION_HEADER).is_none());
    plain_ws.send(WsMessage::text(sub)).await.unwrap();
    let plain_sub = tokio::time::timeout(Duration::from_secs(5), plain_ws.next())
        .await
        .expect("plain sub timeout")
        .expect("plain sub")
        .expect("plain sub ok");
    match plain_sub {
        WsMessage::Text(text) => match decode_text_json::<DaemonMessage>(&text).unwrap() {
            DaemonMessage::Subscription { compression, .. } => assert!(compression.is_none()),
            other => panic!("expected Subscription, got {other:?}"),
        },
        other => panic!("legacy client must get text Subscription, got {other:?}"),
    }
    let plain_rpc = serde_json::to_string(&DaemonRequest::Rpc {
        id: "rpc-plain-1".to_string(),
        method: "fs.read_file".to_string(),
        params: json!({ "path": large_path.to_string_lossy() }),
    })
    .unwrap();
    plain_ws.send(WsMessage::text(plain_rpc)).await.unwrap();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), plain_ws.next())
            .await
            .expect("plain rpc timeout")
            .expect("plain rpc frame")
            .expect("plain rpc ok");
        match frame {
            WsMessage::Text(text) => {
                let msg: DaemonMessage = decode_text_json(&text).unwrap();
                if let DaemonMessage::RpcResult { id, error, .. } = msg
                    && id == "rpc-plain-1"
                {
                    assert!(error.is_none());
                    break;
                }
            }
            WsMessage::Binary(_) => {
                panic!("legacy client without gzip negotiation must never receive binary frames");
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oauth_google_github_and_admin_console_apis() {
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Request, Response, StatusCode};
    use hyper_util::rt::TokioIo;
    use std::convert::Infallible;
    use tokio::net::TcpListener;

    // 1. Start a local mock OAuth provider serving both Google & GitHub endpoints.
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_base = format!("http://{mock_addr}");
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = mock_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let svc = service_fn(|req: Request<hyper::body::Incoming>| async move {
                    let path = req.uri().path().to_string();
                    let body = match path.as_str() {
                        "/google/token" => json!({ "access_token": "mock_google_token" }),
                        "/google/userinfo" => json!({
                            "sub": "google-sub-42",
                            "email": "octo.dev@example.com",
                            "name": "Octo Dev",
                            "picture": "https://example.com/avatar.png"
                        }),
                        "/github/token" => json!({ "access_token": "mock_github_token" }),
                        "/github/user" => json!({
                            "id": 9001,
                            "login": "octodev",
                            "name": "Octo Dev",
                            "email": null,
                            "avatar_url": "https://example.com/gh.png"
                        }),
                        "/github/emails" => json!([
                            { "email": "octodev@users.noreply.github.com", "primary": true, "verified": true }
                        ]),
                        _ => json!({ "error": "not found" }),
                    };
                    let bytes = serde_json::to_vec(&body).unwrap();
                    Ok::<_, Infallible>(
                        Response::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from(bytes)))
                            .unwrap(),
                    )
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    // 2. Start pig-relay with password registration disabled and OAuth registration enabled.
    let relay_dir = new_temp_dir("relay-oauth");
    let (ready_tx, ready_rx) = oneshot::channel();
    let cfg = RelayServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: relay_dir.0.clone(),
        public_url: None,
        allow_password_registration: false,
        allow_oauth_registration: true,
        oauth: OAuthConfig {
            google: Some(OAuthProviderConfig {
                client_id: "g-client".to_string(),
                client_secret: "g-secret".to_string(),
                auth_url: format!("{mock_base}/google/auth"),
                token_url: format!("{mock_base}/google/token"),
                userinfo_url: format!("{mock_base}/google/userinfo"),
                emails_url: None,
            }),
            github: Some(OAuthProviderConfig {
                client_id: "gh-client".to_string(),
                client_secret: "gh-secret".to_string(),
                auth_url: format!("{mock_base}/github/auth"),
                token_url: format!("{mock_base}/github/token"),
                userinfo_url: format!("{mock_base}/github/user"),
                emails_url: Some(format!("{mock_base}/github/emails")),
            }),
        },
    };
    tokio::spawn(async move {
        let _ = pig_relay::serve_with_ready(cfg, Some(ready_tx)).await;
    });
    let relay_addr = ready_rx.await.expect("relay ready");
    let relay_url = format!("http://{relay_addr}");

    let no_redirect = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // Verify /api/v1/auth/providers advertises split registration flags + Google & GitHub.
    let providers: Value = no_redirect
        .get(format!("{relay_url}/api/v1/auth/providers"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(providers["allow_registration"], true);
    assert_eq!(providers["allow_password_registration"], false);
    assert_eq!(providers["allow_oauth_registration"], true);
    assert_eq!(providers["oauth"]["google"], true);
    assert_eq!(providers["oauth"]["github"], true);

    // Password registration must be rejected when allow_password_registration=false.
    let blocked_pw_reg = no_redirect
        .post(format!("{relay_url}/api/v1/auth/register"))
        .json(&json!({ "username": "spammer", "password": "password-1234" }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_pw_reg.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Google OAuth sign-in flow: start -> callback -> exchange code.
    let start_resp = no_redirect
        .get(format!("{relay_url}/api/v1/auth/oauth/google/start?next=%2F"))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), reqwest::StatusCode::FOUND);
    let auth_loc = start_resp
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let parsed_auth = url::Url::parse(&auth_loc).unwrap();
    let oauth_state = parsed_auth
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .expect("oauth state param");
    assert!(
        parsed_auth
            .query_pairs()
            .any(|(k, _)| k == "code_challenge"),
        "Google OAuth must include PKCE code_challenge"
    );

    let cb_resp = no_redirect
        .get(format!(
            "{relay_url}/api/v1/auth/oauth/google/callback?code=mock-code&state={oauth_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb_resp.status(), reqwest::StatusCode::FOUND);
    let cb_loc = cb_resp
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let fragment = cb_loc.split('#').nth(1).expect("oauth fragment");
    let exchange_code = url::form_urlencoded::parse(fragment.as_bytes())
        .find(|(k, _)| k == "oauth_code")
        .map(|(_, v)| v.into_owned())
        .expect("oauth_code in fragment");

    let exchanged: Value = no_redirect
        .post(format!("{relay_url}/api/v1/auth/oauth/exchange"))
        .json(&json!({ "code": exchange_code }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let session_token = exchanged["session_token"]
        .as_str()
        .expect("session_token")
        .to_string();
    assert_eq!(exchanged["user"]["username"], "octo.dev");
    assert_eq!(exchanged["user"]["display_name"], "Octo Dev");
    assert_eq!(
        exchanged["user"]["avatar_url"],
        "https://example.com/avatar.png"
    );

    // /api/v1/auth/me reports display_name, avatar_url, has_password=false, and linked google identity.
    let me: Value = no_redirect
        .get(format!("{relay_url}/api/v1/auth/me"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["display_name"], "Octo Dev");
    assert_eq!(me["avatar_url"], "https://example.com/avatar.png");
    assert_eq!(me["has_password"], false);
    assert_eq!(me["identities"].as_array().unwrap().len(), 1);
    assert_eq!(me["identities"][0]["provider"], "google");

    // Update profile display_name & avatar_url via PATCH /api/v1/auth/profile.
    let updated_profile: Value = no_redirect
        .patch(format!("{relay_url}/api/v1/auth/profile"))
        .bearer_auth(&session_token)
        .json(&json!({
            "display_name": "Octo Prime",
            "avatar_url": "https://example.com/prime.png"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated_profile["display_name"], "Octo Prime");
    assert_eq!(updated_profile["avatar_url"], "https://example.com/prime.png");

    // Cannot unlink Google when it is the sole sign-in method.
    let blocked_unlink = no_redirect
        .delete(format!("{relay_url}/api/v1/auth/oauth/google"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_unlink.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. Link GitHub account to the signed-in Google user.
    let link_start: Value = no_redirect
        .post(format!("{relay_url}/api/v1/auth/oauth/github/link/start"))
        .bearer_auth(&session_token)
        .json(&json!({ "next": "/" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let gh_auth_url = url::Url::parse(link_start["authorize_url"].as_str().unwrap()).unwrap();
    let gh_state = gh_auth_url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    let gh_cb = no_redirect
        .get(format!(
            "{relay_url}/api/v1/auth/oauth/github/callback?code=gh-code&state={gh_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(gh_cb.status(), reqwest::StatusCode::FOUND);
    assert!(
        gh_cb
            .headers()
            .get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("oauth_linked=github")
    );

    let me_after_link: Value = no_redirect
        .get(format!("{relay_url}/api/v1/auth/me"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me_after_link["identities"].as_array().unwrap().len(), 2);

    // 5. Set password on the OAuth-created account, then sign in with password + device rename + session management.
    let set_pw = no_redirect
        .post(format!("{relay_url}/api/v1/auth/password"))
        .bearer_auth(&session_token)
        .json(&json!({ "new_password": "new-secure-password-123" }))
        .send()
        .await
        .unwrap();
    assert_eq!(set_pw.status(), reqwest::StatusCode::OK);

    let pw_login: Value = no_redirect
        .post(format!("{relay_url}/api/v1/auth/login"))
        .json(&json!({
            "username": "octo.dev",
            "password": "new-secure-password-123",
            "device_name": "Desk-PC",
            "os": "linux",
            "arch": "x86_64"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let device_id = pw_login["device_id"].as_str().unwrap().to_string();

    // Rename device via PATCH /api/v1/devices/{id}.
    let rename_resp = no_redirect
        .patch(format!("{relay_url}/api/v1/devices/{device_id}"))
        .bearer_auth(&session_token)
        .json(&json!({ "name": "Studio-PC" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_resp.status(), reqwest::StatusCode::OK);
    let dev_list: Value = no_redirect
        .get(format!("{relay_url}/api/v1/devices"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_list["devices"][0]["name"], "Studio-PC");

    // Sessions list & revoke-others.
    let sessions: Value = no_redirect
        .get(format!("{relay_url}/api/v1/sessions"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);

    let revoke_others: Value = no_redirect
        .post(format!("{relay_url}/api/v1/sessions/revoke-others"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(revoke_others["revoked"], 1);

    // 6. Pure client (`client_only: true`) device-code & password sign-in must issue a session
    //    without polluting the controllable daemon `devices` list.
    let mobile_dc: Value = no_redirect
        .post(format!("{relay_url}/api/v1/auth/device/start"))
        .json(&json!({
            "device_name": "My Phone",
            "os": "android",
            "arch": "mobile",
            "client_only": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mobile_user_code = mobile_dc["user_code"].as_str().unwrap();
    let mobile_device_code = mobile_dc["device_code"].as_str().unwrap();
    let approve_mobile = no_redirect
        .post(format!("{relay_url}/api/v1/auth/device/approve"))
        .bearer_auth(&session_token)
        .json(&json!({ "user_code": mobile_user_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(approve_mobile.status(), reqwest::StatusCode::OK);
    let mobile_poll: Value = no_redirect
        .post(format!("{relay_url}/api/v1/auth/device/poll"))
        .json(&json!({ "device_code": mobile_device_code }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mobile_poll["status"], "approved");
    assert!(mobile_poll["session_token"].as_str().is_some());
    assert!(mobile_poll.get("device_id").is_none());
    assert!(mobile_poll.get("device_token").is_none());

    let dev_list_after_mobile: Value = no_redirect
        .get(format!("{relay_url}/api/v1/devices"))
        .bearer_auth(&session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        dev_list_after_mobile["devices"].as_array().unwrap().len(),
        1,
        "client-only mobile login must not add an offline device entry"
    );
}
