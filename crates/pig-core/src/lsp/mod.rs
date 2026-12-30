//! Built-in LSP (Language Server Protocol) manager for Pig Code.
//!
//! Lazily spawns configured or auto-detected stdio language servers per
//! `(server_id, project_root, optional_solution)` with scrubbed environments,
//! hash-tracked document sync, C#/.NET `.csproj` -> `.sln`/`.slnx` attribution
//! (Roslyn / `csharp-ls` / OmniSharp), bounded output rendering, and automatic
//! idle shutdown.

pub mod client;
pub mod presets;
pub mod transport;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use pig_protocol::LspConfig;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;

pub use presets::{LspAdapter, probe_server_statuses};

use self::client::{LspClient, file_uri_to_path};
use self::presets::{canonical_or_owned, effective_config, resolve_server_for_file};

/// Maximum rendered location rows before truncating with an omission note.
pub const MAX_LOCATIONS: usize = 100;
/// Maximum total characters returned by a single `Lsp` tool call.
pub const MAX_RESULT_CHARS: usize = 16_000;
/// Maximum source file size accepted for LSP document synchronization (2 MiB).
pub const MAX_LSP_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LspOperation {
    GoToDefinition,
    FindReferences,
    GoToImplementation,
    Hover,
    DocumentSymbol,
    Diagnostics,
}

impl LspOperation {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "goToDefinition" => Ok(Self::GoToDefinition),
            "findReferences" => Ok(Self::FindReferences),
            "goToImplementation" => Ok(Self::GoToImplementation),
            "hover" => Ok(Self::Hover),
            "documentSymbol" => Ok(Self::DocumentSymbol),
            "diagnostics" => Ok(Self::Diagnostics),
            other => Err(format!(
                "Unsupported LSP operation `{other}`. Expected one of: goToDefinition, findReferences, goToImplementation, hover, documentSymbol, diagnostics."
            )),
        }
    }

    pub fn requires_position(self) -> bool {
        matches!(
            self,
            Self::GoToDefinition
                | Self::FindReferences
                | Self::GoToImplementation
                | Self::Hover
        )
    }
}

pub struct LspQuery {
    pub operation: LspOperation,
    pub file_path: PathBuf,
    /// 1-based line number (required for position-based operations).
    pub line: Option<u32>,
    /// 1-based UTF-16 column number (required for position-based operations).
    pub character: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PoolKey {
    server_id: String,
    root_dir: PathBuf,
    solution: Option<PathBuf>,
}

/// Session-scoped lazily-managed LSP client pool.
pub struct LspSessionManager {
    config: RwLock<LspConfig>,
    trusted: RwLock<bool>,
    clients: AsyncMutex<HashMap<PoolKey, Arc<LspClient>>>,
}

impl Default for LspSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LspSessionManager {
    pub fn new() -> Self {
        Self {
            config: RwLock::new(LspConfig::default()),
            trusted: RwLock::new(false),
            clients: AsyncMutex::new(HashMap::new()),
        }
    }

    pub fn set_config(&self, config: LspConfig, trusted: bool) {
        if let Ok(mut guard) = self.config.write() {
            *guard = config;
        }
        if let Ok(mut guard) = self.trusted.write() {
            *guard = trusted;
        }
    }

