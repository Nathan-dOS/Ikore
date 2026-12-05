//! The MCP protocol of the Sky server, without I/O (`ST-R10`, `ST-R13`, `E4`, `4-Q4`, `3-Q2`).
//!
//! The host listener reads frames and writes replies; this module decides what each frame
//! means. A `tools/call` is handed back to the caller, which runs it through
//! [`super::dispatch_api_tool_call`] on the search pool, so every transport shares one core.

use serde_json::{Value, json};

use super::{
    ExecutorSkyPolicy, TOOL_PROPOSE_CONSTELLATION, TOOL_PROPOSE_STARS, TOOL_READ_STAR, TOOL_SEARCH,
    ToolErrorCode, ToolErrorEnvelope, announced_sky_tools,
};

/// MCP protocol revisions the server speaks, oldest first (`4-Q4`).
pub const SUPPORTED_MCP_VERSIONS: [&str; 4] =
    ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Name the server announces in `initialize`.
pub const SERVER_NAME: &str = "ikore";

/// The version answered to `initialize`: the requested one when supported, otherwise the
/// newest supported one (`4-Q4`).
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    requested
        .and_then(|requested| {
            SUPPORTED_MCP_VERSIONS
                .iter()
                .find(|version| **version == requested)
                .copied()
        })
        .unwrap_or(SUPPORTED_MCP_VERSIONS[SUPPORTED_MCP_VERSIONS.len() - 1])
}

/// Tool families with their own admission queues on a connection (`FD4`, `4-Q5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolFamily {
    /// `search`, `read_star`, and `propose_constellation(inspect)`: the `E4`/`E5` limits.
    Search,
    /// Proposals that prepare writes.
    Write,
}

/// The family of a call, from its tool name and arguments.
pub fn tool_family(tool: &str, arguments: &Value) -> ToolFamily {
    let inspect = arguments.get("op").and_then(Value::as_str) == Some("inspect");
    match tool {
        TOOL_PROPOSE_STARS => ToolFamily::Write,
        TOOL_PROPOSE_CONSTELLATION if !inspect => ToolFamily::Write,
        _ => ToolFamily::Search,
    }
}

fn tool_descriptor(name: &str) -> Value {
    let (description, schema) = match name {
        TOOL_SEARCH => (
            "Search the project's Sky (Stars and Constellations). Each query costs one unit of the step's search budget. Results never contain source code.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["queries"],
                "properties": {
                    "queries": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "required": ["type"],
                            "properties": {
                                "type": {"enum": ["project", "feature", "stage", "kind", "language", "docs", "symbol", "path", "recent"]},
                                "query": {"type": "string"},
                                "kinds": {"type": "array", "items": {"type": "string"}},
                                "language": {"enum": ["rust", "typescript", "javascript", "python", "c", "csharp"]},
                                "symbol": {"type": "string"},
                                "path": {"type": "string"},
                                "pulsations": {"type": "integer", "minimum": 1}
                            }
                        }
                    },
                    "projects": {"type": "array", "items": {"type": "string"}}
                }
            }),
        ),
        TOOL_READ_STAR => (
            "Read one Star of this project by ID.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {"id": {"type": "string"}}
            }),
        ),
        TOOL_PROPOSE_STARS => (
            "Propose new, changed, or deleted Stars. Accepted items publish when the stage ends.",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["items"],
                "properties": {"items": {"type": "array", "minItems": 1, "items": {"type": "object"}}}
            }),
        ),
        _ => (
            "Ensure a Constellation exists, inspect one by path, or propose its section prose.",
            json!({
                "type": "object",
                "required": ["op"],
                "properties": {"op": {"enum": ["ensure", "inspect", "set_prose"]}}
            }),
        ),
    };
    json!({"name": name, "description": description, "inputSchema": schema})
}

/// Describes the tools permitted by the effective step policy.
pub fn tools_for_policy(policy: &ExecutorSkyPolicy) -> Vec<Value> {
    announced_sky_tools(policy)
        .iter()
        .map(|name| tool_descriptor(name))
        .collect()
}

