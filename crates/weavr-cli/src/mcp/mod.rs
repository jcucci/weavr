//! Lightweight synchronous stdio MCP server (`weavr mcp`).
//!
//! Implements newline-delimited JSON-RPC 2.0 over stdin/stdout with zero extra
//! dependencies (only `serde`, `serde_json`, and `std::io`), delegating every
//! tool call directly to the shared programmatic service layer.

mod tools;

use std::io::{self, BufRead, Write};

use serde::Serialize;
use serde_json::{json, Value};

use crate::cli::{McpArgs, VcsChoice};
use crate::config::WeavrConfig;
use crate::error::{exit_codes, CliError};

/// Default MCP protocol version advertised by this server.
///
/// `2025-03-26` introduces standard tool annotations (`readOnlyHint`,
/// `destructiveHint`, `idempotentHint`, `openWorldHint`).
pub(crate) const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";

/// Supported MCP protocol versions for negotiation during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Standard JSON-RPC 2.0 error codes.
pub(crate) mod rpc_error {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL_ERROR: i64 = -32603;
}

/// Outgoing JSON-RPC 2.0 error object.
#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

/// Outgoing JSON-RPC 2.0 response envelope.
#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

/// Negotiates the MCP protocol version against the client's requested version.
fn negotiate_protocol_version(params: Option<&Value>) -> &'static str {
    let requested = params
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str);

    if let Some(version) = requested {
        if let Some(&matched) = SUPPORTED_PROTOCOL_VERSIONS
            .iter()
            .find(|&&supported| supported == version)
        {
            return matched;
        }
    }

    DEFAULT_PROTOCOL_VERSION
}

/// Handles `initialize` and builds the MCP server capabilities response.
fn handle_initialize(params: Option<&Value>) -> Value {
    let protocol_version = negotiate_protocol_version(params);
    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        },
        "serverInfo": {
            "name": "weavr",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": "Recommended 2-call direct resolution workflow: (1) Call ast_merge_conflicts (defaults: partial=true, inspect_remaining=true, context_lines=8, include_scope=true) to auto-discover conflicted files, deterministically merge structural hunks, and immediately receive freshly re-indexed remaining_files with hunk IDs, content_hash values, context, and enclosing symbol scope. (2) If remaining_files is non-empty, call apply_resolutions with expected_hash — its response includes remaining_repo_conflicts so no follow-up check_conflicts call is needed. For read-only or proposal-only review without modifying disk, call inspect_conflicts (defaults: context_lines=8, include_scope=true; pass include_ast_preview=true) followed by apply_resolutions with proposals_path for human TUI review via `weavr --proposals`. Only call list_conflicts or check_conflicts when you specifically need a standalone file list or marker check."
    })
}

