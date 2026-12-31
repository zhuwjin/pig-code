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
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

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
/// Maximum time a semantic query waits for cold-start `$/progress` indexing.
const WARMUP_MAX_WAIT: Duration = Duration::from_secs(15);
/// Quiet period after `$/progress` becomes empty (handles sequential tokens like
/// rust-analyzer's Fetching -> Loading -> Indexing).
const WARMUP_PROGRESS_SETTLE: Duration = Duration::from_millis(250);
/// Brief initial yield on a freshly launched server so immediate post-`initialized`
/// `$/progress` `begin` notifications can arrive before the first semantic query.
const WARMUP_INITIAL_YIELD: Duration = Duration::from_millis(150);
/// Background reaper polling interval.
const DEFAULT_REAPER_INTERVAL: Duration = Duration::from_secs(30);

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

    pub fn needs_semantic_index(self) -> bool {
        !matches!(self, Self::DocumentSymbol)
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
    env: Vec<(String, String)>,
}

/// Session-scoped lazily-managed LSP client pool.
pub struct LspSessionManager {
    config: Arc<RwLock<LspConfig>>,
    trusted: RwLock<bool>,
    clients: Arc<AsyncMutex<HashMap<PoolKey, Arc<LspClient>>>>,
    reaper: Mutex<Option<tokio::task::JoinHandle<()>>>,
    reaper_interval: Duration,
}

impl Default for LspSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LspSessionManager {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.reaper.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl LspSessionManager {
    pub fn new() -> Self {
        Self::with_reaper_interval(DEFAULT_REAPER_INTERVAL)
    }

    fn with_reaper_interval(reaper_interval: Duration) -> Self {
        Self {
            config: Arc::new(RwLock::new(LspConfig::default())),
            trusted: RwLock::new(false),
            clients: Arc::new(AsyncMutex::new(HashMap::new())),
            reaper: Mutex::new(None),
            reaper_interval,
        }
    }

