use super::*;

pub const LSP_TOOL: &str = "Lsp";

pub(crate) struct LspTool;

impl Tool for LspTool {
    fn name(&self) -> &'static str {
        LSP_TOOL
    }

    fn read_only(&self) -> bool {
        true
    }

    fn schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "function",
            "function": {
                "name": LSP_TOOL,
                "description": "Query a language server (LSP) for precise semantic code intelligence on a local workspace file: go-to-definition, find references, go-to-implementation, hover type/doc info, document symbols, and compiler/analyzer diagnostics. Prefer Lsp over text grep when tracing exact symbol definitions, cross-file references, types, or diagnostics in typed languages (Rust, TypeScript/JS, C#/.NET, Python, Go, C/C++). Line and character are 1-based (character uses UTF-16 code units, matching editors and LSP). Language servers are started lazily on first query and shut down automatically after inactivity.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "operation": {
                            "type": "string",
                            "enum": [
                                "goToDefinition",
                                "findReferences",
                                "goToImplementation",
                                "hover",
                                "documentSymbol",
                                "diagnostics"
                            ],
                            "description": "The LSP operation to execute. `goToDefinition`, `findReferences`, `goToImplementation`, and `hover` require `line` and `character`; `documentSymbol` and `diagnostics` operate on the whole file."
                        },
                        "file_path": {
                            "type": "string",
                            "description": "Path to the source file, relative to the working directory or absolute within allowed workspace roots."
                        },
                        "line": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based line number (required for goToDefinition, findReferences, goToImplementation, and hover)."
                        },
                        "character": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "1-based character column (UTF-16 code units, required for goToDefinition, findReferences, goToImplementation, and hover)."
                        }
                    },
                    "required": ["operation", "file_path"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.state.env.is_local() {
                return Err(
                    "Lsp currently supports local workspaces only; use Grep/Read or ExecCommand on remote workspaces."
                        .to_string(),
                );
            }
            if ctx.cwd.as_os_str().is_empty() {
                return Err(
                    "Lsp requires a bound workspace directory."
                        .to_string(),
                );
            }
            if !ctx.state.lsp.config().enabled {
                return Err(
                    "LSP code intelligence is disabled in settings (lsp.enabled = false)."
                        .to_string(),
                );
            }

            let op_raw = args["operation"]
                .as_str()
                .ok_or("Missing required parameter: operation")?;
            let operation = crate::lsp::LspOperation::parse(op_raw)?;

            let file_path = args["file_path"]
                .as_str()
                .or_else(|| args["path"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("Missing required parameter: file_path")?;

            let full = resolve_with_access(&ctx, file_path, false, FsAccess::Read)?;
            if let Some(message) = sandbox_read_rejection(&ctx, file_path, &full) {
                return Err(message);
            }
            if is_sensitive_file(&full) && !approved_this_call(&ctx, &full) {
                return Err(sensitive_file_error(&full));
            }

            let line = parse_positive_u32(&args, "line")?;
            let character = parse_positive_u32(&args, "character")?;
            if operation.requires_position() && (line.is_none() || character.is_none()) {
                return Err(format!(
                    "LSP operation `{op_raw}` requires both `line` and `character` (1-based integers)."
                ));
            }

            let output = ctx
                .state
                .lsp
                .query(
                    ctx.cwd,
                    crate::lsp::LspQuery {
                        operation,
                        file_path: full,
                        line,
                        character,
                    },
                )
                .await?;
            Ok(ToolEffect::plain(output))
        })
    }
}

fn parse_positive_u32(args: &serde_json::Value, key: &str) -> Result<Option<u32>, String> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let num = val
        .as_u64()
        .ok_or_else(|| format!("Parameter `{key}` must be a positive 1-based integer."))?;
    if num == 0 {
        return Err(format!(
            "Parameter `{key}` is 1-based and must be >= 1."
        ));
    }
    let num = u32::try_from(num)
        .map_err(|_| format!("Parameter `{key}` is out of range."))?;
    Ok(Some(num))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::SessionToolState;
    use pig_protocol::LspConfig;

    fn test_state() -> SessionToolState {
        let (tx, _rx) = async_channel::bounded(8);
        SessionToolState::new("s-lsp".into(), tx, vec![], vec![])
    }

    #[tokio::test]
    async fn lsp_tool_validates_position_and_disabled_flag() {
        let dir = std::env::temp_dir().join(format!(
            "pig_lsp_tool_test_{}_{}",
            std::process::id(),
            crate::model_io::now_ms()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("lib.rs");
        std::fs::write(&file, "pub fn demo() {}\n").expect("write");

        let state = test_state();
        let mut tracker = ChangeTracker::default();
        let tool = LspTool;

        // Missing line/character for position-based op.
        let ctx = ToolContext {
            cwd: &dir,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: Default::default(),
            additional_permissions: Default::default(),
        };
        let err = tool
            .execute(
                serde_json::json!({ "operation": "goToDefinition", "file_path": "lib.rs" }),
                ctx,
            )
            .await
            .err()
            .expect("missing position should error");
        assert!(err.contains("requires both `line` and `character`"), "{err}");

        // Disabled via config.
        state.lsp.set_config(
            LspConfig {
                enabled: false,
                ..Default::default()
            },
            true,
        );
        let ctx = ToolContext {
            cwd: &dir,
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: Default::default(),
            additional_permissions: Default::default(),
        };
        let err = tool
            .execute(
                serde_json::json!({ "operation": "documentSymbol", "file_path": "lib.rs" }),
                ctx,
            )
            .await
            .err()
            .expect("disabled lsp should error");
        assert!(err.contains("disabled"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_reports_all_six_builtin_language_presets() {
        let statuses = crate::lsp::probe_server_statuses(&LspConfig::default());
        for s in &statuses {
            eprintln!(
                "  lsp probe: {} ({}) available={} adapter={:?} cmd={:?}",
                s.id, s.label, s.available, s.adapter, s.resolved_command
            );
        }
        let ids: Vec<&str> = statuses.iter().map(|s| s.id.as_str()).collect();
        assert!(ids.contains(&"rust"));
        assert!(ids.contains(&"typescript"));
        assert!(ids.contains(&"csharp"));
        assert!(ids.contains(&"python"));
        assert!(ids.contains(&"go"));
        assert!(ids.contains(&"cpp"));
    }
}