/// Handles a single JSON-RPC request line, returning `None` for valid notifications.
fn handle_line(
    line: &str,
    default_vcs: VcsChoice,
    config: &WeavrConfig,
) -> Option<JsonRpcResponse> {
    let raw: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(e) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                rpc_error::PARSE_ERROR,
                format!("Parse error: {e}"),
            ));
        }
    };

    let Some(mut obj) = raw.as_object().cloned() else {
        return Some(JsonRpcResponse::err(
            Value::Null,
            rpc_error::INVALID_REQUEST,
            "Invalid Request: expected JSON object",
        ));
    };

    // Distinguish absent `id` (notification) from explicit `id: null` or invalid `id` types.
    let id = match obj.remove("id") {
        None => None,
        Some(v) if v.is_string() || v.is_number() => Some(v),
        Some(_) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                rpc_error::INVALID_REQUEST,
                "Invalid Request: id must be a string or number",
            ));
        }
    };

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(JsonRpcResponse::err(
            id.unwrap_or(Value::Null),
            rpc_error::INVALID_REQUEST,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }

    let Some(Value::String(method)) = obj.remove("method") else {
        return Some(JsonRpcResponse::err(
            id.unwrap_or(Value::Null),
            rpc_error::INVALID_REQUEST,
            "Invalid Request: missing or non-string method",
        ));
    };

    let params = obj.remove("params");

    // Notifications omit `id` and MUST NOT receive a response per JSON-RPC 2.0.
    let id = id?;

    let response = match method.as_str() {
        "initialize" => JsonRpcResponse::ok(id, handle_initialize(params.as_ref())),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => {
            let defs = tools::tool_definitions();
            match serde_json::to_value(defs) {
                Ok(tools_json) => JsonRpcResponse::ok(id, json!({ "tools": tools_json })),
                Err(e) => JsonRpcResponse::err(
                    id,
                    rpc_error::INTERNAL_ERROR,
                    format!("Failed to serialize tool definitions: {e}"),
                ),
            }
        }
        "tools/call" => match tools::dispatch_tool_call(params, default_vcs, config) {
            Ok(result) => match serde_json::to_value(result) {
                Ok(value) => JsonRpcResponse::ok(id, value),
                Err(e) => JsonRpcResponse::err(
                    id,
                    rpc_error::INTERNAL_ERROR,
                    format!("Failed to serialize tool result: {e}"),
                ),
            },
            Err(err) => JsonRpcResponse::err(id, err.code, err.message),
        },
        other => JsonRpcResponse::err(
            id,
            rpc_error::METHOD_NOT_FOUND,
            format!("Method not found: {other}"),
        ),
    };

    Some(response)
}

/// Writes a single newline-delimited JSON-RPC response, returning `Ok(false)` on `BrokenPipe`.
fn write_response<W: Write>(writer: &mut W, response: &JsonRpcResponse) -> Result<bool, CliError> {
    let encoded = serde_json::to_vec(response).map_err(io::Error::other)?;
    for write_res in [
        writer.write_all(&encoded),
        writer.write_all(b"\n"),
        writer.flush(),
    ] {
        if let Err(err) = write_res {
            if err.kind() == io::ErrorKind::BrokenPipe {
                return Ok(false);
            }
            return Err(CliError::Io(err));
        }
    }
    Ok(true)
}

/// Runs the stdio JSON-RPC 2.0 loop over arbitrary `BufRead` and `Write` streams.
pub(crate) fn serve<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    default_vcs: VcsChoice,
    config: &WeavrConfig,
) -> Result<(), CliError> {
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            // EOF — clean shutdown
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(response) = handle_line(trimmed, default_vcs, config) {
            if !write_response(&mut writer, &response)? {
                break;
            }
        }
    }

    Ok(())
}

