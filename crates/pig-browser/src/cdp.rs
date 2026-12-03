use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

const CDP_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DIAGNOSTIC_ENTRIES: usize = 100;

#[derive(Clone, Debug)]
pub struct CdpEvent {
    pub method: String,
    #[allow(dead_code)]
    pub params: Value,
    pub session_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ConsoleEntry {
    pub level: String,
    pub text: String,
}

impl ConsoleEntry {
    pub fn is_error(&self) -> bool {
        matches!(self.level.as_str(), "error" | "exception" | "assert")
    }
}

#[derive(Clone, Debug)]
pub struct NetworkEntry {
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub mime_type: Option<String>,
    pub error_text: Option<String>,
}

impl NetworkEntry {
    pub fn is_error(&self) -> bool {
        self.error_text.is_some() || self.status.is_some_and(|code| code >= 400)
    }
}

struct DiagnosticBuffers {
    console: VecDeque<ConsoleEntry>,
    network: VecDeque<NetworkEntry>,
    inflight_requests: HashMap<String, (String, String)>,
}

impl DiagnosticBuffers {
    fn new() -> Self {
        Self {
            console: VecDeque::new(),
            network: VecDeque::new(),
            inflight_requests: HashMap::new(),
        }
    }

    fn push_console(&mut self, entry: ConsoleEntry) {
        if self.console.len() >= MAX_DIAGNOSTIC_ENTRIES {
            self.console.pop_front();
        }
        self.console.push_back(entry);
    }

