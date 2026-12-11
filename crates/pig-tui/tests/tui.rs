use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pig_daemon::{
    DaemonClient, DaemonConfig, DaemonEndpoint, DaemonMessage, serve, snapshot_events,
};
use pig_protocol::{ConversationItem, Event, Op, SessionStateSnapshot};
use pig_provider::mock;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

struct DaemonGuard {
    task: tokio::task::JoinHandle<Result<(), String>>,
    root: PathBuf,
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct TuiGuard {
    child: Box<dyn portable_pty::Child>,
}

impl Drop for TuiGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn setup() -> (PathBuf, PathBuf, PathBuf) {
    static NEXT_DIR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let port = mock::start_mock_server();
    let seq = NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "pig-tui-test-{}-{}-{seq}",
        std::process::id(),
        pig_core::model_io::now_ms()
    ));
    let workspace = root.join("workspace");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&workspace).expect("create TUI test workspace");
    std::fs::write(
        workspace.join(mock::MOCK_FILE_NAME),
        mock::MOCK_FILE_CONTENT,
    )
    .expect("write TUI mock fixture");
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
    .expect("write TUI test config");
    (root, workspace, data_dir)
}

async fn endpoint(data_dir: &Path) -> DaemonEndpoint {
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
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn until_event(
    stage: &str,
    client: &DaemonClient,
    tui: &mut TuiGuard,
    output: &Arc<Mutex<String>>,
    mut predicate: impl FnMut(&Event) -> bool,
) -> Event {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        if let Some(status) = tui.child.try_wait().expect("inspect TUI child") {
            panic!(
                "pig-tui exited early ({status:?}) while waiting for {stage}; seen={seen:?}; pty_output={:?}",
                output
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            );
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for TUI event ({stage}); seen={seen:?}; pty_output={:?}",
            output
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        );
        let Ok(message) = tokio::time::timeout(Duration::from_millis(250), client.recv()).await
        else {
            continue;
        };
        match message.expect("observer event stream closed") {
            DaemonMessage::Batch(batch) => {
                for event in batch.events {
                    seen.push(format!("{event:?}"));
                    if predicate(&event) {
                        return event;
                    }
                }
            }
            DaemonMessage::Snapshot(snapshot) => {
                for event in snapshot_events(&snapshot) {
                    seen.push(format!("{event:?}"));
                    if predicate(&event) {
                        return event;
                    }
                }
            }
            DaemonMessage::Subscription { .. }
            | DaemonMessage::RpcResult { .. }
            | DaemonMessage::PluginEvent { .. }
            | DaemonMessage::RoutineRunFinished { .. }
            | DaemonMessage::RoutinesUpdated
            | DaemonMessage::TeamUpdated { .. }
            | DaemonMessage::TeamStream(_)
            | DaemonMessage::ExpertStream(_)
            | DaemonMessage::DispatchState(_)
            | DaemonMessage::TerminalOutput { .. }
            | DaemonMessage::TerminalExit { .. } => {}
            DaemonMessage::Error { detail } => panic!("daemon error: {detail}"),
        }
    }
}

