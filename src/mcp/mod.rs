//! Model Context Protocol (MCP) JSON-RPC 2.0 server over `stdin`/`stdout` (`--mcp`).

pub mod json;
mod tools;

use std::io::{self, BufRead, BufWriter, Write};

use crate::font::FontAtlas;
use crate::shell::BrowserShell;

use json::{parse_json, JsonValue};
use tools::{call_tool, tool_definitions, ToolError};

const PROTOCOL_VERSION: &str = "2024-11-05";

pub struct McpServer {
    shell: BrowserShell,
    initialized: bool,
}

impl Default for McpServer {
    fn default() -> Self {
        Self::new()
    }
}

impl McpServer {
    pub fn new() -> Self {
        let mut shell = BrowserShell::new("uranium://welcome", 1280.0, 800.0);
        let font_atlas = FontAtlas::new();
        shell.set_text_measurer(Some(font_atlas.text_measurer()));
        Self {
            shell,
            initialized: false,
        }
    }

    /// Process a single JSON-RPC 2.0 message string. Returns `None` for notifications.
    pub fn handle_message(&mut self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let req = match parse_json(trimmed) {
            Ok(v) => v,
            Err(err) => {
                return Some(error_response(JsonValue::Null, -32700, &format!("Parse error: {err}")));
            }
        };
        let id_opt = req.get("id").cloned();
        let Some(method) = req.get("method").and_then(JsonValue::as_str) else {
            return id_opt.map(|id| error_response(id, -32600, "Invalid Request: missing method"));
        };
        let params = req
            .get("params")
            .cloned()
            .unwrap_or_else(|| JsonValue::Object(Vec::new()));

        // Notifications carry no `id` and must not elicit a response.
        let Some(id) = id_opt else {
            if method == "notifications/initialized" {
                self.initialized = true;
            }
            return None;
        };

        let resp = match method {
            "initialize" => {
                self.initialized = true;
                ok_response(
                    id,
                    JsonValue::obj(vec![
                        ("protocolVersion", JsonValue::str(PROTOCOL_VERSION)),
                        (
                            "capabilities",
                            JsonValue::obj(vec![("tools", JsonValue::obj(vec![]))]),
                        ),
                        (
                            "serverInfo",
                            JsonValue::obj(vec![
                                ("name", JsonValue::str("uranium-238")),
                                ("version", JsonValue::str(env!("CARGO_PKG_VERSION"))),
                            ]),
                        ),
                    ]),
                )
            }
            "ping" => ok_response(id, JsonValue::obj(vec![])),
            "tools/list" => ok_response(id, JsonValue::obj(vec![("tools", tool_definitions())])),
            "tools/call" => self.handle_tool_call(id, &params),
            _ => error_response(id, -32601, &format!("Method not found: {method}")),
        };
        Some(resp)
    }

    fn handle_tool_call(&mut self, id: JsonValue, params: &JsonValue) -> String {
        let Some(tool_name) = params.get("name").and_then(JsonValue::as_str) else {
            return error_response(id, -32602, "Invalid params: missing tool 'name'");
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| JsonValue::Object(Vec::new()));
        if !matches!(args, JsonValue::Object(_)) {
            return error_response(id, -32602, "Invalid params: 'arguments' must be an object");
        }
        match call_tool(&mut self.shell, tool_name, &args) {
            Ok(payload) => ok_response(
                id,
                JsonValue::obj(vec![
                    (
                        "content",
                        JsonValue::Array(vec![JsonValue::obj(vec![
                            ("type", JsonValue::str("text")),
                            ("text", JsonValue::str(payload.to_json_string())),
                        ])]),
                    ),
                    ("isError", JsonValue::Bool(false)),
                ]),
            ),
            Err(ToolError::InvalidParams(msg)) => error_response(id, -32602, &msg),
            Err(ToolError::Execution(msg)) => ok_response(
                id,
                JsonValue::obj(vec![
                    (
                        "content",
                        JsonValue::Array(vec![JsonValue::obj(vec![
                            ("type", JsonValue::str("text")),
                            ("text", JsonValue::str(msg)),
                        ])]),
                    ),
                    ("isError", JsonValue::Bool(true)),
                ]),
            ),
        }
    }

    /// Serves MCP JSON-RPC 2.0 over arbitrary `BufRead`/`Write` streams.
    /// Supports both newline-delimited JSON and `Content-Length` framed input.
    pub fn run_io<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(len) = parse_content_length(trimmed) {
                // Consume remaining headers until blank separator line, then read exact payload.
                loop {
                    line.clear();
                    let hn = reader.read_line(&mut line)?;
                    if hn == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                if len > 8 * 1024 * 1024 {
                    let err = error_response(JsonValue::Null, -32600, "Payload exceeds 8 MiB limit");
                    writeln!(writer, "{err}")?;
                    writer.flush()?;
                    continue;
                }
                let mut buf = vec![0u8; len];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }
                let body = String::from_utf8_lossy(&buf);
                if let Some(resp) = self.handle_message(&body) {
                    write!(writer, "Content-Length: {}\r\n\r\n{}", resp.len(), resp)?;
                    writer.flush()?;
                }
            } else if let Some(resp) = self.handle_message(trimmed) {
                writeln!(writer, "{resp}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

fn parse_content_length(header_line: &str) -> Option<usize> {
    let (k, v) = header_line.split_once(':')?;
    if k.trim().eq_ignore_ascii_case("content-length") {
        v.trim().parse::<usize>().ok()
    } else {
        None
    }
}

fn ok_response(id: JsonValue, result: JsonValue) -> String {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", id),
        ("result", result),
    ])
    .to_json_string()
}

fn error_response(id: JsonValue, code: i64, message: &str) -> String {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", id),
        (
            "error",
            JsonValue::obj(vec![
                ("code", JsonValue::int(code)),
                ("message", JsonValue::str(message)),
            ]),
        ),
    ])
    .to_json_string()
}

/// Entry point invoked by `uranium-238 --mcp`.
pub fn run_stdio_server() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = McpServer::new();
    let writer = BufWriter::new(stdout.lock());
    match server.run_io(stdin.lock(), writer) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("Uranium-238 MCP I/O error: {err}");
            1
        }
    }
}