    pub fn config(&self) -> LspConfig {
        self.config
            .read()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    /// Execute one read-only LSP query against a workspace file.
    pub async fn query(&self, workspace_root: &Path, req: LspQuery) -> Result<String, String> {
        let base_cfg = self.config();
        let trusted = self.trusted.read().map(|t| *t).unwrap_or(false);
        let cfg = effective_config(&base_cfg, workspace_root, trusted);

        // Read current on-disk file content with a 2 MiB size guard.
        let meta = std::fs::metadata(&req.file_path).map_err(|e| {
            format!(
                "Cannot access `{}` for LSP query: {e}",
                req.file_path.display()
            )
        })?;
        if meta.len() as usize > MAX_LSP_DOCUMENT_BYTES {
            return Err(format!(
                "File `{}` exceeds the {} MiB LSP document limit.",
                req.file_path.display(),
                MAX_LSP_DOCUMENT_BYTES / (1024 * 1024)
            ));
        }
        let text = std::fs::read_to_string(&req.file_path).map_err(|e| {
            format!(
                "Failed to read UTF-8 source `{}`: {e}",
                req.file_path.display()
            )
        })?;

        let spec = resolve_server_for_file(&cfg, workspace_root, &req.file_path)?;
        let header_notes = csharp_notes(workspace_root, &spec);

        // Evict idle or dead servers before acquiring the target instance.
        self.reap_idle_clients(Duration::from_secs(cfg.idle_timeout_secs.max(30)))
            .await;

        let client = self.get_or_start_client(&spec).await?;
        let uri = client
            .sync_document(&req.file_path, &spec.language_id, &text)
            .await?;

        let line0 = req.line.unwrap_or(1).saturating_sub(1);
        let char0 = req.character.unwrap_or(1).saturating_sub(1);

        let body = match req.operation {
            LspOperation::GoToDefinition => {
                let raw = client.definition(&uri, line0, char0).await?;
                render_locations(&raw, workspace_root, "No definition found at this position.")
            }
            LspOperation::FindReferences => {
                let raw = client.references(&uri, line0, char0).await?;
                render_locations(&raw, workspace_root, "No references found at this position.")
            }
            LspOperation::GoToImplementation => {
                let raw = client.implementation(&uri, line0, char0).await?;
                render_locations(
                    &raw,
                    workspace_root,
                    "No implementations found at this position.",
                )
            }
            LspOperation::Hover => {
                let raw = client.hover(&uri, line0, char0).await?;
                render_hover(&raw)
            }
            LspOperation::DocumentSymbol => {
                let raw = client.document_symbol(&uri).await?;
                render_document_symbols(&raw, &req.file_path, workspace_root)
            }
            LspOperation::Diagnostics => {
                let items = client.diagnostics(&uri).await?;
                render_diagnostics(&items, &req.file_path, workspace_root)
            }
        };

        let combined = if header_notes.is_empty() {
            body
        } else {
            format!("{}\n\n{body}", header_notes.join("\n"))
        };
        Ok(truncate_result(&combined, MAX_RESULT_CHARS))
    }

    async fn get_or_start_client(
        &self,
        spec: &presets::ResolvedServerSpec,
    ) -> Result<Arc<LspClient>, String> {
        let key = PoolKey {
            server_id: spec.id.clone(),
            root_dir: canonical_or_owned(&spec.root_dir),
            solution: spec
                .csharp_target
                .as_ref()
                .and_then(|t| t.solution.as_ref())
                .map(|p| canonical_or_owned(p)),
        };

        {
            let mut pool = self.clients.lock().await;
            if let Some(existing) = pool.get(&key) {
                if !existing.is_closed() {
                    existing.touch();
                    return Ok(Arc::clone(existing));
                }
                pool.remove(&key);
            }
        }

        let started = Arc::new(LspClient::start(spec.clone()).await?);
        let mut pool = self.clients.lock().await;
        pool.insert(key, Arc::clone(&started));
        Ok(started)
    }

    async fn reap_idle_clients(&self, idle_limit: Duration) {
        let stale: Vec<Arc<LspClient>> = {
            let mut pool = self.clients.lock().await;
            let keys: Vec<PoolKey> = pool
                .iter()
                .filter(|(_, client)| client.is_closed() || client.idle_for() > idle_limit)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter().filter_map(|k| pool.remove(&k)).collect()
        };
        for client in stale {
            client.shutdown().await;
        }
    }

    pub async fn shutdown_all(&self) {
        let all: Vec<Arc<LspClient>> = {
            let mut pool = self.clients.lock().await;
            pool.drain().map(|(_, c)| c).collect()
        };
        for client in all {
            client.shutdown().await;
        }
    }
}

fn csharp_notes(workspace_root: &Path, spec: &presets::ResolvedServerSpec) -> Vec<String> {
    let mut notes = Vec::new();
    let Some(target) = &spec.csharp_target else {
        return notes;
    };
    if let Some(sln) = &target.solution {
        let rel = display_relative(sln, workspace_root);
        if target.ambiguous_solutions.len() > 1 {
            let others: Vec<String> = target
                .ambiguous_solutions
                .iter()
                .map(|p| display_relative(p, workspace_root))
                .collect();
            notes.push(format!(
                "[C# LSP ({}) loaded solution `{rel}`; multiple solutions reference this project: {}. Override via `[lsp.servers.csharp] solution = \"...\"` if needed.]",
                spec.adapter.as_str(),
                others.join(", ")
            ));
        } else {
            notes.push(format!(
                "[C# LSP ({}) loaded solution `{rel}`]",
                spec.adapter.as_str()
            ));
        }
    } else if let Some(proj) = &target.project {
        notes.push(format!(
            "[C# LSP ({}) loaded project `{}`]",
            spec.adapter.as_str(),
            display_relative(proj, workspace_root)
        ));
    }
    if target.missing_restore_assets {
        notes.push(
            "[Note: `obj/project.assets.json` was not found; run `dotnet restore` if NuGet types appear unresolved.]"
                .to_string(),
        );
    }
    notes
}

fn display_relative(path: &Path, workspace_root: &Path) -> String {
    let ws = canonical_or_owned(workspace_root);
    let can = canonical_or_owned(path);
    can.strip_prefix(&ws)
        .unwrap_or(&can)
        .to_string_lossy()
        .replace('\\', "/")
}

fn read_source_line(path: &Path, line1: u32) -> Option<String> {
    if line1 == 0 {
        return None;
    }
    let content = std::fs::read_to_string(path).ok()?;
    let line = content.lines().nth((line1 - 1) as usize)?.trim();
    if line.is_empty() {
        return None;
    }
    let clipped: String = line.chars().take(160).collect();
    Some(clipped)
}

#[derive(Debug)]
struct RenderedLocation {
    path: PathBuf,
    line1: u32,
    col1: u32,
}

fn extract_locations(value: &Value) -> Vec<RenderedLocation> {
    let mut out = Vec::new();
    let push_one = |item: &Value, out: &mut Vec<RenderedLocation>| {
        // LocationLink uses targetUri + targetSelectionRange/targetRange; Location uses uri + range.
        let uri = item
            .get("targetUri")
            .or_else(|| item.get("uri"))
            .and_then(Value::as_str);
        let range = item
            .get("targetSelectionRange")
            .or_else(|| item.get("targetRange"))
            .or_else(|| item.get("range"));
        if let (Some(uri), Some(range)) = (uri, range)
            && let Some(path) = file_uri_to_path(uri)
            && let Some(start) = range.get("start")
        {
            let line0 = start.get("line").and_then(Value::as_u64).unwrap_or(0) as u32;
            let col0 = start.get("character").and_then(Value::as_u64).unwrap_or(0) as u32;
            out.push(RenderedLocation {
                path,
                line1: line0 + 1,
                col1: col0 + 1,
            });
        }
    };
    match value {
        Value::Array(items) => {
            for item in items {
                push_one(item, &mut out);
            }
        }
        Value::Object(_) => push_one(value, &mut out),
        _ => {}
    }
    out
}

fn render_locations(value: &Value, workspace_root: &Path, empty_msg: &str) -> String {
    let locations = extract_locations(value);
    if locations.is_empty() {
        return empty_msg.to_string();
    }
    let total = locations.len();
    let mut lines = Vec::with_capacity(total.min(MAX_LOCATIONS) + 2);
    for loc in locations.iter().take(MAX_LOCATIONS) {
        let rel = display_relative(&loc.path, workspace_root);
        if let Some(snippet) = read_source_line(&loc.path, loc.line1) {
            lines.push(format!("{rel}:{}:{}: {snippet}", loc.line1, loc.col1));
        } else {
            lines.push(format!("{rel}:{}:{}", loc.line1, loc.col1));
        }
    }
    if total > MAX_LOCATIONS {
        lines.push(format!(
            "[... {} more locations omitted (cap: {})]",
            total - MAX_LOCATIONS,
            MAX_LOCATIONS
        ));
    }
    lines.join("\n")
}

fn render_hover(value: &Value) -> String {
    let Some(contents) = value.get("contents") else {
        return "No hover information at this position.".to_string();
    };
    let text = extract_markup(contents);
    if text.trim().is_empty() {
        "No hover information at this position.".to_string()
    } else {
        text.trim().to_string()
    }
}

fn extract_markup(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            if let Some(val) = map.get("value").and_then(Value::as_str) {
                if let Some(lang) = map.get("language").and_then(Value::as_str) {
                    format!("```{lang}\n{val}\n```")
                } else {
                    val.to_string()
                }
            } else {
                String::new()
            }
        }
        Value::Array(items) => items
            .iter()
            .map(extract_markup)
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn symbol_kind_label(kind: u64) -> &'static str {
    match kind {
        1 => "File",
        2 => "Module",
        3 => "Namespace",
        4 => "Package",
        5 => "Class",
        6 => "Method",
        7 => "Property",
        8 => "Field",
        9 => "Constructor",
        10 => "Enum",
        11 => "Interface",
        12 => "Function",
        13 => "Variable",
        14 => "Constant",
        22 => "EnumMember",
        23 => "Struct",
        24 => "Event",
        25 => "Operator",
        26 => "TypeParameter",
        _ => "Symbol",
    }
}

fn render_document_symbols(value: &Value, file_path: &Path, workspace_root: &Path) -> String {
    let Some(items) = value.as_array() else {
        return "No symbols found in this document.".to_string();
    };
    if items.is_empty() {
        return "No symbols found in this document.".to_string();
    }
    let rel = display_relative(file_path, workspace_root);
    let mut lines = vec![format!("Symbols in {rel}:")];

    fn walk(items: &[Value], depth: usize, out: &mut Vec<String>) {
        for item in items {
            if out.len() > MAX_LOCATIONS * 2 {
                return;
            }
            let name = item.get("name").and_then(Value::as_str).unwrap_or("?");
            let kind = symbol_kind_label(item.get("kind").and_then(Value::as_u64).unwrap_or(0));
            let range = item
                .get("selectionRange")
                .or_else(|| item.get("range"))
                .or_else(|| item.pointer("/location/range"));
            let line1 = range
                .and_then(|r| r.pointer("/start/line"))
                .and_then(Value::as_u64)
                .map(|l| l + 1)
                .unwrap_or(1);
            let indent = "  ".repeat(depth);
            out.push(format!("{indent}- [{kind}] {name} (L{line1})"));
            if let Some(children) = item.get("children").and_then(Value::as_array) {
                walk(children, depth + 1, out);
            }
        }
    }

    walk(items, 0, &mut lines);
    lines.join("\n")
}

fn render_diagnostics(items: &[Value], file_path: &Path, workspace_root: &Path) -> String {
    let rel = display_relative(file_path, workspace_root);
    if items.is_empty() {
        return format!("No diagnostics reported for {rel}.");
    }
    let mut lines = vec![format!("Diagnostics in {rel} ({}):", items.len())];
    for diag in items.iter().take(MAX_LOCATIONS) {
        let severity = match diag.get("severity").and_then(Value::as_u64) {
            Some(1) => "error",
            Some(2) => "warning",
            Some(3) => "info",
            Some(4) => "hint",
            _ => "diag",
        };
        let line1 = diag
            .pointer("/range/start/line")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let col1 = diag
            .pointer("/range/start/character")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let source = diag.get("source").and_then(Value::as_str);
        let code = diag.get("code").and_then(|c| {
            c.as_str()
                .map(str::to_string)
                .or_else(|| c.as_i64().map(|n| n.to_string()))
        });
        let msg = diag
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .replace('\n', " ");
        let tag = match (source, code) {
            (Some(s), Some(c)) => format!(" [{s} {c}]"),
            (Some(s), None) => format!(" [{s}]"),
            (None, Some(c)) => format!(" [{c}]"),
            (None, None) => String::new(),
        };
        lines.push(format!("{rel}:{line1}:{col1} {severity}{tag}: {msg}"));
    }
    if items.len() > MAX_LOCATIONS {
        lines.push(format!(
            "[... {} more diagnostics omitted]",
            items.len() - MAX_LOCATIONS
        ));
    }
    lines.join("\n")
}

fn truncate_result(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let taken: String = text.chars().take(max_chars).collect();
    format!("{taken}\n[... LSP output truncated at {max_chars} chars]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::presets::{resolve_csharp_target, solution_references_project};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "pig-lsp-test-{tag}-{}-{}",
                std::process::id(),
                crate::model_io::now_ms()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn file_uri_roundtrips_windows_and_spaces() {
        let tmp = TempDir::new("uri");
        let file = tmp.0.join("sub dir").join("Hello World.cs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "class A {}").unwrap();
        let uri = client::path_to_file_uri(&file);
        assert!(uri.starts_with("file:///"), "{uri}");
        assert!(uri.contains("Hello%20World.cs"), "{uri}");
        let back = file_uri_to_path(&uri).expect("decode uri");
        assert_eq!(canonical_or_owned(&back), canonical_or_owned(&file));
    }

    #[test]
    fn csharp_resolver_picks_exact_owning_solution_in_multi_sln_workspace() {
        let tmp = TempDir::new("csharp-multi-sln");
        let ws = &tmp.0;
        let svc_dir = ws.join("Backend").join("OrderService");
        let web_dir = ws.join("Frontend").join("AdminWeb");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::create_dir_all(&web_dir).unwrap();

        let svc_proj = svc_dir.join("OrderService.csproj");
        let web_proj = web_dir.join("AdminWeb.csproj");
        let cs_file = svc_dir.join("Program.cs");
        std::fs::write(&svc_proj, "<Project Sdk=\"Microsoft.NET.Sdk\" />").unwrap();
        std::fs::write(&web_proj, "<Project Sdk=\"Microsoft.NET.Sdk.Web\" />").unwrap();
        std::fs::write(&cs_file, "class Program {}").unwrap();

        let backend_sln = ws.join("Backend.sln");
        let frontend_sln = ws.join("Frontend.sln");
        std::fs::write(
            &backend_sln,
            "Project(\"{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}\") = \"OrderService\", \"Backend\\OrderService\\OrderService.csproj\", \"{1111}\"\nEndProject\n",
        )
        .unwrap();
        std::fs::write(
            &frontend_sln,
            "Project(\"{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}\") = \"AdminWeb\", \"Frontend\\AdminWeb\\AdminWeb.csproj\", \"{2222}\"\nEndProject\n",
        )
        .unwrap();

        assert!(solution_references_project(&backend_sln, &svc_proj));
        assert!(!solution_references_project(&frontend_sln, &svc_proj));

        let target = resolve_csharp_target(&cs_file, ws, None).expect("resolve csharp");
        assert_eq!(
            target.solution.as_deref().map(canonical_or_owned),
            Some(canonical_or_owned(&backend_sln))
        );
        assert_eq!(
            target.project.as_deref().map(canonical_or_owned),
            Some(canonical_or_owned(&svc_proj))
        );
        assert!(
            target.missing_restore_assets,
            "missing obj/project.assets.json should be flagged"
        );
        assert!(target.ambiguous_solutions.is_empty());

        // Creating obj/project.assets.json clears the restore hint.
        std::fs::create_dir_all(svc_dir.join("obj")).unwrap();
        std::fs::write(svc_dir.join("obj").join("project.assets.json"), "{}").unwrap();
        let target2 = resolve_csharp_target(&cs_file, ws, None).expect("resolve after restore");
        assert!(!target2.missing_restore_assets);
    }

    #[test]
    fn csharp_resolver_supports_slnx_and_explicit_solution_override() {
        let tmp = TempDir::new("csharp-slnx");
        let ws = &tmp.0;
        let proj_dir = ws.join("App");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let proj = proj_dir.join("App.csproj");
        let cs = proj_dir.join("Main.cs");
        std::fs::write(&proj, "<Project />").unwrap();
        std::fs::write(&cs, "class Main {}").unwrap();

        let slnx = ws.join("App.slnx");
        std::fs::write(&slnx, "<Solution><Project Path=\"App/App.csproj\" /></Solution>").unwrap();
        let other = ws.join("Custom.sln");
        std::fs::write(&other, "").unwrap();

        let auto = resolve_csharp_target(&cs, ws, None).expect("auto slnx");
        assert_eq!(
            auto.solution.as_deref().map(canonical_or_owned),
            Some(canonical_or_owned(&slnx))
        );

        let explicit = resolve_csharp_target(&cs, ws, Some("Custom.sln")).expect("explicit");
        assert_eq!(
            explicit.solution.as_deref().map(canonical_or_owned),
            Some(canonical_or_owned(&other))
        );
    }

    /// End-to-end stdio LSP test using a tiny Python mock LSP server: exercises
    /// Content-Length framing, server-initiated `workspace/configuration`
    /// roundtrip, document sync (`didOpen` -> `didChange`), `goToDefinition`,
    /// `hover`, `documentSymbol`, and `diagnostics`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mock_stdio_lsp_end_to_end_query_and_doc_sync() {
        let Some(python) = presets::resolve_executable("python")
            .or_else(|| presets::resolve_executable("python3"))
        else {
            return;
        };
        let tmp = TempDir::new("mock-lsp");
        let ws = &tmp.0;
        let src = ws.join("demo.mocklang");
        std::fs::write(&src, "fn alpha() {}\nfn beta() { alpha(); }\n").unwrap();

        let server_script = ws.join("mock_lsp.py");
        std::fs::write(
            &server_script,
            r#"import json, sys

docs = {}

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    sys.stdout.buffer.write(header + body)
    sys.stdout.buffer.flush()

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        s = line.decode("ascii", errors="ignore").strip()
        if not s:
            if length is not None:
                break
            continue
        if s.lower().startswith("content-length:"):
            length = int(s.split(":", 1)[1].strip())
    data = sys.stdin.buffer.read(length)
    return json.loads(data.decode("utf-8"))

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "capabilities": {
                    "definitionProvider": True,
                    "hoverProvider": True,
                    "documentSymbolProvider": True,
                    "diagnosticProvider": {"interFileDependencies": False, "workspaceDiagnostics": False},
                }
            },
        })
    elif method == "initialized":
        # Exercise server-initiated request handling to verify no deadlock.
        send({
            "jsonrpc": "2.0",
            "id": 9001,
            "method": "workspace/configuration",
            "params": {"items": [{"section": "mock"}]},
        })
    elif method == "textDocument/didOpen":
        td = params["textDocument"]
        docs[td["uri"]] = (td["version"], td["text"])
    elif method == "textDocument/didChange":
        td = params["textDocument"]
        docs[td["uri"]] = (td["version"], params["contentChanges"][0]["text"])
    elif method == "textDocument/definition":
        uri = params["textDocument"]["uri"]
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": [{
                "uri": uri,
                "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}},
            }],
        })
    elif method == "textDocument/hover":
        uri = params["textDocument"]["uri"]
        ver, text = docs.get(uri, (0, ""))
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "contents": {"kind": "markdown", "value": f"v{ver}: {text.splitlines()[0]}"},
            },
        })
    elif method == "textDocument/documentSymbol":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": [{
                "name": "alpha",
                "kind": 12,
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 13}},
                "selectionRange": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}},
            }],
        })
    elif method == "textDocument/diagnostic":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "kind": "full",
                "items": [{
                    "severity": 2,
                    "source": "mock",
                    "code": "W001",
                    "message": "unused helper",
                    "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 5}},
                }],
            },
        })
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        break
"#,
        )
        .unwrap();

        let mut cfg = LspConfig::default();
        cfg.servers.insert(
            "mocklang".to_string(),
            pig_protocol::LspServerConfig {
                enabled: true,
                command: Some(python.display().to_string()),
                args: vec![server_script.display().to_string()],
                extensions: vec!["mocklang".to_string()],
                root_markers: vec![],
                solution: None,
                initialization_options: None,
            },
        );
        let mgr = LspSessionManager::new();
        mgr.set_config(cfg, true);

        let def = mgr
            .query(
                ws,
                LspQuery {
                    operation: LspOperation::GoToDefinition,
                    file_path: src.clone(),
                    line: Some(2),
                    character: Some(13),
                },
            )
            .await
            .expect("definition");
        assert!(def.contains("demo.mocklang:1:4"), "{def}");
        assert!(def.contains("fn alpha()"), "{def}");

        let hover1 = mgr
            .query(
                ws,
                LspQuery {
                    operation: LspOperation::Hover,
                    file_path: src.clone(),
                    line: Some(1),
                    character: Some(4),
                },
            )
            .await
            .expect("hover 1");
        assert!(hover1.contains("v1: fn alpha()"), "{hover1}");

        // Edit file on disk: next query must automatically sync didChange (v2).
        std::fs::write(&src, "fn alpha_renamed() {}\nfn beta() {}\n").unwrap();
        let hover2 = mgr
            .query(
                ws,
                LspQuery {
                    operation: LspOperation::Hover,
                    file_path: src.clone(),
                    line: Some(1),
                    character: Some(4),
                },
            )
            .await
            .expect("hover 2");
        assert!(hover2.contains("v2: fn alpha_renamed()"), "{hover2}");

        let syms = mgr
            .query(
                ws,
                LspQuery {
                    operation: LspOperation::DocumentSymbol,
                    file_path: src.clone(),
                    line: None,
                    character: None,
                },
            )
            .await
            .expect("symbols");
        assert!(syms.contains("[Function] alpha (L1)"), "{syms}");

        let diags = mgr
            .query(
                ws,
                LspQuery {
                    operation: LspOperation::Diagnostics,
                    file_path: src.clone(),
                    line: None,
                    character: None,
                },
            )
            .await
            .expect("diagnostics");
        assert!(diags.contains("warning [mock W001]: unused helper"), "{diags}");

        mgr.shutdown_all().await;
    }
}
