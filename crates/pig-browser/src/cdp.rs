use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

const CDP_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct CdpEvent {
    pub method: String,
    #[allow(dead_code)]
    pub params: Value,
    pub session_id: Option<String>,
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
}

impl CdpClient {
    pub async fn connect(ws_url: &str) -> Result<Self, String> {
        let (stream, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|error| format!("Failed to connect to browser DevTools at {ws_url}: {error}"))?;

        let (mut ws_write, mut ws_read) = stream.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel::<CdpEvent>(256);
        let last_dialog: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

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

                    // Auto-dismiss modal JavaScript dialogs (alert/confirm/prompt) so an
                    // unattended agent session never deadlocks on a blocking modal.
                    if method == "Page.javascriptDialogOpening" {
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
}
