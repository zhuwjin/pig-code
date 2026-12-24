//! Programmatic Tool Calling (PTC / Code Mode) QuickJS sandbox runtime.
//!
//! Executes a model-authored async JavaScript program inside an isolated
//! QuickJS runtime (64 MiB memory cap, timeout + cancellation interrupt,
//! sub-call circuit breaker). Nested `await tools.<Name>(args)` calls bridge
//! asynchronously to the caller's gated tool dispatcher under a read-write
//! concurrency barrier: read-only tools run concurrently (up to 10 in flight),
//! while mutating tools execute exclusively one at a time in submission order.

pub mod sdk;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rquickjs::{Context, Function, Runtime};
use tokio::sync::{RwLock, Semaphore, mpsc as tokio_mpsc};
use tokio_util::sync::CancellationToken;

pub use sdk::{
    DIRECT_ONLY_TOOLS, PtcToolSpec, RUN_CODE_TOOL, build_ptc_prompt_section, is_nested_ptc_tool,
    run_code_tool_schema,
};

const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MIN_TIMEOUT_MS: u64 = 1_000;
const MAX_TIMEOUT_MS: u64 = 300_000;
const DEFAULT_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_SUB_CALLS: usize = 256;
const MAX_PARALLEL_READS: usize = 10;
const MAX_OUTPUT_CHARS: usize = 60_000;

/// Configuration limits for one `RunCode` execution.
#[derive(Clone, Copy, Debug)]
pub struct PtcLimits {
    pub timeout: Duration,
    pub memory_bytes: usize,
    pub max_sub_calls: usize,
    pub max_parallel_reads: usize,
    pub max_output_chars: usize,
}

impl Default for PtcLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            memory_bytes: DEFAULT_MEMORY_BYTES,
            max_sub_calls: MAX_SUB_CALLS,
            max_parallel_reads: MAX_PARALLEL_READS,
            max_output_chars: MAX_OUTPUT_CHARS,
        }
    }
}

impl PtcLimits {
    pub fn with_timeout_ms(mut self, timeout_ms: Option<u64>) -> Self {
        if let Some(ms) = timeout_ms {
            self.timeout = Duration::from_millis(ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS));
        }
        self
    }
}

/// Outcome of one nested tool invocation returned to the QuickJS sandbox.
#[derive(Clone, Debug)]
pub struct NestedToolOutcome {
    pub output: String,
    pub is_error: bool,
    pub cancelled: bool,
}

/// Summary of one nested tool call recorded during a `RunCode` program.
#[derive(Clone, Debug)]
pub struct PtcSubCallRecord {
    pub tool: String,
    pub read_only: bool,
    pub is_error: bool,
}

/// Final outcome of executing a `RunCode` program.
#[derive(Clone, Debug)]
pub struct PtcRunOutcome {
    pub output: String,
    pub is_error: bool,
    pub cancelled: bool,
    pub output_truncated: bool,
    pub sub_calls: Vec<PtcSubCallRecord>,
}

/// Async dispatcher invoked for every nested `tools.<Name>(args)` call.
/// Callers in `session/` wire this directly to `gate.exec_tool_gated(...)` so
/// no nested call can ever bypass permissions, hooks, or approvals.
pub type NestedToolDispatcher = Arc<
    dyn Fn(String, String) -> Pin<Box<dyn Future<Output = NestedToolOutcome> + Send>> + Send + Sync,
>;

struct SubCallRequest {
    id: u64,
    tool_name: String,
    args_json: String,
}

enum JsInbound {
    Settle {
        id: u64,
        ok: bool,
        payload: String,
    },
    Abort {
        reason: String,
    },
}

#[derive(Debug)]
struct JsFinished {
    ok: bool,
    error: Option<String>,
    return_value: Option<String>,
}

