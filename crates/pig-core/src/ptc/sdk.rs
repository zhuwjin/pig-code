//! TypeScript SDK generation, `RunCode` tool schema, and system-prompt
//! guidance for Programmatic Tool Calling (PTC / Code Mode).

use pig_protocol::CodeMode;
use serde_json::{Map, Value, json};

/// Model-facing name of the Programmatic Tool Calling execution tool.
pub const RUN_CODE_TOOL: &str = "RunCode";

/// Maximum size of rendered TypeScript SDK declarations included inline in
/// the system prompt before remaining tools defer to `ALL_TOOLS`.
const MAX_SDK_BYTES: usize = 32 * 1024;

/// Direct session-orchestration / interactive tools that always remain
/// directly callable even in `CodeMode::CodeOnly`, and are never exposed as
/// nested `tools.*` calls inside `RunCode`.
pub const DIRECT_ONLY_TOOLS: &[&str] = &[
    RUN_CODE_TOOL,
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "Agent",
    "AgentSwarm",
    "SendMessage",
    "RoutineFinish",
    "CallTool",
];

/// Returns true when a tool may be exposed as a nested `tools.<Name>` binding
/// inside `RunCode`.
pub fn is_nested_ptc_tool(name: &str) -> bool {
    !DIRECT_ONLY_TOOLS.contains(&name)
}

/// Metadata describing one tool callable inside `RunCode`.
#[derive(Clone, Debug)]
pub struct PtcToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub read_only: bool,
}

impl PtcToolSpec {
    pub fn from_tool(tool: &dyn crate::tool::Tool) -> Self {
        let schema = tool.schema();
        let func = schema.get("function").unwrap_or(&schema);
        let description = func
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let parameters = func
            .get("parameters")
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        Self {
            name: tool.name().to_string(),
            description,
            parameters,
            read_only: tool.read_only(),
        }
    }
}

/// Model-facing JSON schema for `RunCode`.
pub fn run_code_tool_schema() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": RUN_CODE_TOOL,
            "description": "Execute an async JavaScript program in an isolated QuickJS sandbox to orchestrate multiple tool calls, filter/aggregate intermediate data locally, and return only the curated result. Pass `code` (the body of an async JS function; top-level `await` and `return` work) and `description` (a concise 5-10 word UI summary). Call tools via `await tools.<Name>(args)` and emit selected results via `inspect(...values)` (or `return value`). No Node/fs/network APIs exist—all workspace and MCP operations go through `tools.*`.",
            "parameters": {
                "type": "object",
                "properties": {
                    "description": {
                        "type": "string",
                        "description": "Concise 5-10 word summary of what this program does (shown in the UI). Provide `description` before `code` in the arguments."
                    },
                    "code": {
                        "type": "string",
                        "description": "Raw JavaScript source for the body of an async function (top-level `await` and `return` work). Do not wrap in markdown fences."
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": 1000,
                        "maximum": 300000,
                        "description": "Optional execution timeout in milliseconds (default 120000, max 300000)."
                    }
                },
                "required": ["description", "code"],
                "additionalProperties": false
            }
        }
    })
}

/// Build the system prompt section explaining `RunCode` and declaring nested
/// tools as concise TypeScript signatures. Returns an empty string when
/// `mode == CodeMode::Off`.
pub fn build_ptc_prompt_section(mode: CodeMode, tools: &[PtcToolSpec]) -> String {
    if mode == CodeMode::Off {
        return String::new();
    }
    let mut out = String::from("\n# Programmatic Tool Calling (RunCode)\n");
    match mode {
        CodeMode::Off => return String::new(),
        CodeMode::Hybrid => {
            out.push_str(
                "You have both standard direct tools and `RunCode` (an isolated QuickJS sandbox).\n\
                 - Use direct tools for simple single-step reads, searches, or targeted edits.\n\
                 - Prefer `RunCode` for multi-step retrieval, cross-file filtering/aggregation, \
                 batch edits, or multi-call MCP workflows so intermediate outputs stay out of \
                 the conversation context.\n",
            );
        }
        CodeMode::CodeOnly => {
            out.push_str(
                "Code-only mode is active: standard file, search, shell, and MCP tools are \
                 exposed ONLY as `tools.*` bindings inside `RunCode` (do not call them directly \
                 as top-level tool calls; only `RunCode` and interactive/subagent tools are \
                 directly callable).\n",
            );
        }
    }
    out.push_str(
        "Inside `RunCode`:\n\
         - Pure JavaScript (ES2023) in a fresh QuickJS sandbox: no Node APIs, no `fs`, no `fetch`, no `process`.\n\
         - Call tools with `await tools.Name(args)` (or `tools[\"mcp__server__tool\"](args)`). Arguments must be plain JSON objects.\n\
         - Independent read-only calls MAY run concurrently via `Promise.all([...])` (up to 10 in flight). \
           Mutating/write tools automatically execute serially one at a time in submission order behind a write barrier, \
           and every nested call still goes through full permission rules, hooks, and user approvals.\n\
         - Failed or rejected tool calls throw `ToolCallError` (with `.toolName` and `.message`); use `try/catch` to handle and continue.\n\
         - Emit only the distilled results you need with `inspect(...values)` (alias `text(value)`) or `return value`. \
           Uninspected intermediate tool results never enter model context. Always `await` all promises before finishing.\n\
         - `ALL_TOOLS` lists `{ name, description, readOnly }` for every available nested tool.\n",
    );

    if !tools.is_empty() {
        out.push_str("\nAvailable `tools` bindings:\n```ts\ndeclare namespace tools {\n");
        let mut used_bytes = 0usize;
        let mut omitted = 0usize;
        for spec in tools {
            let entry = render_ts_tool_declaration(spec);
            if used_bytes + entry.len() > MAX_SDK_BYTES {
                omitted += 1;
                continue;
            }
            used_bytes += entry.len();
            out.push_str(&entry);
        }
        out.push_str("}\n```\n");
        if omitted > 0 {
            out.push_str(&format!(
                "({omitted} additional tools omitted for brevity; inspect `ALL_TOOLS` inside `RunCode` to discover them.)\n"
            ));
        }
    }
    out
}