    fn push_network(&mut self, entry: NetworkEntry) {
        if self.network.len() >= MAX_DIAGNOSTIC_ENTRIES {
            self.network.pop_front();
        }
        self.network.push_back(entry);
    }
}

/// Minimal async Chrome DevTools Protocol JSON-RPC transport multiplexed over
/// one WebSocket connection to the browser debugging endpoint.
#[derive(Clone)]
pub struct CdpClient {
    outgoing: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    events: broadcast::Sender<CdpEvent>,
    next_id: Arc<AtomicU64>,
    last_dialog: Arc<Mutex<Option<String>>>,
    diagnostics: Arc<Mutex<DiagnosticBuffers>>,
}

impl CdpClient {
    pub async fn connect(ws_url: &str) -> Result<Self, String> {
        let (stream, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|error| {
                format!("Failed to connect to browser DevTools at {ws_url}: {error}")
            })?;

        let (mut ws_write, mut ws_read) = stream.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel::<CdpEvent>(256);
        let last_dialog: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let diagnostics = Arc::new(Mutex::new(DiagnosticBuffers::new()));

        let writer_pending = pending.clone();
        tokio::spawn(async move {
            while let Some(frame) = rx.recv().await {
                if ws_write.send(Message::Text(frame.into())).await.is_err() {
                    break;
                }
            }
            let mut guard = writer_pending.lock().await;
            for (_, sender) in guard.drain() {
                let _ = sender.send(Err("Browser CDP connection closed".to_string()));
            }
        });

        let reader_pending = pending.clone();
        let reader_events = events_tx.clone();
        let reader_tx = tx.clone();
        let reader_next_id = Arc::new(AtomicU64::new(1));
        let client_next_id = reader_next_id.clone();
        let reader_dialog = last_dialog.clone();
        let reader_diagnostics = diagnostics.clone();

        tokio::spawn(async move {
            while let Some(Ok(frame)) = ws_read.next().await {
                let text = match frame {
                    Message::Text(text) => text.to_string(),
                    Message::Binary(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    let responder = reader_pending.lock().await.remove(&id);
                    if let Some(responder) = responder {
                        if let Some(error) = value.get("error") {
                            let msg = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("Unknown CDP error");
                            let _ = responder.send(Err(format!("CDP error: {msg}")));
                        } else {
                            let result = value.get("result").cloned().unwrap_or(Value::Null);
                            let _ = responder.send(Ok(result));
                        }
                    }
                } else if let Some(method) = value.get("method").and_then(Value::as_str) {
                    let params = value.get("params").cloned().unwrap_or(Value::Null);
                    let session_id = value
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .map(str::to_string);

                    match method {
                        "Page.javascriptDialogOpening" => {
                            let dialog_type = params
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("dialog");
                            let dialog_msg = params
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            *reader_dialog.lock().await =
                                Some(format!("[{dialog_type}] {dialog_msg}"));
                            let dismiss_id = reader_next_id.fetch_add(1, Ordering::Relaxed);
                            let mut dismiss = json!({
                                "id": dismiss_id,
                                "method": "Page.handleJavaScriptDialog",
                                "params": { "accept": false }
                            });
                            if let Some(sid) = &session_id {
                                dismiss["sessionId"] = Value::String(sid.clone());
                            }
                            let _ = reader_tx.send(dismiss.to_string());
                        }
                        "Runtime.consoleAPICalled" => {
                            let level = params
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("log")
                                .to_string();
                            let text = format_console_args(params.get("args"));
                            reader_diagnostics
                                .lock()
                                .await
                                .push_console(ConsoleEntry { level, text });
                        }
                        "Runtime.exceptionThrown" => {
                            let details = params.get("exceptionDetails");
                            let text = details
                                .and_then(|d| {
                                    d.get("exception")
                                        .and_then(|e| e.get("description"))
                                        .and_then(Value::as_str)
                                        .or_else(|| d.get("text").and_then(Value::as_str))
                                })
                                .unwrap_or("Uncaught exception")
                                .to_string();
                            reader_diagnostics.lock().await.push_console(ConsoleEntry {
                                level: "exception".to_string(),
                                text,
                            });
                        }
                        "Network.requestWillBeSent" => {
                            if let (Some(req_id), Some(req)) = (
                                params.get("requestId").and_then(Value::as_str),
                                params.get("request"),
                            ) {
                                let method_name = req
                                    .get("method")
                                    .and_then(Value::as_str)
                                    .unwrap_or("GET")
                                    .to_string();
                                let url = req
                                    .get("url")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                if !url.starts_with("data:") {
                                    let mut guard = reader_diagnostics.lock().await;
                                    if guard.inflight_requests.len() > MAX_DIAGNOSTIC_ENTRIES * 4 {
                                        guard.inflight_requests.clear();
                                    }
                                    guard
                                        .inflight_requests
                                        .insert(req_id.to_string(), (method_name, url));
                                }
                            }
                        }
                        "Network.responseReceived" => {
                            if let (Some(req_id), Some(resp)) = (
                                params.get("requestId").and_then(Value::as_str),
                                params.get("response"),
                            ) {
                                let mut guard = reader_diagnostics.lock().await;
                                let (method_name, fallback_url) = guard
                                    .inflight_requests
                                    .remove(req_id)
                                    .unwrap_or_else(|| ("GET".to_string(), String::new()));
                                let url = resp
                                    .get("url")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .unwrap_or(fallback_url);
                                if !url.starts_with("data:") {
                                    let status = resp
                                        .get("status")
                                        .and_then(Value::as_u64)
                                        .and_then(|n| u16::try_from(n).ok());
                                    let mime_type = resp
                                        .get("mimeType")
                                        .and_then(Value::as_str)
                                        .map(str::to_string);
                                    guard.push_network(NetworkEntry {
                                        method: method_name,
                                        url,
                                        status,
                                        mime_type,
                                        error_text: None,
                                    });
                                }
                            }
                        }
                        "Network.loadingFailed" => {
                            if let Some(req_id) = params.get("requestId").and_then(Value::as_str) {
                                let mut guard = reader_diagnostics.lock().await;
                                if let Some((method_name, url)) =
                                    guard.inflight_requests.remove(req_id)
                                {
                                    let err = params
                                        .get("errorText")
                                        .and_then(Value::as_str)
                                        .unwrap_or("request failed")
                                        .to_string();
                                    guard.push_network(NetworkEntry {
                                        method: method_name,
                                        url,
                                        status: None,
                                        mime_type: None,
                                        error_text: Some(err),
                                    });
                                }
                            }
                        }
                        _ => {}
                    }

                    let _ = reader_events.send(CdpEvent {
                        method: method.to_string(),
                        params,
                        session_id,
                    });
                }
            }
            let mut guard = reader_pending.lock().await;
            for (_, sender) in guard.drain() {
                let _ = sender.send(Err("Browser CDP connection closed".to_string()));
            }
        });

        Ok(Self {
            outgoing: tx,
            pending,
            events: events_tx,
            next_id: client_next_id,
            last_dialog,
            diagnostics,
        })
    }

    pub async fn send(
        &self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut payload = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            payload["sessionId"] = Value::String(sid.to_string());
        }

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if self.outgoing.send(payload.to_string()).is_err() {
            self.pending.lock().await.remove(&id);
            return Err("Browser CDP connection is closed".to_string());
        }

        match tokio::time::timeout(CDP_COMMAND_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(format!("CDP request `{method}` cancelled")),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!(
                    "CDP request `{method}` timed out after {}s",
                    CDP_COMMAND_TIMEOUT.as_secs()
                ))
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CdpEvent> {
        self.events.subscribe()
    }

    pub async fn take_last_dialog(&self) -> Option<String> {
        self.last_dialog.lock().await.take()
    }

    pub async fn console_entries(&self, only_errors: bool, clear: bool) -> Vec<ConsoleEntry> {
        let mut guard = self.diagnostics.lock().await;
        let out = guard
            .console
            .iter()
            .filter(|e| !only_errors || e.is_error())
            .cloned()
            .collect();
        if clear {
            guard.console.clear();
        }
        out
    }

    pub async fn network_entries(&self, only_errors: bool, clear: bool) -> Vec<NetworkEntry> {
        let mut guard = self.diagnostics.lock().await;
        let out = guard
            .network
            .iter()
            .filter(|e| !only_errors || e.is_error())
            .cloned()
            .collect();
        if clear {
            guard.network.clear();
        }
        out
    }
}

fn format_console_args(args: Option<&Value>) -> String {
    let Some(list) = args.and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::with_capacity(list.len());
    for arg in list {
        if let Some(s) = arg.get("value").and_then(Value::as_str) {
            parts.push(s.to_string());
        } else if let Some(v) = arg.get("value")
            && !v.is_null()
        {
            parts.push(v.to_string());
        } else if let Some(desc) = arg.get("description").and_then(Value::as_str) {
            parts.push(desc.to_string());
        } else if let Some(kind) = arg.get("type").and_then(Value::as_str) {
            parts.push(kind.to_string());
        }
    }
    let joined = parts.join(" ");
    if joined.chars().count() > 500 {
        let truncated: String = joined.chars().take(499).collect();
        format!("{truncated}…")
    } else {
        joined
    }
}