const PTC_BOOTSTRAP_JS: &str = r#"
(function() {
  class ToolCallError extends Error {
    constructor(toolName, message) {
      super(message);
      this.name = "ToolCallError";
      this.toolName = String(toolName || "");
    }
  }
  globalThis.ToolCallError = ToolCallError;

  const pending = new Map();
  let nextCallId = 1;

  function formatValue(value) {
    if (typeof value === "string") return value;
    if (value === undefined) return "undefined";
    if (value === null) return "null";
    if (value instanceof Error) return `${value.name}: ${value.message}`;
    try {
      return JSON.stringify(value, null, 2);
    } catch (_err) {
      return String(value);
    }
  }

  function inspect(...values) {
    const line = values.map(formatValue).join(" ");
    globalThis.__ptcEmit(line);
  }
  globalThis.inspect = inspect;
  globalThis.text = inspect;

  globalThis.console = {
    log(...args) { inspect(...args); },
    info(...args) { inspect(...args); },
    warn(...args) { inspect(...args); },
    error(...args) { inspect(...args); },
    debug(...args) { inspect(...args); },
  };

  globalThis.queueMicrotask = function(fn) {
    Promise.resolve().then(fn);
  };

  globalThis.ALL_TOOLS = Object.freeze(JSON.parse(globalThis.__ptcAllToolsJson()));

  globalThis.__ptcSettle = function(id, ok, toolName, payload) {
    const entry = pending.get(id);
    if (!entry) return;
    pending.delete(id);
    if (ok) {
      entry.resolve(payload);
    } else {
      entry.reject(new ToolCallError(toolName, payload));
    }
  };

  globalThis.__ptcRejectAll = function(reason) {
    const err = new Error(String(reason || "RunCode aborted"));
    for (const entry of pending.values()) {
      entry.reject(err);
    }
    pending.clear();
  };

  globalThis.tools = new Proxy(Object.create(null), {
    get(_target, prop) {
      if (typeof prop !== "string") return undefined;
      if (prop === "then" || prop === "toJSON") return undefined;
      return function(args) {
        const id = nextCallId++;
        let argsJson;
        try {
          argsJson = JSON.stringify(args === undefined ? {} : args);
          if (argsJson === undefined) argsJson = "{}";
        } catch (err) {
          return Promise.reject(new ToolCallError(prop, "Tool arguments must be valid JSON: " + String(err)));
        }
        return new Promise((resolve, reject) => {
          pending.set(id, { resolve, reject });
          globalThis.__ptcDispatch(id, prop, argsJson);
        });
      };
    }
  });

  globalThis.__ptcRunUser = function(source) {
    globalThis.__ptcDone = false;
    globalThis.__ptcOk = true;
    globalThis.__ptcError = "";
    globalThis.__ptcReturn = "";
    globalThis.__ptcHasReturn = false;

    let fn;
    try {
      const AsyncFunction = Object.getPrototypeOf(async function() {}).constructor;
      fn = new AsyncFunction(source);
    } catch (err) {
      globalThis.__ptcDone = true;
      globalThis.__ptcOk = false;
      globalThis.__ptcError = err instanceof Error ? `${err.name}: ${err.message}` : String(err);
      return;
    }

    Promise.resolve()
      .then(() => fn())
      .then((val) => {
        globalThis.__ptcDone = true;
        globalThis.__ptcOk = true;
        if (val !== undefined) {
          globalThis.__ptcHasReturn = true;
          globalThis.__ptcReturn = formatValue(val);
        }
      })
      .catch((err) => {
        globalThis.__ptcDone = true;
        globalThis.__ptcOk = false;
        globalThis.__ptcError = err instanceof Error ? `${err.name}: ${err.message}` : String(err);
      });
  };
})();
"#;

/// Resolve a requested JS tool name (exact match first, then normalized
/// case-insensitive alias such as `read` -> `Read` or `exec_command` ->
/// `ExecCommand`).
fn resolve_tool_spec<'a>(
    requested: &str,
    exact: &'a HashMap<String, PtcToolSpec>,
    aliases: &'a HashMap<String, String>,
) -> Option<&'a PtcToolSpec> {
    if let Some(spec) = exact.get(requested) {
        return Some(spec);
    }
    let normalized = sdk::normalize_alias(requested);
    aliases.get(&normalized).and_then(|name| exact.get(name))
}