fn render_ts_tool_declaration(spec: &PtcToolSpec) -> String {
    let mut out = String::new();
    let first_line = spec
        .description
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    let summary = truncate_chars(first_line, 140);
    let mode_tag = if spec.read_only { "read-only" } else { "mutating" };
    if !summary.is_empty() {
        out.push_str(&format!("  /** [{mode_tag}] {summary} */\n"));
    } else {
        out.push_str(&format!("  /** [{mode_tag}] */\n"));
    }
    let args_ts = render_json_schema_ts(&spec.parameters, 0);
    if is_valid_js_ident(&spec.name) {
        out.push_str(&format!("  function {}(args: {}): Promise<string>;\n", spec.name, args_ts));
    } else {
        out.push_str(&format!(
            "  // Call via tools[{:?}](args: {}): Promise<string>\n",
            spec.name, args_ts
        ));
    }
    out
}

fn is_valid_js_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn render_json_schema_ts(schema: &Value, depth: usize) -> String {
    if depth >= 3 {
        return "unknown".to_string();
    }
    if let Some(enum_vals) = schema.get("enum").and_then(Value::as_array) {
        let parts: Vec<String> = enum_vals
            .iter()
            .filter_map(|v| serde_json::to_string(v).ok())
            .take(8)
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("string") => "string".to_string(),
        Some("integer" | "number") => "number".to_string(),
        Some("boolean") => "boolean".to_string(),
        Some("null") => "null".to_string(),
        Some("array") => {
            let item = schema
                .get("items")
                .map(|s| render_json_schema_ts(s, depth + 1))
                .unwrap_or_else(|| "unknown".to_string());
            format!("{item}[]")
        }
        Some("object") | None if schema.get("properties").and_then(Value::as_object).is_some() => {
            render_object_properties(schema, depth)
        }
        Some("object") => "Record<string, unknown>".to_string(),
        _ => "unknown".to_string(),
    }
}

fn render_object_properties(schema: &Value, depth: usize) -> String {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return "Record<string, unknown>".to_string();
    };
    if props.is_empty() {
        return "{}".to_string();
    }
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut keys: Vec<&String> = props.keys().collect();
    keys.sort();
    let mut fields = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(prop_schema) = props.get(key) else {
            continue;
        };
        let opt = if required.contains(&key.as_str()) {
            ""
        } else {
            "?"
        };
        let ts_type = render_json_schema_ts(prop_schema, depth + 1);
        if is_valid_js_ident(key) {
            fields.push(format!("{key}{opt}: {ts_type}"));
        } else {
            fields.push(format!("{key:?}{opt}: {ts_type}"));
        }
    }
    format!("{{ {} }}", fields.join("; "))
}

/// Normalize a tool name for fuzzy alias lookup (lowercase ASCII alphanumeric).
pub fn normalize_alias(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Build the JSON metadata array exposed as global `ALL_TOOLS` inside QuickJS.
pub fn all_tools_metadata(tools: &[PtcToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|spec| {
                let mut obj = Map::new();
                obj.insert("name".into(), Value::String(spec.name.clone()));
                obj.insert(
                    "description".into(),
                    Value::String(truncate_chars(&spec.description, 240)),
                );
                obj.insert("readOnly".into(), Value::Bool(spec.read_only));
                Value::Object(obj)
            })
            .collect(),
    )
}
