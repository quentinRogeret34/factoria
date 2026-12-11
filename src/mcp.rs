use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};

use crate::protocol::call_daemon_blocking;

/// Run the MCP stdio JSON-RPC 2.0 server shim bound to `run_id`.
pub fn serve_stdio(run_id: &str, socket_path: &Path) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                });
                writeln!(out, "{}", serde_json::to_string(&err_resp)?)?;
                out.flush()?;
                continue;
            }
        };

        if let Some(resp) = handle_jsonrpc_message(&msg, run_id, socket_path) {
            writeln!(out, "{}", serde_json::to_string(&resp)?)?;
            out.flush()?;
        }
    }

    Ok(())
}

pub fn handle_jsonrpc_message(msg: &Value, run_id: &str, socket_path: &Path) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (no `id`) do not receive a JSON-RPC response.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap();

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "lfactory",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        })),

        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),

        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": tool_definitions()
            }
        })),

        "tools/call" => {
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let tool_result = dispatch_tool_call(tool_name, args, run_id, socket_path);
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": tool_result
            }))
        }

        other => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("method not found: {other}")
            }
        })),
    }
}

fn dispatch_tool_call(tool_name: &str, mut args: Value, run_id: &str, socket_path: &Path) -> Value {
    if !args.is_object() {
        args = json!({});
    }
    args.as_object_mut()
        .unwrap()
        .insert("run_id".to_string(), Value::String(run_id.to_string()));

    let (rpc_method, timeout) = match tool_name {
        "factory_get_blueprint" => ("mcp.get_blueprint", Some(Duration::from_secs(30))),
        "factory_enter_stage" => ("mcp.enter_stage", Some(Duration::from_secs(30))),
        "factory_report_output" => ("mcp.report_output", Some(Duration::from_secs(30))),
        // Blocking gate call: allow waiting indefinitely until the human resolves it in the desktop app or CLI.
        "factory_request_gate" => ("mcp.request_gate", None),
        "factory_gate_status" => ("mcp.gate_status", Some(Duration::from_secs(30))),
        "factory_complete" => ("mcp.complete", Some(Duration::from_secs(30))),
        unknown => {
            return tool_error(format!("unknown tool '{unknown}'"));
        }
    };

    match call_daemon_blocking(socket_path, rpc_method, args, timeout) {
        Ok(resp) if resp.ok => {
            let text = serde_json::to_string_pretty(&resp.result.unwrap_or_else(|| json!({})))
                .unwrap_or_else(|_| "{}".to_string());
            json!({
                "content": [{ "type": "text", "text": text }],
                "isError": false
            })
        }
        Ok(resp) => tool_error(resp.error.unwrap_or_else(|| "daemon error".to_string())),
        Err(e) => tool_error(format!("failed to reach lfactory daemon: {e}")),
    }
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "factory_get_blueprint",
            "description": "Return the factory blueprint (stages, transitions with 'when' conditions, gates, current stage, and allowed next stages).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "factory_enter_stage",
            "description": "Validate the transition from the current stage and enter the target stage. Returns an error with allowed next stages if invalid.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stage": {
                        "type": "string",
                        "description": "Target stage name (or 'end')."
                    }
                },
                "required": ["stage"]
            }
        },
        {
            "name": "factory_report_output",
            "description": "Record outputs and artifacts (PR URL, modified files, summaries) for a stage.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "stage": { "type": "string" },
                    "outputs": { "type": "string" },
                    "artifacts": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "required": ["stage", "outputs"]
            }
        },
        {
            "name": "factory_request_gate",
            "description": "Request human approval on a stage gate and block until the user approves or requests revision in the desktop app or CLI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "gate": { "type": "string", "description": "Gate name from the stage definition." },
                    "summary": { "type": "string", "description": "Summary of what the human should review." },
                    "stage": { "type": "string", "description": "Optional stage name (defaults to current stage)." }
                },
                "required": ["gate", "summary"]
            }
        },
        {
            "name": "factory_gate_status",
            "description": "Check the status and decision of a gate (fallback polling if blocking is interrupted).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "gate_id": { "type": "string" },
                    "gate": { "type": "string" }
                }
            }
        },
        {
            "name": "factory_complete",
            "description": "Mark the factory run as completed with a final summary.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string" }
                },
                "required": ["summary"]
            }
        }
    ])
}