/// Execute a JavaScript program in QuickJS with full async `tools.*` bridging,
/// read-write concurrency barrier, sub-call cap, memory limit, timeout, and
/// cancellation support.
pub async fn run_code_program(
    code: String,
    available_tools: Vec<PtcToolSpec>,
    limits: PtcLimits,
    cancel: CancellationToken,
    dispatcher: NestedToolDispatcher,
) -> PtcRunOutcome {
    if cancel.is_cancelled() {
        return PtcRunOutcome {
            output: "RunCode cancelled before execution.".to_string(),
            is_error: true,
            cancelled: true,
            output_truncated: false,
            sub_calls: Vec::new(),
        };
    }

    let all_tools_json = serde_json::to_string(&sdk::all_tools_metadata(&available_tools))
        .unwrap_or_else(|_| "[]".to_string());

    let mut exact_map: HashMap<String, PtcToolSpec> = HashMap::with_capacity(available_tools.len());
    let mut alias_map: HashMap<String, String> = HashMap::with_capacity(available_tools.len());
    for spec in available_tools {
        let alias = sdk::normalize_alias(&spec.name);
        alias_map.entry(alias).or_insert_with(|| spec.name.clone());
        exact_map.insert(spec.name.clone(), spec);
    }
    let exact_map = Arc::new(exact_map);
    let alias_map = Arc::new(alias_map);

    let (req_tx, mut req_rx) = tokio_mpsc::unbounded_channel::<SubCallRequest>();
    let (inbound_tx, inbound_rx) = std::sync::mpsc::channel::<JsInbound>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Result<JsFinished, String>>();

    let stop_flag = Arc::new(AtomicBool::new(false));
    let output_buf = Arc::new(std::sync::Mutex::new(OutputCollector::new(
        limits.max_output_chars,
    )));
    let sub_call_count = Arc::new(AtomicUsize::new(0));
    let sub_call_records = Arc::new(std::sync::Mutex::new(Vec::<PtcSubCallRecord>::new()));

    // Spawn the isolated QuickJS worker thread.
    let js_stop = stop_flag.clone();
    let js_output = output_buf.clone();
    let js_timeout = limits.timeout;
    let js_memory = limits.memory_bytes;
    let js_thread = std::thread::Builder::new()
        .name("pig-ptc-js".to_string())
        .spawn(move || {
            let result = run_quickjs_loop(
                code,
                all_tools_json,
                js_memory,
                js_timeout,
                js_stop,
                js_output,
                req_tx,
                inbound_rx,
            );
            let _ = done_tx.send(result);
        });

    let js_thread = match js_thread {
        Ok(handle) => handle,
        Err(error) => {
            return PtcRunOutcome {
                output: format!("Failed to start QuickJS PTC worker: {error}"),
                is_error: true,
                cancelled: false,
                output_truncated: false,
                sub_calls: Vec::new(),
            };
        }
    };

    // Coordinator: dispatches nested tool calls with a Read-Write Barrier:
    // - Read-only calls acquire `barrier.read()` + `read_sem` (up to 10 concurrent).
    // - Mutating calls acquire `barrier.write()` (strictly serial, exclusive).
    let barrier = Arc::new(RwLock::new(()));
    let read_sem = Arc::new(Semaphore::new(limits.max_parallel_reads.max(1)));
    let limit_exceeded = Arc::new(AtomicBool::new(false));
    let child_cancel = cancel.child_token();
    let in_flight = Arc::new(tokio::sync::Mutex::new(Vec::<tokio::task::JoinHandle<()>>::new()));

    let coord_inbound = inbound_tx.clone();
    let coord_stop = stop_flag.clone();
    let coord_count = sub_call_count.clone();
    let coord_records = sub_call_records.clone();
    let coord_limit_exceeded = limit_exceeded.clone();
    let coord_cancel = child_cancel.clone();
    let coord_in_flight = in_flight.clone();

    let coordinator = tokio::spawn(async move {
        let mut requested_names = HashMap::<u64, String>::new();
        while let Some(req) = req_rx.recv().await {
            let call_num = coord_count.fetch_add(1, Ordering::SeqCst) + 1;
            if call_num > limits.max_sub_calls {
                coord_limit_exceeded.store(true, Ordering::SeqCst);
                coord_stop.store(true, Ordering::SeqCst);
                coord_cancel.cancel();
                let _ = coord_inbound.send(JsInbound::Abort {
                    reason: format!(
                        "RunCode exceeded its limit of {} nested tool calls (call {call_num} rejected); possible infinite loop.",
                        limits.max_sub_calls
                    ),
                });
                break;
            }
            requested_names.insert(req.id, req.tool_name.clone());
            let spec = resolve_tool_spec(&req.tool_name, &exact_map, &alias_map).cloned();
            let Some(spec) = spec else {
                let _ = coord_inbound.send(JsInbound::Settle {
                    id: req.id,
                    ok: false,
                    payload: format!(
                        "Unknown or disallowed nested tool `{}`. Check `ALL_TOOLS` for available bindings.",
                        req.tool_name
                    ),
                });
                continue;
            };

            let barrier = barrier.clone();
            let read_sem = read_sem.clone();
            let dispatcher = dispatcher.clone();
            let inbound = coord_inbound.clone();
            let records = coord_records.clone();
            let cancel = coord_cancel.clone();

            if spec.read_only {
                // Spawn concurrently under the read lock + semaphore cap.
                let task = tokio::spawn(async move {
                    let _read_guard = barrier.read().await;
                    let Ok(_permit) = read_sem.acquire().await else {
                        return;
                    };
                    if cancel.is_cancelled() {
                        let _ = inbound.send(JsInbound::Settle {
                            id: req.id,
                            ok: false,
                            payload: "RunCode cancelled".to_string(),
                        });
                        return;
                    }
                    let outcome = dispatcher(spec.name.clone(), req.args_json).await;
                    records
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(PtcSubCallRecord {
                            tool: spec.name,
                            read_only: true,
                            is_error: outcome.is_error || outcome.cancelled,
                        });
                    let _ = inbound.send(JsInbound::Settle {
                        id: req.id,
                        ok: !outcome.is_error && !outcome.cancelled,
                        payload: outcome.output,
                    });
                });
                coord_in_flight.lock().await.push(task);
            } else {
                // Mutating tool: wait for all in-flight reads/writes and execute
                // exclusively inline in submission order (strict write barrier).
                let _write_guard = barrier.write().await;
                if cancel.is_cancelled() {
                    let _ = inbound.send(JsInbound::Settle {
                        id: req.id,
                        ok: false,
                        payload: "RunCode cancelled".to_string(),
                    });
                    continue;
                }
                let outcome = dispatcher(spec.name.clone(), req.args_json).await;
                records
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(PtcSubCallRecord {
                        tool: spec.name,
                        read_only: false,
                        is_error: outcome.is_error || outcome.cancelled,
                    });
                let _ = inbound.send(JsInbound::Settle {
                    id: req.id,
                    ok: !outcome.is_error && !outcome.cancelled,
                    payload: outcome.output,
                });
            }
        }
    });

    // Wait for QuickJS completion, timeout, or external cancellation.
    let mut timed_out = false;
    let mut was_cancelled = false;
    let js_result = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            was_cancelled = true;
            stop_flag.store(true, Ordering::SeqCst);
            child_cancel.cancel();
            let _ = inbound_tx.send(JsInbound::Abort {
                reason: "RunCode cancelled".to_string(),
            });
            None
        }
        _ = tokio::time::sleep(limits.timeout) => {
            timed_out = true;
            stop_flag.store(true, Ordering::SeqCst);
            child_cancel.cancel();
            let _ = inbound_tx.send(JsInbound::Abort {
                reason: format!("RunCode timed out after {} ms", limits.timeout.as_millis()),
            });
            None
        }
        res = done_rx => Some(res),
    };

    // Ensure clean shutdown of both QuickJS thread and any pending tasks.
    stop_flag.store(true, Ordering::SeqCst);
    child_cancel.cancel();
    drop(inbound_tx);
    let _ = tokio::task::spawn_blocking(move || {
        let _ = js_thread.join();
    })
    .await;
    let _ = coordinator.await;
    for handle in in_flight.lock().await.drain(..) {
        let _ = handle.await;
    }

    let (captured_text, truncated) = {
        let guard = output_buf.lock().unwrap_or_else(|p| p.into_inner());
        (guard.text.clone(), guard.truncated)
    };
    let sub_calls = sub_call_records
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();

    if was_cancelled {
        return PtcRunOutcome {
            output: format_output_with_error(
                &captured_text,
                "RunCode cancelled.",
                truncated,
                &sub_calls,
            ),
            is_error: true,
            cancelled: true,
            output_truncated: truncated,
            sub_calls,
        };
    }

    if limit_exceeded.load(Ordering::SeqCst) {
        let msg = format!(
            "RunCode exceeded its limit of {} nested tool calls; program aborted.",
            limits.max_sub_calls
        );
        return PtcRunOutcome {
            output: format_output_with_error(&captured_text, &msg, truncated, &sub_calls),
            is_error: true,
            cancelled: false,
            output_truncated: truncated,
            sub_calls,
        };
    }

    if timed_out {
        let msg = format!(
            "RunCode timed out after {} ms.",
            limits.timeout.as_millis()
        );
        return PtcRunOutcome {
            output: format_output_with_error(&captured_text, &msg, truncated, &sub_calls),
            is_error: true,
            cancelled: false,
            output_truncated: truncated,
            sub_calls,
        };
    }

    match js_result {
        Some(Ok(Ok(finished))) if finished.ok => {
            let mut body = captured_text;
            if body.trim().is_empty()
                && let Some(ret) = finished.return_value
                && !ret.is_empty()
            {
                body = truncate_str(&ret, limits.max_output_chars).0;
            }
            if body.trim().is_empty() {
                body = "(RunCode completed with no output)".to_string();
            }
            if truncated {
                body.push_str("\n[Output truncated at budget; read current state rather than repeating completed mutations.]");
            }
            PtcRunOutcome {
                output: body,
                is_error: false,
                cancelled: false,
                output_truncated: truncated,
                sub_calls,
            }
        }
        Some(Ok(Ok(finished))) => {
            let err = finished
                .error
                .unwrap_or_else(|| "RunCode failed with unknown JS error".to_string());
            PtcRunOutcome {
                output: format_output_with_error(&captured_text, &err, truncated, &sub_calls),
                is_error: true,
                cancelled: false,
                output_truncated: truncated,
                sub_calls,
            }
        }
        Some(Ok(Err(err))) => PtcRunOutcome {
            output: format_output_with_error(&captured_text, &err, truncated, &sub_calls),
            is_error: true,
            cancelled: false,
            output_truncated: truncated,
            sub_calls,
        },
        _ => PtcRunOutcome {
            output: format_output_with_error(
                &captured_text,
                "QuickJS PTC worker exited unexpectedly.",
                truncated,
                &sub_calls,
            ),
            is_error: true,
            cancelled: false,
            output_truncated: truncated,
            sub_calls,
        },
    }
}

