//! Structured routine outcome tools (`RoutineNoUpdate` and `RoutineReportFailure`).
//!
//! Automated routines invoke these read-only stateless tools to record clean,
//! machine-readable outcomes instead of relying solely on fragile plain-text sentinels.

use std::future::Future;
use std::pin::Pin;

use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolEffect};
use crate::routines::{ROUTINE_NO_UPDATE_TOOL, ROUTINE_REPORT_FAILURE_TOOL};

/// Structured quiet-completion tool for automated routines.
pub struct RoutineNoUpdateTool;

/// Structured failure-reporting tool for automated routines.
pub struct RoutineReportFailureTool;

impl Tool for RoutineNoUpdateTool {
    fn name(&self) -> &'static str {
        ROUTINE_NO_UPDATE_TOOL
    }

    fn read_only(&self) -> bool {
        true
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": ROUTINE_NO_UPDATE_TOOL,
                "description": "ONLY call during an automated Routine execution (prompted with `[Routine: ...]`) when everything checked is normal and nothing requires user attention or channel notification. Marks the routine run as `quiet` cleanly without generating unread badges or spamming chat.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "reason": {
                            "type": "string",
                            "description": "Optional brief internal note summarizing what was checked and found normal (stored in run history only, not posted to chat)."
                        }
                    },
                    "required": []
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        Box::pin(async move {
            let reason = args
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let payload = json!({
                "status": "quiet",
                "reason": reason,
            });
            Ok(ToolEffect::plain(payload.to_string()))
        })
    }
}

impl Tool for RoutineReportFailureTool {
    fn name(&self) -> &'static str {
        ROUTINE_REPORT_FAILURE_TOOL
    }

    fn read_only(&self) -> bool {
        true
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": ROUTINE_REPORT_FAILURE_TOOL,
                "description": "ONLY call during an automated Routine execution (prompted with `[Routine: ...]`) when a prerequisite, external dependency, or verification step fails and prevents the routine from completing normally. Marks the run as `failed` with a structured error message.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "reason": {
                            "type": "string",
                            "description": "Concise explanation of why the routine run failed."
                        },
                        "details": {
                            "type": "string",
                            "description": "Optional diagnostic details or stderr excerpt."
                        }
                    },
                    "required": ["reason"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        Box::pin(async move {
            let reason = args
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "missing required parameter `reason`".to_string())?;
            let details = args
                .get("details")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let payload = json!({
                "status": "failed",
                "reason": reason,
                "details": details,
            });
            Ok(ToolEffect::plain(payload.to_string()))
        })
    }
}