    pub fn set_config(&self, config: LspConfig, trusted: bool) {
        let disabled = !config.enabled;
        if let Ok(mut guard) = self.config.write() {
            *guard = config;
        }
        if let Ok(mut guard) = self.trusted.write() {
            *guard = trusted;
        }
        // Immediately release all running language servers when LSP is turned off.
        if disabled && let Ok(handle) = tokio::runtime::Handle::try_current() {
            let clients = Arc::clone(&self.clients);
            handle.spawn(async move {
                shutdown_pool(&clients).await;
            });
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
        let mut header_notes = csharp_notes(workspace_root, &spec);

        // Evict idle, dead, or deleted-root servers before acquiring the target instance.
        reap_stale_clients(&self.clients, Duration::from_secs(cfg.idle_timeout_secs.max(30))).await;

        let line0 = req.line.unwrap_or(1).saturating_sub(1);
        let char0 = req.character.unwrap_or(1).saturating_sub(1);

        // Read-only queries transparently retry once if an idle server crashed
        // or exited unexpectedly mid-request.
        let mut attempts = 0u8;
        let (body, indexing_note) = loop {
            attempts += 1;
            let (client, newly_started) = self.get_or_start_client(&spec, workspace_root).await?;
            match execute_with_warmup(
                &client,
                newly_started,
                &spec.language_id,
                &req,
                &text,
                workspace_root,
                line0,
                char0,
            )
            .await
            {
                Ok(outcome) => break outcome,
                Err(_err) if attempts < 2 && client.is_closed() => {
                    self.evict_client(&spec, &client).await;
                    continue;
                }
                Err(err) => return Err(err),
            }
        };

        if let Some(note) = indexing_note {
            header_notes.push(note);
        }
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
        workspace_root: &Path,
    ) -> Result<(Arc<LspClient>, bool), String> {
        let key = pool_key(spec);

        {
            let mut pool = self.clients.lock().await;
            if let Some(existing) = pool.get(&key) {
                if !existing.is_closed() {
                    existing.touch();
                    return Ok((Arc::clone(existing), false));
                }
                pool.remove(&key);
            }
        }

        // Spawn with `workspace_root` (not a subdirectory `spec.root_dir`) so
        // Windows never holds a cwd directory lock on temporary/nested project
        // folders; `rootUri` / `workspaceFolders` still carry `spec.root_dir`.
        let started = Arc::new(LspClient::start(spec.clone(), workspace_root).await?);
        {
            let mut pool = self.clients.lock().await;
            pool.insert(key, Arc::clone(&started));
        }
        self.ensure_reaper_running();
        Ok((started, true))
    }

    async fn evict_client(&self, spec: &presets::ResolvedServerSpec, target: &Arc<LspClient>) {
        let key = pool_key(spec);
        let removed = {
            let mut pool = self.clients.lock().await;
            if pool
                .get(&key)
                .is_some_and(|existing| Arc::ptr_eq(existing, target))
            {
                pool.remove(&key)
            } else {
                None
            }
        };
        if let Some(client) = removed {
            client.shutdown().await;
        }
    }

    fn ensure_reaper_running(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut slot = self
            .reaper
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let clients = Arc::clone(&self.clients);
        let config = Arc::clone(&self.config);
        let interval = self.reaper_interval;
        *slot = Some(handle.spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let idle_secs = config
                    .read()
                    .map(|c| c.idle_timeout_secs)
                    .unwrap_or(600);
                // Allow sub-30s timeouts in tests when `interval < 1s`, while
                // keeping a sensible 30s floor for real user configs.
                let min_secs = if interval < Duration::from_secs(1) { 0 } else { 30 };
                let idle_limit = Duration::from_secs(idle_secs.max(min_secs));
                let remaining = reap_stale_clients(&clients, idle_limit).await;
                if remaining == 0 {
                    // Self-terminate when idle pool is empty (zero overhead).
                    break;
                }
            }
        }));
    }

    pub async fn shutdown_all(&self) {
        if let Ok(mut guard) = self.reaper.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        shutdown_pool(&self.clients).await;
    }

    #[cfg(test)]
    async fn active_client_count(&self) -> usize {
        self.clients.lock().await.len()
    }
}

fn pool_key(spec: &presets::ResolvedServerSpec) -> PoolKey {
    PoolKey {
        server_id: spec.id.clone(),
        root_dir: canonical_or_owned(&spec.root_dir),
        solution: spec
            .csharp_target
            .as_ref()
            .and_then(|t| t.solution.as_ref())
            .map(|p| canonical_or_owned(p)),
        env: spec
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    }
}

async fn reap_stale_clients(
    clients: &Arc<AsyncMutex<HashMap<PoolKey, Arc<LspClient>>>>,
    idle_limit: Duration,
) -> usize {
    let (stale, remaining): (Vec<Arc<LspClient>>, usize) = {
        let mut pool = clients.lock().await;
        let keys: Vec<PoolKey> = pool
            .iter()
            .filter(|(key, client)| {
                client.is_closed()
                    || client.idle_for() >= idle_limit
                    || !key.root_dir.exists()
            })
            .map(|(k, _)| k.clone())
            .collect();
        let evicted = keys.into_iter().filter_map(|k| pool.remove(&k)).collect();
        (evicted, pool.len())
    };
    for client in stale {
        client.shutdown().await;
    }
    remaining
}

async fn shutdown_pool(clients: &Arc<AsyncMutex<HashMap<PoolKey, Arc<LspClient>>>>) {
    let all: Vec<Arc<LspClient>> = {
        let mut pool = clients.lock().await;
        pool.drain().map(|(_, c)| c).collect()
    };
    for client in all {
        client.shutdown().await;
    }
}

struct RenderedOp {
    body: String,
    empty: bool,
}