fn format_output_with_error(
    captured: &str,
    error: &str,
    truncated: bool,
    sub_calls: &[PtcSubCallRecord],
) -> String {
    let mut out = String::new();
    if !captured.trim().is_empty() {
        out.push_str(captured.trim_end());
        out.push_str("\n\n");
    }
    out.push_str("Error: ");
    out.push_str(error);
    if !sub_calls.is_empty() {
        let mutating = sub_calls.iter().filter(|c| !c.read_only && !c.is_error).count();
        if mutating > 0 {
            out.push_str(&format!(
                "\nNote: {mutating} mutating nested tool call(s) had already completed before this error and were not rolled back."
            ));
        }
    }
    if truncated {
        out.push_str("\n[Captured output was truncated.]");
    }
    out
}

struct OutputCollector {
    text: String,
    chars: usize,
    max_chars: usize,
    truncated: bool,
}

impl OutputCollector {
    fn new(max_chars: usize) -> Self {
        Self {
            text: String::new(),
            chars: 0,
            max_chars,
            truncated: false,
        }
    }

    fn push_line(&mut self, line: &str) {
        if self.truncated {
            return;
        }
        if !self.text.is_empty() {
            if self.chars + 1 > self.max_chars {
                self.truncated = true;
                return;
            }
            self.text.push('\n');
            self.chars += 1;
        }
        let remaining = self.max_chars.saturating_sub(self.chars);
        let (slice, was_cut) = truncate_str(line, remaining);
        self.text.push_str(&slice);
        self.chars += slice.chars().count();
        if was_cut {
            self.truncated = true;
        }
    }
}