async fn until_snapshot(client: &DaemonClient) -> SessionStateSnapshot {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for TUI snapshot"
        );
        let Ok(message) = tokio::time::timeout(Duration::from_secs(1), client.recv()).await else {
            continue;
        };
        if let DaemonMessage::Snapshot(snapshot) = message.expect("observer snapshot closed") {
            return snapshot;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_tui_shares_a_session_and_detaches_without_stopping_core() {
    let (root, workspace, data_dir) = setup();
    let config = root.join("config.toml");
    let task = tokio::spawn(serve(DaemonConfig {
        data_dir: data_dir.clone(),
        cwd: workspace.clone(),
        config_path: Some(config.clone()),
        selftest: true,
    }));
    let _daemon = DaemonGuard { task, root };
    let endpoint = endpoint(&data_dir).await;
    let observer = DaemonClient::connect(endpoint, None)
        .await
        .expect("connect observer");

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 30,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("open TUI test PTY");
    let mut reader = pair.master.try_clone_reader().expect("clone PTY reader");
    let writer = Arc::new(Mutex::new(
        pair.master.take_writer().expect("take PTY writer"),
    ));
    let output = Arc::new(Mutex::new(String::new()));
    let output_reader = output.clone();
    let dsr_writer = writer.clone();
    std::thread::spawn(move || {
        let mut buffer = [0_u8; 4096];
        let mut answered_dsr = 0usize;
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 {
                break;
            }
            let total_dsr = {
                let mut guard = output_reader
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.push_str(&String::from_utf8_lossy(&buffer[..count]));
                guard.matches("\x1b[6n").count()
            };
            // Windows ConPTY created with PSEUDOCONSOLE_INHERIT_CURSOR emits
            // DSR (`\x1b[6n`) and blocks conhost/child DllMain startup until
            // the host replies with a cursor position report (`\x1b[row;colR`).
            while answered_dsr < total_dsr {
                answered_dsr += 1;
                if let Ok(mut w) = dsr_writer.lock() {
                    let _ = w.write_all(b"\x1b[1;1R");
                    let _ = w.flush();
                }
            }
        }
    });
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_pig-tui"));
    command.arg("--data-dir");
    command.arg(data_dir.as_os_str());
    command.arg("--cwd");
    command.arg(workspace.as_os_str());
    command.arg("--config");
    command.arg(config.as_os_str());
    command.arg("--new");
    command.cwd(&workspace);
    command.env("TERM", "xterm-256color");
    let child = pair
        .slave
        .spawn_command(command)
        .expect("spawn real pig-tui");
    drop(pair.slave);
    let mut tui = TuiGuard { child };

    let configured = until_event(
        "SessionConfigured",
        &observer,
        &mut tui,
        &output,
        |event| matches!(event, Event::SessionConfigured { .. }),
    )
    .await;
    let session_id = match configured {
        Event::SessionConfigured { session_id, .. } => session_id,
        _ => unreachable!(),
    };
    // Wait until pig-tui has entered raw mode, received SessionConfigured, and
    // rendered the session header before typing into the PTY (prevents Windows
    // ConPTY from dropping early keystrokes before EventStream is ready).
    let ready_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&session_id)
        {
            break;
        }
        assert!(
            matches!(tui.child.try_wait(), Ok(None)),
            "TUI exited before rendering session {session_id}: {}",
            output.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
        );
        assert!(
            Instant::now() < ready_deadline,
            "timed out waiting for TUI to render session {session_id}: {}",
            output.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    {
        let mut w = writer.lock().unwrap();
        w.write_all(b"SCENARIO_Q\r").unwrap();
        w.flush().unwrap();
    }
    let requested = until_event(
        "QuestionRequested",
        &observer,
        &mut tui,
        &output,
        |event| matches!(event, Event::QuestionRequested { .. }),
    )
    .await;
    let request_id = match requested {
        Event::QuestionRequested { request_id, .. } => request_id,
        _ => unreachable!(),
    };
    assert!(
        matches!(tui.child.try_wait(), Ok(None)),
        "TUI exited early: {}",
        output.lock().unwrap()
    );
    {
        let mut w = writer.lock().unwrap();
        w.write_all(format!("/answer {request_id} Option A | Yes\r").as_bytes())
            .unwrap();
        w.flush().unwrap();
    }
    until_event("QuestionResolved", &observer, &mut tui, &output, |event| {
        matches!(
            event,
            Event::QuestionResolved { request_id: resolved, .. } if resolved == &request_id
        )
    })
    .await;

    {
        let mut w = writer.lock().unwrap();
        w.write_all(b"/quit\r").unwrap();
        w.flush().unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = tui.child.try_wait().expect("inspect TUI process") {
            assert!(status.success(), "TUI failed: {}", output.lock().unwrap());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "TUI did not detach: {}",
            output.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!_daemon.task.is_finished());
    observer
        .send_op(Op::OpenSession {
            session_id: session_id.clone(),
        })
        .unwrap();
    let restored = until_snapshot(&observer).await;
    assert_eq!(restored.session_id, session_id);
    assert!(restored.items.iter().any(|item| matches!(
        item,
        ConversationItem::User { text, .. } if text == mock::SCENARIO_Q_TRIGGER
    )));
}
