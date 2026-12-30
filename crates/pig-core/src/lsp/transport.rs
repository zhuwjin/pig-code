//! Async bidirectional stdio JSON-RPC 2.0 transport with LSP `Content-Length`
//! framing, environment variable scrubbing, server-initiated request handling,
//! and `textDocument/publishDiagnostics` caching.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use crate::NoConsoleExt as _;

/// Maximum single LSP JSON-RPC payload accepted from a language server (16 MiB).
const MAX_LSP_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Environment variable substrings scrubbed before spawning a language server
/// so model API keys and host secrets are never exposed to third-party binaries.
const SCRUBBED_ENV_NEEDLES: &[&str] = &[
    "API_KEY",
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "CREDENTIAL",
    "PRIVATE_KEY",
    "OPENAI_",
    "ANTHROPIC_",
    "DEEPSEEK_",
    "MOONSHOT_",
    "GEMINI_",
];

pub struct StdioLspTransport {
    next_id: AtomicI64,
    stdin: Arc<AsyncMutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>,
    diagnostics: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    child: Arc<AsyncMutex<Child>>,
    reader_task: tokio::task::JoinHandle<()>,
}

impl StdioLspTransport {
    pub fn spawn(command: &Path, args: &[String], cwd: &Path) -> Result<Self, String> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        cmd.no_console();

        // Scrub sensitive env vars while preserving PATH / toolchain vars.
        for (key, _) in std::env::vars_os() {
            let upper = key.to_string_lossy().to_ascii_uppercase();
            if SCRUBBED_ENV_NEEDLES.iter().any(|needle| upper.contains(needle)) {
                cmd.env_remove(&key);
            }
        }

        let mut child = cmd.spawn().map_err(|error| {
            format!(
                "Failed to spawn LSP server `{}` in `{}`: {error}",
                command.display(),
                cwd.display()
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "LSP server stdin pipe unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "LSP server stdout pipe unavailable".to_string())?;

        let stdin = Arc::new(AsyncMutex::new(stdin));
        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let diagnostics: Arc<Mutex<HashMap<String, Vec<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let reader_stdin = Arc::clone(&stdin);
        let reader_pending = Arc::clone(&pending);
        let reader_diags = Arc::clone(&diagnostics);
        let reader_closed = Arc::clone(&closed);

        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(msg)) = read_lsp_message(&mut reader).await {
                if let Some(method) = msg.get("method").and_then(Value::as_str) {
                    if let Some(req_id) = msg.get("id").cloned() {
                        // Server-initiated request: reply cleanly so servers
                        // like rust-analyzer / gopls / Roslyn never deadlock.
                        let result = default_server_request_reply(method, msg.get("params"));
                        let reply = json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": result,
                        });
                        let _ = write_lsp_message(&reader_stdin, &reply).await;
                    } else if method == "textDocument/publishDiagnostics"
                        && let Some(params) = msg.get("params")
                        && let Some(uri) = params.get("uri").and_then(Value::as_str)
                    {
                        let items = params
                            .get("diagnostics")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        let mut guard = reader_diags
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.insert(normalize_uri_key(uri), items);
                    }
                    continue;
                }

                // Response to one of our requests.
                if let Some(id) = msg.get("id").and_then(Value::as_i64) {
                    let tx = {
                        let mut map = reader_pending
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        map.remove(&id)
                    };
                    if let Some(tx) = tx {
                        let outcome = if let Some(err) = msg.get("error") {
                            let code = err.get("code").and_then(Value::as_i64).unwrap_or(-1);
                            let message = err
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("LSP error");
                            Err(format!("LSP error ({code}): {message}"))
                        } else {
                            Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                        };
                        let _ = tx.send(outcome);
                    }
                }
            }

            reader_closed.store(true, Ordering::SeqCst);
            let waiters: Vec<_> = {
                let mut map = reader_pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                map.drain().collect()
            };
            for (_, tx) in waiters {
                let _ = tx.send(Err("LSP server exited unexpectedly".to_string()));
            }
        });

        Ok(Self {
            next_id: AtomicI64::new(1),
            stdin,
            pending,
            diagnostics,
            closed,
            child: Arc::new(AsyncMutex::new(child)),
            reader_task,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if self.is_closed() {
            return Err("LSP server connection is closed".to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.insert(id, tx);
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = write_lsp_message(&self.stdin, &payload).await {
            let mut map = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.remove(&id);
            self.closed.store(true, Ordering::SeqCst);
            return Err(err);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("LSP server closed while awaiting response".to_string()),
            Err(_) => {
                let mut map = self
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                map.remove(&id);
                Err(format!(
                    "LSP request `{method}` timed out after {}s (the server may still be indexing)",
                    timeout.as_secs()
                ))
            }
        }
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        if self.is_closed() {
            return Err("LSP server connection is closed".to_string());
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        write_lsp_message(&self.stdin, &payload).await
    }

    pub fn cached_diagnostics(&self, uri: &str) -> Vec<Value> {
        let guard = self
            .diagnostics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(&normalize_uri_key(uri))
            .cloned()
            .unwrap_or_default()
    }

    pub async fn shutdown(&self) {
        if !self.is_closed() {
            let _ = self
                .request("shutdown", Value::Null, Duration::from_secs(3))
                .await;
            let _ = self.notify("exit", Value::Null).await;
        }
        self.closed.store(true, Ordering::SeqCst);
        let mut child = self.child.lock().await;
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let _ = child.kill().await;
    }
}

impl Drop for StdioLspTransport {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.reader_task.abort();
    }
}

fn default_server_request_reply(method: &str, params: Option<&Value>) -> Value {
    match method {
        "workspace/configuration" => {
            let count = params
                .and_then(|p| p.get("items"))
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            Value::Array(vec![Value::Null; count])
        }
        "workspace/applyEdit" => json!({ "applied": false, "failureReason": "read-only LSP client" }),
        _ => Value::Null,
    }
}

fn normalize_uri_key(uri: &str) -> String {
    if cfg!(windows) {
        uri.to_ascii_lowercase()
    } else {
        uri.to_string()
    }
}

async fn write_lsp_message(stdin: &Arc<AsyncMutex<ChildStdin>>, message: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(message).map_err(|e| format!("LSP JSON encode failed: {e}"))?;
    let header = format!("Content-Length: {}\r\n\r\n", body.len());
    let mut writer = stdin.lock().await;
    writer
        .write_all(header.as_bytes())
        .await
        .map_err(|e| format!("LSP write header failed: {e}"))?;
    writer
        .write_all(&body)
        .await
        .map_err(|e| format!("LSP write body failed: {e}"))?;
    writer
        .flush()
        .await
        .map_err(|e| format!("LSP flush failed: {e}"))
}

async fn read_lsp_message<R: AsyncBufReadExt + Unpin>(reader: &mut R) -> Result<Option<Value>, String> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("LSP read header failed: {e}"))?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse::<usize>().ok();
        }
    }
    let len = content_length.ok_or_else(|| "Missing Content-Length in LSP frame".to_string())?;
    if len > MAX_LSP_FRAME_BYTES {
        return Err(format!("LSP frame exceeds {MAX_LSP_FRAME_BYTES} byte limit"));
    }
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .await
        .map_err(|e| format!("LSP read body failed: {e}"))?;
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| format!("LSP JSON decode failed: {e}"))
}