#[allow(clippy::too_many_arguments)]
async fn execute_with_warmup(
    client: &LspClient,
    newly_started: bool,
    language_id: &str,
    req: &LspQuery,
    text: &str,
    workspace_root: &Path,
    line0: u32,
    char0: u32,
) -> Result<(String, Option<String>), String> {
    let uri = client
        .sync_document(&req.file_path, language_id, text)
        .await?;

    let warmup_start = Instant::now();
    if req.operation.needs_semantic_index() {
        // Give a brand-new server a brief moment to emit initial `$/progress`
        // `begin` notifications before firing the first semantic query.
        if newly_started && !client.has_seen_progress() {
            tokio::time::sleep(WARMUP_INITIAL_YIELD).await;
        }
        if !client.active_progress().is_empty() {
            let remaining = WARMUP_MAX_WAIT.saturating_sub(warmup_start.elapsed());
            if !remaining.is_zero() {
                client
                    .wait_for_indexing(remaining, WARMUP_PROGRESS_SETTLE)
                    .await;
            }
        }
    }

    let mut outcome = run_single_op(client, req, &uri, workspace_root, line0, char0).await;

    if req.operation.needs_semantic_index() {
        let needs_retry = match &outcome {
            Ok(rendered) => rendered.empty,
            Err(err) => !client.is_closed() && is_transient_warmup_error(err),
        };
        if needs_retry {
            // Case A: Server is actively reporting `$/progress` indexing.
            if !client.active_progress().is_empty() {
                let remaining = WARMUP_MAX_WAIT.saturating_sub(warmup_start.elapsed());
                if !remaining.is_zero() {
                    client
                        .wait_for_indexing(remaining, WARMUP_PROGRESS_SETTLE)
                        .await;
                }
                outcome = run_single_op(client, req, &uri, workspace_root, line0, char0).await;
            } else if newly_started && !client.has_seen_progress() {
                // Case B: Freshly launched server that doesn't emit `$/progress`
                // (or hasn't emitted it yet while loading solution/tsconfig):
                // bounded short backoff retries (800ms, then 1200ms).
                for delay_ms in [800u64, 1200u64] {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    if !client.active_progress().is_empty() {
                        let remaining = WARMUP_MAX_WAIT.saturating_sub(warmup_start.elapsed());
                        if !remaining.is_zero() {
                            client
                                .wait_for_indexing(remaining, WARMUP_PROGRESS_SETTLE)
                                .await;
                        }
                    }
                    outcome = run_single_op(client, req, &uri, workspace_root, line0, char0).await;
                    let still_retry = match &outcome {
                        Ok(rendered) => rendered.empty,
                        Err(err) => !client.is_closed() && is_transient_warmup_error(err),
                    };
                    if !still_retry {
                        break;
                    }
                }
            }
        }
    }

    let rendered = outcome?;
    let indexing_note = if req.operation.needs_semantic_index() && rendered.empty {
        let active = client.active_progress();
        if !active.is_empty() {
            Some(format!(
                "[Note: Language server is still indexing ({}); semantic results may be incomplete — retry shortly.]",
                active.join(", ")
            ))
        } else {
            None
        }
    } else {
        None
    };

    Ok((rendered.body, indexing_note))
}