/// What the listener does with one frame.
#[derive(Debug, Clone, PartialEq)]
pub enum McpAction {
    /// Write this reply.
    Reply(Value),
    /// Run this tool call and answer `id` with [`call_result`].
    Call {
        id: Value,
        tool: String,
        arguments: Value,
    },
    /// A notification; nothing to write.
    Ignore,
}

/// The per-connection MCP state: the negotiated version and the requested one, for the log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpSession {
    pub requested_version: Option<String>,
    pub negotiated_version: Option<&'static str>,
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// A JSON-RPC error reply.
pub fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The reply to an oversized frame: `frame_too_large` with a null `id`, after which the
/// listener closes the connection (`3-Q2`, `E4`).
pub fn frame_too_large_reply() -> Value {
    let envelope = ToolErrorEnvelope::of(ToolErrorCode::FrameTooLarge);
    json!({
        "jsonrpc": "2.0",
        "id": Value::Null,
        "error": {
            "code": -32600,
            "message": envelope.error.message,
            "data": {"code": envelope.error.code.as_str()}
        }
    })
}

impl McpSession {
    /// Interprets one frame for an execution holding `policy` (`ST-R10`).
    pub fn handle(&mut self, frame: &str, policy: &ExecutorSkyPolicy) -> McpAction {
        let Ok(message) = serde_json::from_str::<Value>(frame) else {
            return McpAction::Reply(jsonrpc_error(Value::Null, -32700, "Parse error"));
        };
        let id = message.get("id").cloned();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(id) = id else {
            return McpAction::Ignore;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let negotiated = negotiate_protocol_version(requested.as_deref());
                self.requested_version = requested;
                self.negotiated_version = Some(negotiated);
                McpAction::Reply(jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")}
                    }),
                ))
            }
            "ping" => McpAction::Reply(jsonrpc_result(id, json!({}))),
            "tools/list" => McpAction::Reply(jsonrpc_result(
                id,
                json!({
                    "tools": tools_for_policy(policy)
                }),
            )),
            "tools/call" => {
                let tool = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                McpAction::Call {
                    id,
                    tool,
                    arguments,
                }
            }
            _ => McpAction::Reply(jsonrpc_error(id, -32601, "Method not found")),
        }
    }
}

/// The `tools/call` reply: the tool output as JSON text, or the error envelope with `isError`
/// (`ST-R13`). The text is tool output, never instructions (`TrustClass::ToolOutput`).
pub fn call_result(id: Value, result: &Result<Value, ToolErrorEnvelope>) -> Value {
    let (text, is_error) = match result {
        Ok(value) => (value.to_string(), false),
        Err(envelope) => (serde_json::to_string(envelope).unwrap_or_default(), true),
    };
    jsonrpc_result(
        id,
        json!({"content": [{"type": "text", "text": text}], "isError": is_error}),
    )
}

/// A tool that is not announced to this execution is refused by the core even when called by
/// hand (`ST-R10`).
pub fn is_announced(policy: &ExecutorSkyPolicy, tool: &str) -> bool {
    announced_sky_tools(policy).iter().any(|name| name == tool)
}

/// Runs MCP frames in process through the same session and core as the listener; the
/// `4.0` proof and the qualification use it without a pipe (`4-Q49`).
pub fn roundtrip_in_process(
    host: &super::SkyToolHost,
    context: &crate::search::HostSearchContext,
    policy: &ExecutorSkyPolicy,
    frames: &[&str],
) -> Vec<Value> {
    let mut session = McpSession::default();
    let mut replies = Vec::new();
    for frame in frames {
        match session.handle(frame, policy) {
            McpAction::Reply(reply) => replies.push(reply),
            McpAction::Ignore => {}
            McpAction::Call {
                id,
                tool,
                arguments,
            } => {
                let result = if is_announced(policy, &tool) {
                    super::dispatch_api_tool_call(
                        host,
                        context,
                        policy,
                        &format!("in-process:{id}"),
                        &tool,
                        &arguments,
                    )
                } else {
                    Err(ToolErrorEnvelope::of(ToolErrorCode::ToolNotGranted))
                };
                replies.push(call_result(id, &result));
            }
        }
    }
    replies
}