fn truncate_str(s: &str, max_chars: usize) -> (String, bool) {
    if s.chars().count() <= max_chars {
        (s.to_string(), false)
    } else {
        (s.chars().take(max_chars).collect(), true)
    }
}

fn now_epoch_ms(origin: Instant) -> u64 {
    origin.elapsed().as_millis().min(u64::MAX as u128) as u64
}

#[allow(clippy::too_many_arguments)]
fn run_quickjs_loop(
    code: String,
    all_tools_json: String,
    memory_bytes: usize,
    timeout: Duration,
    stop: Arc<AtomicBool>,
    output: Arc<std::sync::Mutex<OutputCollector>>,
    req_tx: tokio_mpsc::UnboundedSender<SubCallRequest>,
    inbound_rx: std::sync::mpsc::Receiver<JsInbound>,
) -> Result<JsFinished, String> {
    let origin = Instant::now();
    let deadline_ms = Arc::new(AtomicU64::new(
        timeout.as_millis().min(u64::MAX as u128).max(1) as u64,
    ));
    let runtime = Runtime::new().map_err(|e| format!("init QuickJS runtime: {e}"))?;
    runtime.set_memory_limit(memory_bytes);
    let interrupt_stop = stop.clone();
    let interrupt_deadline = deadline_ms.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if interrupt_stop.load(Ordering::Relaxed) {
            return true;
        }
        let limit = interrupt_deadline.load(Ordering::Relaxed);
        limit != 0 && now_epoch_ms(origin) >= limit
    })));
    let context = Context::full(&runtime).map_err(|e| format!("init QuickJS context: {e}"))?;

    let call_names = Arc::new(std::sync::Mutex::new(HashMap::<u64, String>::new()));

    // Install host bindings and kick off the async user function.
    context.with(|ctx| -> Result<(), String> {
        let globals = ctx.globals();

        let emit_output = output.clone();
        let emit_fn = Function::new(ctx.clone(), move |line: String| {
            emit_output
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push_line(&line);
        })
        .map_err(|e| e.to_string())?;
        globals
            .set("__ptcEmit", emit_fn)
            .map_err(|e| e.to_string())?;

        let all_json = all_tools_json.clone();
        let all_fn = Function::new(ctx.clone(), move || all_json.clone())
            .map_err(|e| e.to_string())?;
        globals
            .set("__ptcAllToolsJson", all_fn)
            .map_err(|e| e.to_string())?;

        let dispatch_tx = req_tx.clone();
        let dispatch_names = call_names.clone();
        let dispatch_fn = Function::new(
            ctx.clone(),
            move |id: u64, tool_name: String, args_json: String| {
                dispatch_names
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(id, tool_name.clone());
                let _ = dispatch_tx.send(SubCallRequest {
                    id,
                    tool_name,
                    args_json,
                });
            },
        )
        .map_err(|e| e.to_string())?;
        globals
            .set("__ptcDispatch", dispatch_fn)
            .map_err(|e| e.to_string())?;

        ctx.eval::<(), _>(PTC_BOOTSTRAP_JS)
            .map_err(|e| format!("PTC bootstrap error: {e}"))?;

        let run_user: Function = globals
            .get("__ptcRunUser")
            .map_err(|e| format!("missing __ptcRunUser: {e}"))?;
        run_user
            .call::<_, ()>((code,))
            .map_err(|e| format!("PTC start error: {e}"))?;
        Ok(())
    })?;

    drain_jobs(&runtime)?;

    loop {
        if let Some(finished) = read_finished(&context)? {
            return Ok(finished);
        }
        if stop.load(Ordering::Relaxed) {
            return Err("RunCode interrupted".to_string());
        }
        if now_epoch_ms(origin) >= deadline_ms.load(Ordering::Relaxed) {
            return Err(format!("RunCode timed out after {} ms", timeout.as_millis()));
        }

        match inbound_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(JsInbound::Settle { id, ok, payload }) => {
                let tool_name = call_names
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id)
                    .unwrap_or_default();
                context.with(|ctx| -> Result<(), String> {
                    let settle: Function = ctx
                        .globals()
                        .get("__ptcSettle")
                        .map_err(|e| e.to_string())?;
                    settle
                        .call::<_, ()>((id, ok, tool_name, payload))
                        .map_err(|e| e.to_string())?;
                    Ok(())
                })?;
                drain_jobs(&runtime)?;
            }
            Ok(JsInbound::Abort { reason }) => {
                let _ = context.with(|ctx| -> Result<(), String> {
                    if let Ok(reject_all) = ctx.globals().get::<_, Function>("__ptcRejectAll") {
                        let _ = reject_all.call::<_, ()>((reason.clone(),));
                    }
                    Ok(())
                });
                let _ = drain_jobs(&runtime);
                return Err(reason);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("PTC coordinator channel closed".to_string());
            }
        }
    }
}

