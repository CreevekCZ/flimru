//! The stdio MCP lifecycle and session tools. Tool calls use the same socket
//! protocol as the CLI; initialization and discovery require no open TUI.

use super::{Client, Control, GUIDANCE, Request, transport};
use anyhow::{Result, ensure};
use clap::ValueEnum;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub(super) fn serve(client: Client) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    let mut server = StdioServer {
        client: &client,
        protocol: None,
        ready: false,
    };
    loop {
        line.clear();
        if (&mut input)
            .take(transport::MAX_REQUEST as u64 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        ensure!(
            line.len() <= transport::MAX_REQUEST,
            "MCP message exceeded the size limit"
        );
        if let Some(response) = server.handle(&line) {
            serde_json::to_writer(&mut output, &response)?;
            writeln!(output)?;
            output.flush()?;
        }
    }
}

struct StdioServer<'a> {
    client: &'a Client,
    protocol: Option<&'static str>,
    ready: bool,
}

impl StdioServer<'_> {
    fn handle(&mut self, line: &[u8]) -> Option<Value> {
        let message: Value = match serde_json::from_slice(line) {
            Ok(message) => message,
            Err(_) => return Some(error(&Value::Null, -32700, "Invalid JSON")),
        };
        let id = message.get("id");
        let method = message.get("method").and_then(Value::as_str);
        if message["jsonrpc"] != "2.0"
            || method.is_none()
            || id.is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64()))
        {
            return Some(error(&Value::Null, -32600, "Invalid JSON-RPC request"));
        }
        let params = &message["params"];
        let Some(id) = id else {
            if method == Some("notifications/initialized") && self.protocol.is_some() {
                self.ready = true;
            }
            return None;
        };
        let result = match method {
            Some("initialize") => {
                let Some(requested) = params["protocolVersion"].as_str() else {
                    return Some(error(id, -32602, "A protocolVersion is required"));
                };
                let version = VERSIONS
                    .iter()
                    .copied()
                    .find(|version| *version == requested)
                    .unwrap_or(VERSIONS[0]);
                self.protocol = Some(version);
                self.ready = false;
                json!({
                    "protocolVersion": version,
                    "serverInfo": {"name": "flimru", "version": env!("CARGO_PKG_VERSION")},
                    "capabilities": {"tools": {}},
                    "instructions": format!("No open terminal is needed. Check flimru_sessions and reuse a matching workspace, device and configuration first. Linked Git worktrees share one owner. Use a worktrees[].selector from flimru_sessions or flimru_targets as worktree on both flimru_targets and flimru_start. Without a selector, these tools use the server checkout. Use exact target values, edit only the chosen workspace, and keep the next cursor from flimru_logs. {GUIDANCE}")
                })
            }
            Some("ping") => json!({}),
            Some("tools/list") if self.ready => json!({"tools": tools()}),
            Some("tools/call") if self.ready => match self.call(params) {
                Some(result) => result,
                None => return Some(error(id, -32602, "Unknown MCP tool")),
            },
            Some("tools/list" | "tools/call") => {
                return Some(error(id, -32002, "Initialize the MCP session first"));
            }
            _ => return Some(error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn call(&self, params: &Value) -> Option<Value> {
        let tool = params["name"].as_str()?;
        let action = match tool {
            "flimru_targets" => "targets",
            "flimru_sessions" => "sessions",
            "flimru_start" => "start",
            "flimru_logs" => "logs",
            "flimru_history" => "history",
            "flimru_control" => "control",
            _ => return None,
        };
        let result = (|| -> Result<Value> {
            let mut args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let Some(fields) = args.as_object_mut() else {
                anyhow::bail!("Tool arguments must be an object.");
            };
            ensure!(
                !fields.contains_key("action") && !fields.contains_key("until"),
                "Unexpected tool argument."
            );
            // A present but invalid selector must never turn into the
            // default checkout (Option<String> otherwise accepts null).
            if let Some(selector) = fields.get("worktree") {
                ensure!(
                    selector.as_str().is_some_and(|s| !s.trim().is_empty()),
                    "Specify a non-empty worktree selector or omit worktree."
                );
            }
            fields.insert("action".into(), json!(action));
            let request: Request = serde_json::from_value(args)?;
            if let Request::Logs { limit, .. } | Request::History { limit, .. } = &request {
                ensure!(
                    (4..=flimru::session_log::MAX_READ).contains(limit),
                    "Log limit must be between 4 and 65536 bytes."
                );
            }
            self.client.request(request)
        })();
        Some(match result {
            Ok(value) => {
                let mut reply = json!({"content": [{"type": "text", "text": value.to_string()}]});
                if matches!(self.protocol, Some("2025-11-25" | "2025-06-18")) {
                    reply["structuredContent"] = value;
                }
                reply
            }
            Err(error) => {
                json!({"content": [{"type": "text", "text": format!("{error:#}")}], "isError": true})
            }
        })
    }
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tools() -> [Value; 6] {
    let worktree = || json!({"type":"string","minLength":1,"description":"Optional worktrees[].selector, exact branch or absolute checkout path. Defaults to this MCP server’s project. Prefer the selector to detect replacements."});
    let id = || json!({"type": "string", "description": "Full session ID returned by Flimru."});
    [
        tool(
            "flimru_targets",
            &format!(
                "Discover worktrees, exact device IDs, availability and launch options without a terminal. Devices incompatible with the project's platforms are hidden. Use show_incompatible for diagnostics and check unavailable_devices per configuration. Pass worktree to inspect that checkout’s own SDK and configurations, then reuse the returned worktree on start. Outside Git omit worktree. Use next_config_offset for the next page. {GUIDANCE}"
            ),
            json!({"worktree": worktree(), "show_incompatible": {"type": "boolean", "default": false, "description": "Include incompatible devices for inspection. This does not enable launching on unsupported platforms."}, "config_offset": {"type": "integer", "minimum": 0, "default": 0}}),
            &[],
            true,
        ),
        tool(
            "flimru_sessions",
            "Check for reusable sessions first. List live and retained ended sessions or inspect one by ID. Use worktrees[].selector for a different checkout even when no runs exist. Check state, exit outcome, error_summary and control availability. A null control reason means available.",
            json!({"id": id()}),
            &[],
            true,
        ),
        tool(
            "flimru_start",
            "Start one run with an exact device ID. Pass the worktree returned by flimru_targets to start there without changing the open catalog. All linked checkouts share one owner. Choose config or config_index, or use one-off entry/mode/flavor options separately. Built-in Debug is the default when no launch file exists. Save the session ID.",
            json!({
                "worktree": worktree(),
                "device": {"type": "string", "description": "Exact device ID from flimru_targets."},
                "config": {"type": "string", "description": "Exact unambiguous configuration name."},
                "entry": {"type":"string","description":"One-off existing workspace-relative Dart app entry point, default lib/main.dart."},
                "mode": {"type":"string","enum":["debug","profile","release"],"description":"One-off Flutter mode, default debug."},
                "flavor": {"type":"string","description":"One-off verified Flutter flavor name."},
                "config_index": {"type": "integer", "minimum": 1, "description": "One-based configuration index from flimru_targets."}
            }),
            &["device"],
            false,
        ),
        tool(
            "flimru_logs",
            "Read bounded plain-text console output, run state and any error_summary. Omit cursor for recent output, use 0 for the earliest retained output, or pass the previous cursor for later output. A truncated result indicates omitted earlier output. Call again for more data.",
            json!({
                "id": id(),
                "cursor": {"type": "integer", "minimum": 0, "description": "Byte cursor returned by the preceding read of this session."},
                "limit": {"type": "integer", "minimum": 4, "maximum": flimru::session_log::MAX_READ, "default": super::MCP_LOG_BYTES}
            }),
            &["id"],
            true,
        ),
        tool(
            "flimru_history",
            "List saved runs in one checkout or read a private redacted transcript after Flimru closes. Use a saved run ID from the list. Omit cursor for recent output or use 0 for the beginning.",
            json!({
                "worktree": worktree(),
                "id": {"type":"string","description":"Saved run ID from flimru_history."},
                "cursor": {"type":"integer","minimum":0},
                "limit": {"type":"integer","minimum":4,"maximum":flimru::session_log::MAX_READ,"default":super::MCP_LOG_BYTES}
            }),
            &[],
            true,
        ),
        tool(
            "flimru_control",
            "Request a named control on one Flutter session. Read logs for Flutter's reload or restart result. Stop preserves every other session.",
            json!({
                "id": id(),
                "control": {"type": "string", "enum": Control::value_variants()}
            }),
            &["id", "control"],
            false,
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        },
        "annotations": {"readOnlyHint": read_only, "openWorldHint": false}
    })
}