async fn run_single_op(
    client: &LspClient,
    req: &LspQuery,
    uri: &str,
    workspace_root: &Path,
    line0: u32,
    char0: u32,
) -> Result<RenderedOp, String> {
    match req.operation {
        LspOperation::GoToDefinition => {
            let raw = client.definition(uri, line0, char0).await?;
            let empty = extract_locations(&raw).is_empty();
            Ok(RenderedOp {
                body: render_locations(&raw, workspace_root, "No definition found at this position."),
                empty,
            })
        }
        LspOperation::FindReferences => {
            let raw = client.references(uri, line0, char0).await?;
            let empty = extract_locations(&raw).is_empty();
            Ok(RenderedOp {
                body: render_locations(&raw, workspace_root, "No references found at this position."),
                empty,
            })
        }
        LspOperation::GoToImplementation => {
            let raw = client.implementation(uri, line0, char0).await?;
            let empty = extract_locations(&raw).is_empty();
            Ok(RenderedOp {
                body: render_locations(
                    &raw,
                    workspace_root,
                    "No implementations found at this position.",
                ),
                empty,
            })
        }
        LspOperation::Hover => {
            let raw = client.hover(uri, line0, char0).await?;
            let body = render_hover(&raw);
            let empty = body == "No hover information available at this position.";
            Ok(RenderedOp { body, empty })
        }
        LspOperation::DocumentSymbol => {
            let raw = client.document_symbol(uri).await?;
            let body = render_document_symbols(&raw, &req.file_path, workspace_root);
            Ok(RenderedOp { body, empty: false })
        }
        LspOperation::Diagnostics => {
            let items = client.diagnostics(uri).await?;
            let empty = items.is_empty();
            Ok(RenderedOp {
                body: render_diagnostics(&items, &req.file_path, workspace_root),
                empty,
            })
        }
    }
}

fn is_transient_warmup_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("(-32801)")
        || lower.contains("(-32802)")
        || lower.contains("content modified")
        || lower.contains("still loading")
        || lower.contains("still indexing")
        || lower.contains("not ready")
}

