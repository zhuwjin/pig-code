//! Single live LSP server client: `initialize` handshake, Roslyn `solution/open`
//! support, hash-tracked document synchronization, and typed LSP queries.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::presets::{LspAdapter, ResolvedServerSpec};
use super::transport::StdioLspTransport;

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(60);
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

struct OpenDocState {
    version: i32,
    content_hash: u64,
}

pub struct LspClient {
    pub spec: ResolvedServerSpec,
    transport: StdioLspTransport,
    docs: AsyncMutex<HashMap<String, OpenDocState>>,
    supports_pull_diagnostics: bool,
    started_at: Instant,
    last_used: Mutex<Instant>,
}

impl LspClient {
    pub async fn start(spec: ResolvedServerSpec, spawn_cwd: &Path) -> Result<Self, String> {
        let cwd = if spawn_cwd.is_dir() {
            spawn_cwd.to_path_buf()
        } else {
            std::env::temp_dir()
        };
        let transport = StdioLspTransport::spawn(&spec.command, &spec.args, &spec.env, &cwd)?;
        let root_uri = path_to_file_uri(&spec.root_dir);
        let root_name = spec
            .root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");

        let mut init_params = json!({
            "processId": std::process::id(),
            "clientInfo": {
                "name": "Pig Code",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "rootUri": root_uri,
            "rootPath": spec.root_dir.display().to_string(),
            "workspaceFolders": [{
                "uri": root_uri,
                "name": root_name,
            }],
            "capabilities": {
                "general": {
                    "positionEncodings": ["utf-16"],
                },
                "window": {
                    "workDoneProgress": true,
                },
                "workspace": {
                    "workspaceFolders": true,
                    "configuration": true,
                },
                "textDocument": {
                    "synchronization": {
                        "dynamicRegistration": false,
                        "didSave": true,
                    },
                    "definition": { "linkSupport": true },
                    "implementation": { "linkSupport": true },
                    "references": {},
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "publishDiagnostics": { "relatedInformation": true },
                    "diagnostic": { "dynamicRegistration": false },
                },
            },
        });
        if let Some(opts) = &spec.initialization_options {
            init_params["initializationOptions"] = opts.clone();
        }

        let init_result = transport
            .request("initialize", init_params, INITIALIZE_TIMEOUT)
            .await?;
        let supports_pull_diagnostics = init_result
            .pointer("/capabilities/diagnosticProvider")
            .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));

        transport.notify("initialized", json!({})).await?;

        // Roslyn requires an explicit `solution/open` or `project/open`
        // notification after `initialized` before cross-file symbols resolve.
        if spec.adapter == LspAdapter::Roslyn
            && let Some(target) = &spec.csharp_target
        {
            if let Some(solution) = &target.solution {
                let _ = transport
                    .notify(
                        "solution/open",
                        json!({ "solution": path_to_file_uri(solution) }),
                    )
                    .await;
            } else if let Some(project) = &target.project {
                let _ = transport
                    .notify(
                        "project/open",
                        json!({ "projects": [path_to_file_uri(project)] }),
                    )
                    .await;
            }
        }