fn read_finished(context: &Context) -> Result<Option<JsFinished>, String> {
    context.with(|ctx| {
        let globals = ctx.globals();
        let done: bool = globals.get("__ptcDone").unwrap_or(false);
        if !done {
            return Ok(None);
        }
        let ok: bool = globals.get("__ptcOk").unwrap_or(false);
        let error: String = globals.get("__ptcError").unwrap_or_default();
        let has_return: bool = globals.get("__ptcHasReturn").unwrap_or(false);
        let return_value: String = globals.get("__ptcReturn").unwrap_or_default();
        Ok(Some(JsFinished {
            ok,
            error: (!ok).then_some(error),
            return_value: has_return.then_some(return_value),
        }))
    })
}

fn drain_jobs(runtime: &Runtime) -> Result<(), String> {
    while runtime.is_job_pending() {
        runtime
            .execute_pending_job()
            .map_err(|e| format!("QuickJS job error: {e:?}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::CodeMode;
    use serde_json::{Value, json};

    fn spec(name: &str, read_only: bool) -> PtcToolSpec {
        PtcToolSpec {
            name: name.to_string(),
            description: format!("{name} test tool"),
            parameters: json!({
                "type": "object",
                "properties": { "v": { "type": "string" } },
                "required": ["v"]
            }),
            read_only,
        }
    }

    #[tokio::test]
    async fn executes_pure_js_with_inspect_and_return_value() {
        let dispatcher: NestedToolDispatcher = Arc::new(|_, _| {
            Box::pin(async {
                NestedToolOutcome {
                    output: String::new(),
                    is_error: false,
                    cancelled: false,
                }
            })
        });

        let out = run_code_program(
            "inspect('sum =', [1, 2, 3, 4].reduce((a, b) => a + b, 0));".into(),
            vec![spec("Read", true)],
            PtcLimits::default(),
            CancellationToken::new(),
            dispatcher.clone(),
        )
        .await;
        assert!(!out.is_error, "{}", out.output);
        assert_eq!(out.output, "sum = 10");

        let ret = run_code_program(
            "return { count: 3, ok: true };".into(),
            vec![spec("Read", true)],
            PtcLimits::default(),
            CancellationToken::new(),
            dispatcher,
        )
        .await;
        assert!(!ret.is_error, "{}", ret.output);
        assert!(ret.output.contains("\"count\": 3"), "{}", ret.output);
    }

    #[tokio::test]
    async fn parallel_reads_run_concurrently_and_writes_are_strictly_serialized() {
        let active_reads = Arc::new(AtomicUsize::new(0));
        let max_concurrent_reads = Arc::new(AtomicUsize::new(0));
        let active_writes = Arc::new(AtomicUsize::new(0));
        let overlap_detected = Arc::new(AtomicBool::new(false));
        let write_order = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        let ar = active_reads.clone();
        let mcr = max_concurrent_reads.clone();
        let aw = active_writes.clone();
        let ov = overlap_detected.clone();
        let wo = write_order.clone();

        let dispatcher: NestedToolDispatcher = Arc::new(move |name, args_json| {
            let ar = ar.clone();
            let mcr = mcr.clone();
            let aw = aw.clone();
            let ov = ov.clone();
            let wo = wo.clone();
            Box::pin(async move {
                let parsed: Value = serde_json::from_str(&args_json).unwrap_or_default();
                let v = parsed["v"].as_str().unwrap_or("").to_string();
                if name == "Read" {
                    if aw.load(Ordering::SeqCst) > 0 {
                        ov.store(true, Ordering::SeqCst);
                    }
                    let cur = ar.fetch_add(1, Ordering::SeqCst) + 1;
                    mcr.fetch_max(cur, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    ar.fetch_sub(1, Ordering::SeqCst);
                    NestedToolOutcome {
                        output: format!("read:{v}"),
                        is_error: false,
                        cancelled: false,
                    }
                } else {
                    if ar.load(Ordering::SeqCst) > 0 || aw.fetch_add(1, Ordering::SeqCst) > 0 {
                        ov.store(true, Ordering::SeqCst);
                    }
                    wo.lock().unwrap().push(format!("start:{v}"));
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    wo.lock().unwrap().push(format!("end:{v}"));
                    aw.fetch_sub(1, Ordering::SeqCst);
                    NestedToolOutcome {
                        output: format!("edit:{v}"),
                        is_error: false,
                        cancelled: false,
                    }
                }
            })
        });

        let code = r#"
            const [r1, r2, r3] = await Promise.all([
                tools.read({ v: "a" }),
                tools.Read({ v: "b" }),
                tools.Read({ v: "c" }),
            ]);
            const [w1, w2] = await Promise.all([
                tools.Edit({ v: "1" }),
                tools.Edit({ v: "2" }),
            ]);
            inspect(r1, r2, r3, "|", w1, w2);
        "#;

        let out = run_code_program(
            code.into(),
            vec![spec("Read", true), spec("Edit", false)],
            PtcLimits::default(),
            CancellationToken::new(),
            dispatcher,
        )
        .await;

        assert!(!out.is_error, "{}", out.output);
        assert_eq!(out.output, "read:a read:b read:c | edit:1 edit:2");
        assert!(
            max_concurrent_reads.load(Ordering::SeqCst) >= 2,
            "reads under Promise.all must overlap concurrently"
        );
        assert!(
            !overlap_detected.load(Ordering::SeqCst),
            "writes must never overlap with reads or other writes"
        );
        assert_eq!(
            *write_order.lock().unwrap(),
            vec!["start:1", "end:1", "start:2", "end:2"]
        );
        assert_eq!(out.sub_calls.len(), 5);
    }

    #[tokio::test]
    async fn tool_errors_throw_tool_call_error_and_sub_call_limit_trips() {
        let dispatcher: NestedToolDispatcher = Arc::new(|name, _| {
            Box::pin(async move {
                if name == "Fail" {
                    NestedToolOutcome {
                        output: "permission denied".to_string(),
                        is_error: true,
                        cancelled: false,
                    }
                } else {
                    NestedToolOutcome {
                        output: "ok".to_string(),
                        is_error: false,
                        cancelled: false,
                    }
                }
            })
        });

        let caught = run_code_program(
            r#"
            try {
                await tools.Fail({ v: "x" });
            } catch (err) {
                inspect(err instanceof ToolCallError, err.toolName, err.message);
            }
            "#
            .into(),
            vec![spec("Fail", true)],
            PtcLimits::default(),
            CancellationToken::new(),
            dispatcher.clone(),
        )
        .await;
        assert!(!caught.is_error, "{}", caught.output);
        assert_eq!(caught.output, "true Fail permission denied");

        let mut tight = PtcLimits::default();
        tight.max_sub_calls = 3;
        let tripped = run_code_program(
            "for (let i = 0; i < 10; i++) { await tools.Ok({ v: String(i) }); }".into(),
            vec![spec("Ok", true)],
            tight,
            CancellationToken::new(),
            dispatcher,
        )
        .await;
        assert!(tripped.is_error);
        assert!(tripped.output.contains("exceeded its limit of 3"), "{}", tripped.output);
    }

    #[test]
    fn sdk_prompt_renders_hybrid_and_code_only_declarations() {
        let tools = vec![spec("Read", true), spec("Edit", false)];
        assert!(build_ptc_prompt_section(CodeMode::Off, &tools).is_empty());

        let hybrid = build_ptc_prompt_section(CodeMode::Hybrid, &tools);
        assert!(hybrid.contains("RunCode"));
        assert!(hybrid.contains("function Read(args: { v: string }): Promise<string>;"));
        assert!(hybrid.contains("[mutating]"));

        let code_only = build_ptc_prompt_section(CodeMode::CodeOnly, &tools);
        assert!(code_only.contains("Code-only mode is active"));
    }
}