fn csharp_notes(workspace_root: &Path, spec: &presets::ResolvedServerSpec) -> Vec<String> {
    let mut notes = Vec::new();
    let Some(target) = &spec.csharp_target else {
        return notes;
    };
    let build_props_suffix = match (&target.configuration, &target.platform) {
        (Some(c), Some(p)) if target.auto_detected_build_props => {
            format!(" ({c}|{p}, auto-detected)")
        }
        (Some(c), Some(p)) => format!(" ({c}|{p})"),
        (Some(c), None) => format!(" (Configuration={c})"),
        (None, Some(p)) if target.auto_detected_build_props => {
            format!(" (Platform={p}, auto-detected)")
        }
        (None, Some(p)) => format!(" (Platform={p})"),
        (None, None) => String::new(),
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
                "[C# LSP ({}) loaded solution `{rel}`{build_props_suffix}; multiple solutions reference this project: {}. Override via `[lsp.servers.csharp] solution = \"...\"` if needed.]",
                spec.adapter.as_str(),
                others.join(", ")
            ));
        } else {
            notes.push(format!(
                "[C# LSP ({}) loaded solution `{rel}`{build_props_suffix}]",
                spec.adapter.as_str()
            ));
        }
    } else if let Some(proj) = &target.project {
        notes.push(format!(
            "[C# LSP ({}) loaded project `{}`{build_props_suffix}]",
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

        let target = resolve_csharp_target(&cs_file, ws, None, None, None).expect("resolve csharp");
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
        let target2 =
            resolve_csharp_target(&cs_file, ws, None, None, None).expect("resolve after restore");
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

        let auto = resolve_csharp_target(&cs, ws, None, None, None).expect("auto slnx");
        assert_eq!(
            auto.solution.as_deref().map(canonical_or_owned),
            Some(canonical_or_owned(&slnx))
        );

        let explicit =
            resolve_csharp_target(&cs, ws, Some("Custom.sln"), None, None).expect("explicit");
        assert_eq!(
            explicit.solution.as_deref().map(canonical_or_owned),
            Some(canonical_or_owned(&other))
        );
    }

    #[test]
    fn csharp_auto_detects_x64_from_conditional_references_and_respects_overrides() {
        let tmp = TempDir::new("csharp-x64-refs");
        let ws = &tmp.0;
        let proj = ws.join("Jrj.Custom.csproj");
        let cs = ws.join("Plugin.cs");
        // Includes boilerplate AnyCPU PropertyGroup AND real references gated on Debug|x64.
        std::fs::write(
            &proj,
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup Condition="'$(Configuration)|$(Platform)'=='Debug|AnyCPU'">
    <OutputPath>bin\Debug</OutputPath>
  </PropertyGroup>
  <ItemGroup Condition="'$(Configuration)|$(Platform)'=='Debug|x64'">
    <Reference Include="Jrj.Core"><HintPath>output\debug\net6.0\Jrj.Core.dll</HintPath></Reference>
  </ItemGroup>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" Version="13.0.3" />
  </ItemGroup>
</Project>"#,
        )
        .unwrap();
        std::fs::write(&cs, "class Plugin {}").unwrap();

        let auto = resolve_csharp_target(&cs, ws, None, None, None).expect("auto detect x64");
        assert_eq!(auto.configuration.as_deref(), Some("Debug"));
        assert_eq!(auto.platform.as_deref(), Some("x64"));
        assert!(auto.auto_detected_build_props);

        // Explicit configuration/platform overrides auto-detection.
        let manual = resolve_csharp_target(&cs, ws, None, Some("Release"), Some("x86"))
            .expect("explicit override");
        assert_eq!(manual.configuration.as_deref(), Some("Release"));
        assert_eq!(manual.platform.as_deref(), Some("x86"));
        assert!(!manual.auto_detected_build_props);

        // Standard AnyCPU project does NOT force Platform/Configuration.
        std::fs::write(
            &proj,
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup>
  <ItemGroup><PackageReference Include="Newtonsoft.Json" Version="13.0.3" /></ItemGroup>
</Project>"#,
        )
        .unwrap();
        let standard = resolve_csharp_target(&cs, ws, None, None, None).expect("standard anycpu");
        assert_eq!(standard.configuration, None);
        assert_eq!(standard.platform, None);
        assert!(!standard.auto_detected_build_props);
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
                ..Default::default()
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

    #[tokio::test]
    async fn cold_start_progress_waits_for_indexing_and_reaper_evicts_deleted_subdir() {
        let Some(python) =
            presets::resolve_executable("python").or_else(|| presets::resolve_executable("python3"))
        else {
            return;
        };
        let root = TempDir::new("pig_lsp_warmup_reaper");
        let ws = root.0.as_path();
        let sub = ws.join("_lsp_probe");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("marker.toml"), "name = \"probe\"\n").unwrap();
        let src = sub.join("demo.mocklang");
        std::fs::write(&src, "fn alpha() {}\nfn beta() { alpha(); }\n").unwrap();

        let server_script = ws.join("warmup_lsp.py");
        std::fs::write(
            &server_script,
            r#"
import json, sys, threading, time

write_lock = threading.Lock()
ready = threading.Event()

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    with write_lock:
        sys.stdout.buffer.write(header + body)
        sys.stdout.buffer.flush()

def read_msg():
    content_length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        s = line.decode("ascii", errors="ignore").strip()
        if s == "":
            if content_length is not None:
                break
            continue
        if s.lower().startswith("content-length:"):
            content_length = int(s.split(":", 1)[1].strip())
    data = sys.stdin.buffer.read(content_length)
    return json.loads(data.decode("utf-8"))

def finish_indexing():
    time.sleep(0.35)
    ready.set()
    send({
        "jsonrpc": "2.0",
        "method": "$/progress",
        "params": {"token": "idx-1", "value": {"kind": "end"}},
    })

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
            "result": {"capabilities": {"definitionProvider": True}},
        })
    elif method == "initialized":
        send({
            "jsonrpc": "2.0",
            "method": "$/progress",
            "params": {"token": "idx-1", "value": {"kind": "begin", "title": "Indexing"}},
        })
        threading.Thread(target=finish_indexing, daemon=True).start()
    elif method == "textDocument/definition":
        uri = params["textDocument"]["uri"]
        if not ready.is_set():
            send({"jsonrpc": "2.0", "id": req_id, "result": None})
        else:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": [{
                    "uri": uri,
                    "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 8}},
                }],
            })
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        break
"#,
        )
        .unwrap();

        let mut cfg = LspConfig {
            enabled: true,
            idle_timeout_secs: 60,
            servers: Default::default(),
        };
        cfg.servers.insert(
            "mocklang".to_string(),
            pig_protocol::LspServerConfig {
                enabled: true,
                command: Some(python.display().to_string()),
                args: vec![server_script.display().to_string()],
                extensions: vec!["mocklang".to_string()],
                root_markers: vec!["marker.toml".to_string()],
                ..Default::default()
            },
        );
        let mgr = LspSessionManager::with_reaper_interval(Duration::from_millis(80));
        mgr.set_config(cfg, true);

        // 1. First query must wait for $/progress Indexing -> end and return the
        // real definition instead of an empty cold-start result.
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
            .expect("cold-start definition");
        assert!(def.contains("_lsp_probe/demo.mocklang:1:4"), "{def}");
        assert_eq!(mgr.active_client_count().await, 1);

        // 2. Deleting the nested project subdirectory while the LSP process is
        // still running must succeed (even on Windows, because spawn_cwd is `ws`).
        std::fs::remove_dir_all(&sub).expect("deleting nested project dir must not be locked");

        // 3. Background reaper must automatically evict & shut down the orphaned
        // server without requiring another Lsp query.
        let mut evicted = false;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if mgr.active_client_count().await == 0 {
                evicted = true;
                break;
            }
        }
        assert!(evicted, "background reaper should evict server for deleted root_dir");
    }

    #[tokio::test]
    async fn background_reaper_evicts_idle_server_automatically() {
        let Some(python) =
            presets::resolve_executable("python").or_else(|| presets::resolve_executable("python3"))
        else {
            return;
        };
        let root = TempDir::new("pig_lsp_idle_reaper");
        let ws = root.0.as_path();
        let src = ws.join("demo.mocklang");
        std::fs::write(&src, "fn alpha() {}\n").unwrap();

        let server_script = ws.join("idle_lsp.py");
        std::fs::write(
            &server_script,
            r#"
import json, sys

def send(obj):
    body = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

def read_msg():
    content_length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        s = line.decode("ascii", errors="ignore").strip()
        if s == "":
            if content_length is not None:
                break
            continue
        if s.lower().startswith("content-length:"):
            content_length = int(s.split(":", 1)[1].strip())
    return json.loads(sys.stdin.buffer.read(content_length).decode("utf-8"))

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"capabilities": {"documentSymbolProvider": True}}})
    elif method == "textDocument/documentSymbol":
        send({"jsonrpc": "2.0", "id": req_id, "result": []})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        break
"#,
        )
        .unwrap();

        let mut cfg = LspConfig {
            enabled: true,
            idle_timeout_secs: 1,
            servers: Default::default(),
        };
        cfg.servers.insert(
            "mocklang".to_string(),
            pig_protocol::LspServerConfig {
                enabled: true,
                command: Some(python.display().to_string()),
                args: vec![server_script.display().to_string()],
                extensions: vec!["mocklang".to_string()],
                root_markers: vec![],
                ..Default::default()
            },
        );
        let mgr = LspSessionManager::with_reaper_interval(Duration::from_millis(80));
        mgr.set_config(cfg, true);

        let _ = mgr
            .query(
                ws,
                LspQuery {
                    operation: LspOperation::DocumentSymbol,
                    file_path: src,
                    line: None,
                    character: None,
                },
            )
            .await
            .expect("symbol query");
        assert_eq!(mgr.active_client_count().await, 1);

        // Without making any further queries, the background reaper must evict
        // the server once `idle_timeout_secs` (1s) elapses.
        let mut evicted = false;
        for _ in 0..35 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if mgr.active_client_count().await == 0 {
                evicted = true;
                break;
            }
        }
        assert!(evicted, "background reaper should evict idle server automatically");
    }
}