        let now = Instant::now();
        Ok(Self {
            spec,
            transport,
            docs: AsyncMutex::new(HashMap::new()),
            supports_pull_diagnostics,
            started_at: now,
            last_used: Mutex::new(now),
        })
    }

    pub fn is_closed(&self) -> bool {
        self.transport.is_closed()
    }

    pub fn age(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn active_progress(&self) -> Vec<String> {
        self.transport.active_progress_labels()
    }

    pub fn has_seen_progress(&self) -> bool {
        self.transport.has_seen_progress()
    }

    pub async fn wait_for_indexing(&self, max_wait: Duration, settle: Duration) -> bool {
        self.transport.wait_for_progress_idle(max_wait, settle).await
    }

    pub fn touch(&self) {
        if let Ok(mut guard) = self.last_used.lock() {
            *guard = Instant::now();
        }
    }

    pub fn idle_for(&self) -> Duration {
        self.last_used
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or_default()
    }

    /// Synchronize the latest on-disk contents of `file_path` with the server
    /// (`didOpen` on first view, `didChange` whenever the content hash changed).
    pub async fn sync_document(
        &self,
        file_path: &Path,
        language_id: &str,
        text: &str,
    ) -> Result<String, String> {
        self.touch();
        let uri = path_to_file_uri(file_path);
        let hash = hash_text(text);
        let mut docs = self.docs.lock().await;
        match docs.get_mut(&uri) {
            None => {
                self.transport
                    .notify(
                        "textDocument/didOpen",
                        json!({
                            "textDocument": {
                                "uri": uri,
                                "languageId": language_id,
                                "version": 1,
                                "text": text,
                            }
                        }),
                    )
                    .await?;
                docs.insert(
                    uri.clone(),
                    OpenDocState {
                        version: 1,
                        content_hash: hash,
                    },
                );
            }
            Some(state) if state.content_hash != hash => {
                state.version += 1;
                state.content_hash = hash;
                self.transport
                    .notify(
                        "textDocument/didChange",
                        json!({
                            "textDocument": {
                                "uri": uri,
                                "version": state.version,
                            },
                            "contentChanges": [{ "text": text }],
                        }),
                    )
                    .await?;
            }
            Some(_) => {}
        }
        Ok(uri)
    }

    pub async fn definition(&self, uri: &str, line0: u32, char0: u32) -> Result<Value, String> {
        self.touch();
        self.transport
            .request(
                "textDocument/definition",
                position_params(uri, line0, char0),
                QUERY_TIMEOUT,
            )
            .await
    }

    pub async fn implementation(
        &self,
        uri: &str,
        line0: u32,
        char0: u32,
    ) -> Result<Value, String> {
        self.touch();
        self.transport
            .request(
                "textDocument/implementation",
                position_params(uri, line0, char0),
                QUERY_TIMEOUT,
            )
            .await
    }

    pub async fn references(&self, uri: &str, line0: u32, char0: u32) -> Result<Value, String> {
        self.touch();
        self.transport
            .request(
                "textDocument/references",
                json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line0, "character": char0 },
                    "context": { "includeDeclaration": true },
                }),
                QUERY_TIMEOUT,
            )
            .await
    }

    pub async fn hover(&self, uri: &str, line0: u32, char0: u32) -> Result<Value, String> {
        self.touch();
        self.transport
            .request(
                "textDocument/hover",
                position_params(uri, line0, char0),
                QUERY_TIMEOUT,
            )
            .await
    }

    pub async fn document_symbol(&self, uri: &str) -> Result<Value, String> {
        self.touch();
        self.transport
            .request(
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": uri } }),
                QUERY_TIMEOUT,
            )
            .await
    }

    pub async fn diagnostics(&self, uri: &str) -> Result<Vec<Value>, String> {
        self.touch();
        if self.supports_pull_diagnostics
            && let Ok(res) = self
                .transport
                .request(
                    "textDocument/diagnostic",
                    json!({ "textDocument": { "uri": uri } }),
                    QUERY_TIMEOUT,
                )
                .await
            && let Some(items) = res.get("items").and_then(Value::as_array)
        {
            return Ok(items.clone());
        }
        // Fallback to push-diagnostics cache (briefly yield so a freshly opened
        // document's publishDiagnostics notification can land).
        let cached = self.transport.cached_diagnostics(uri);
        if !cached.is_empty() {
            return Ok(cached);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        Ok(self.transport.cached_diagnostics(uri))
    }

    pub async fn shutdown(&self) {
        self.transport.shutdown().await;
    }
}

fn position_params(uri: &str, line0: u32, char0: u32) -> Value {
    json!({
        "textDocument": { "uri": uri },
        "position": { "line": line0, "character": char0 },
    })
}

fn hash_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Convert a local filesystem path into a canonical `file://` URI (handling
/// Windows drive letters and percent-encoding spaces/special bytes).
pub fn path_to_file_uri(path: &Path) -> String {
    let normalized = super::presets::canonical_or_owned(path);
    let raw = normalized.to_string_lossy().replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw);
    let mut encoded = String::with_capacity(raw.len() + 16);
    if raw.starts_with('/') {
        encoded.push_str("file://");
    } else {
        encoded.push_str("file:///");
    }
    for (idx, byte) in raw.bytes().enumerate() {
        let is_drive_colon = idx == 1 && byte == b':' && raw.as_bytes()[0].is_ascii_alphabetic();
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~')
            || is_drive_colon
        {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{:02X}", byte));
        }
    }
    encoded
}

/// Decode a `file://` URI back into a local filesystem `PathBuf`.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(path_part);
    // On Windows `file:///C:/foo` decodes to `/C:/foo` — strip the leading `/`.
    let trimmed = if decoded.len() >= 3
        && decoded.starts_with('/')
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
    {
        &decoded[1..]
    } else {
        &decoded
    };
    Some(PathBuf::from(trimmed))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