/// Entrypoint for `weavr mcp`.
pub fn run(args: &McpArgs, config: &WeavrConfig) -> Result<i32, CliError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve(stdin.lock(), stdout.lock(), args.vcs, config)?;
    Ok(exit_codes::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn default_config() -> WeavrConfig {
        WeavrConfig::from_raw(&crate::config::RawConfig::default()).unwrap()
    }

    fn run_session(lines: &[&str]) -> Vec<Value> {
        let input = format!("{}\n", lines.join("\n"));
        let mut out = Vec::new();
        serve(
            Cursor::new(input.as_bytes()),
            &mut out,
            VcsChoice::Auto,
            &default_config(),
        )
        .unwrap();

        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).expect("valid JSON-RPC line"))
            .collect()
    }

    #[test]
    fn initialize_and_notifications_initialized_handshake() {
        let responses = run_session(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":"ping-1","method":"ping"}"#,
        ]);

        // Notification produces no response; initialize + ping produce 2 responses
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0]["jsonrpc"], "2.0");
        assert_eq!(responses[0]["id"], 1);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(responses[0]["result"]["serverInfo"]["name"], "weavr");
        assert_eq!(
            responses[0]["result"]["capabilities"]["tools"]["listChanged"],
            false
        );

        assert_eq!(responses[1]["id"], "ping-1");
        assert_eq!(responses[1]["result"], json!({}));
    }

    #[test]
    fn initialize_falls_back_to_default_protocol_version_when_unknown() {
        let responses = run_session(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}}"#,
        ]);
        assert_eq!(
            responses[0]["result"]["protocolVersion"],
            DEFAULT_PROTOCOL_VERSION
        );
    }

    #[test]
    fn tools_list_exposes_five_tools_with_expected_annotations() {
        let responses = run_session(&[r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#]);
        assert_eq!(responses.len(), 1);
        let tools = responses[0]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);

        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "list_conflicts",
                "inspect_conflicts",
                "ast_merge_conflicts",
                "apply_resolutions",
                "check_conflicts",
            ]
        );

        // Verify read-only hints on inspection/discovery tools
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[1]["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[4]["annotations"]["readOnlyHint"], true);

        // Verify mutating tools are not readOnly
        assert_eq!(tools[2]["annotations"]["readOnlyHint"], false);
        assert_eq!(tools[2]["annotations"]["idempotentHint"], true);
        assert_eq!(tools[3]["annotations"]["readOnlyHint"], false);
        assert_eq!(tools[3]["annotations"]["destructiveHint"], true);
        assert_eq!(tools[3]["annotations"]["idempotentHint"], false);

        // Verify inspect_conflicts and ast_merge_conflicts schema defaults
        let inspect_props = &tools[1]["inputSchema"]["properties"];
        assert_eq!(inspect_props["context_lines"]["default"], 8);
        assert_eq!(inspect_props["include_scope"]["default"], true);

        let ast_props = &tools[2]["inputSchema"]["properties"];
        assert_eq!(ast_props["inspect_remaining"]["default"], true);
        assert_eq!(ast_props["context_lines"]["default"], 8);
        assert_eq!(ast_props["include_scope"]["default"], true);

        // Verify apply_resolutions strategy enum matches compiled features
        let strategies: Vec<&str> = tools[3]["inputSchema"]["properties"]["files"]["items"]
            ["properties"]["resolutions"]["items"]["properties"]["strategy"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(strategies.contains(&"left"));
        assert!(strategies.contains(&"right"));
        assert!(strategies.contains(&"both"));
        assert!(strategies.contains(&"manual"));
        assert_eq!(strategies.contains(&"ast"), cfg!(feature = "ast"));
        assert_eq!(strategies.contains(&"ai"), cfg!(feature = "ai"));
    }

    #[test]
    fn malformed_json_and_unknown_method_return_standard_rpc_errors() {
        let responses = run_session(&[
            "{not valid json",
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"no_such_method"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"missing_tool"}}"#,
        ]);

        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["error"]["code"], rpc_error::PARSE_ERROR);
        assert_eq!(responses[1]["error"]["code"], rpc_error::INVALID_REQUEST);
        assert_eq!(responses[2]["error"]["code"], rpc_error::METHOD_NOT_FOUND);
        assert_eq!(responses[3]["error"]["code"], rpc_error::INVALID_PARAMS);
    }

    #[test]
    fn invalid_request_variants_preserve_id_and_reject_null_id() {
        let responses = run_session(&[
            "[]",
            "{}",
            r#"{"jsonrpc":"2.0","id":7}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
        ]);

        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["error"]["code"], rpc_error::INVALID_REQUEST);
        assert_eq!(responses[0]["id"], Value::Null);
        assert_eq!(responses[1]["error"]["code"], rpc_error::INVALID_REQUEST);
        assert_eq!(responses[1]["id"], Value::Null);
        assert_eq!(responses[2]["error"]["code"], rpc_error::INVALID_REQUEST);
        assert_eq!(responses[2]["id"], 7);
        assert_eq!(responses[3]["error"]["code"], rpc_error::INVALID_REQUEST);
        assert_eq!(responses[3]["id"], Value::Null);
    }

    #[test]
    fn broken_pipe_on_stdout_shuts_down_cleanly() {
        struct BrokenPipeWriter;
        impl Write for BrokenPipeWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let input = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let res = serve(
            Cursor::new(input.as_bytes()),
            BrokenPipeWriter,
            VcsChoice::Auto,
            &default_config(),
        );
        assert!(res.is_ok());
    }
}
