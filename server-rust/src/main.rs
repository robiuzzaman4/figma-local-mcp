use std::{
    collections::{HashMap, VecDeque},
    io::IsTerminal,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use colored::Colorize;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{oneshot, Mutex, Notify},
    time::timeout,
};
use uuid::Uuid;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const LONG_POLL_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECTED_TTL_MS: u128 = 35_000;

const PLUGIN_MANIFEST: &str = include_str!("../../plugin/manifest.json");
const PLUGIN_CODE_JS: &str = include_str!("../../plugin/code.js");
const PLUGIN_UI_HTML: &str = include_str!("../../plugin/ui.html");

#[derive(Debug, Clone, Serialize)]
struct BridgeCommand {
    id: String,
    command: String,
    params: Value,
}

#[derive(Debug, Deserialize)]
struct PluginResult {
    id: Option<String>,
    ok: Option<bool>,
    result: Option<Value>,
    error: Option<String>,
}

struct BridgeState {
    port: u16,
    queue: Mutex<VecDeque<BridgeCommand>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    last_seen_ms: Mutex<u128>,
    active_pollers: Mutex<usize>,
    poll_notify: Notify,
}

impl BridgeState {
    fn new(port: u16) -> Self {
        Self {
            port,
            queue: Mutex::new(VecDeque::new()),
            pending: Mutex::new(HashMap::new()),
            last_seen_ms: Mutex::new(0),
            active_pollers: Mutex::new(0),
            poll_notify: Notify::new(),
        }
    }

    async fn touch(&self) {
        let mut last = self.last_seen_ms.lock().await;
        *last = now_ms();
    }

    async fn is_connected(&self) -> bool {
        let pollers = *self.active_pollers.lock().await;
        if pollers > 0 {
            return true;
        }
        let last = *self.last_seen_ms.lock().await;
        last > 0 && now_ms().saturating_sub(last) < CONNECTED_TTL_MS
    }

    async fn call_figma(&self, command: &str, params: Value) -> Result<Value, String> {
        if !self.is_connected().await {
            return Err(
                "Figma Desktop plugin is not connected. Open Figma Desktop and run Plugins > Development > Figma Local MCP."
                    .to_string(),
            );
        }

        let id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();

        {
            let mut pending = self.pending.lock().await;
            pending.insert(id.clone(), tx);
        }

        {
            let mut queue = self.queue.lock().await;
            queue.push_back(BridgeCommand {
                id: id.clone(),
                command: command.to_string(),
                params,
            });
        }
        self.poll_notify.notify_one();

        match timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("Figma plugin response channel closed".to_string()),
            Err(_) => {
                let mut pending = self.pending.lock().await;
                pending.remove(&id);
                Err(format!(
                    "Figma plugin request timed out after {}ms ({})",
                    REQUEST_TIMEOUT.as_millis(),
                    command
                ))
            }
        }
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn cors_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Content-Type"),
    );
    headers
}

fn json_with_cors(status: StatusCode, body: Value) -> Response {
    (status, cors_headers(), Json(body)).into_response()
}

async fn handle_health(State(state): State<Arc<BridgeState>>) -> Response {
    state.touch().await;
    json_with_cors(StatusCode::OK, json!({ "ok": true, "runtime": "rust" }))
}

struct PollerGuard(Arc<BridgeState>);

impl Drop for PollerGuard {
    fn drop(&mut self) {
        let state = Arc::clone(&self.0);
        tokio::spawn(async move {
            let mut count = state.active_pollers.lock().await;
            *count = count.saturating_sub(1);
        });
    }
}

async fn handle_poll(State(state): State<Arc<BridgeState>>) -> Response {
    state.touch().await;

    if let Some(cmd) = state.queue.lock().await.pop_front() {
        return json_with_cors(StatusCode::OK, json!({ "command": cmd }));
    }

    {
        let mut count = state.active_pollers.lock().await;
        *count += 1;
    }
    let _guard = PollerGuard(Arc::clone(&state));

    let deadline = tokio::time::Instant::now() + LONG_POLL_TIMEOUT;
    loop {
        if let Some(cmd) = state.queue.lock().await.pop_front() {
            state.touch().await;
            return json_with_cors(StatusCode::OK, json!({ "command": cmd }));
        }

        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            state.touch().await;
            return json_with_cors(StatusCode::OK, json!({ "idle": true }));
        }

        if timeout(remaining, state.poll_notify.notified()).await.is_err() {
            state.touch().await;
            return json_with_cors(StatusCode::OK, json!({ "idle": true }));
        }
    }
}

async fn handle_result(
    State(state): State<Arc<BridgeState>>,
    Json(payload): Json<PluginResult>,
) -> Response {
    state.touch().await;

    if let Some(id) = payload.id {
        let tx = state.pending.lock().await.remove(&id);
        if let Some(tx) = tx {
            let outcome = if payload.ok.unwrap_or(false) {
                Ok(payload.result.unwrap_or(Value::Null))
            } else {
                Err(payload
                    .error
                    .unwrap_or_else(|| "Unknown Figma plugin error".to_string()))
            };
            let _ = tx.send(outcome);
        }
    }

    json_with_cors(StatusCode::OK, json!({ "received": true }))
}

async fn handle_disconnect(State(state): State<Arc<BridgeState>>) -> Response {
    *state.last_seen_ms.lock().await = 0;
    *state.active_pollers.lock().await = 0;
    state.queue.lock().await.clear();
    json_with_cors(StatusCode::OK, json!({ "disconnected": true }))
}

async fn handle_fallback(method: Method) -> Response {
    if method == Method::OPTIONS {
        return (StatusCode::NO_CONTENT, cors_headers()).into_response();
    }
    json_with_cors(StatusCode::NOT_FOUND, json!({ "error": "Not found" }))
}

fn tools_list_value() -> Value {
    json!({
        "tools": [
            {
                "name": "ping_figma",
                "description": "Check whether the Figma Desktop local bridge plugin is currently connected.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "get_selection",
                "description": "Read the currently selected node(s) in Figma Desktop, including layout, spacing, fills, strokes, effects, typography, and bound variables.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "depth": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 12,
                            "description": "Maximum child tree depth to serialize (default 6)."
                        }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "get_node",
                "description": "Read a specific Figma node by ID on the current document, including layout, spacing, colors, typography, and children.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "nodeId": {
                            "type": "string",
                            "minLength": 1,
                            "description": "Figma node ID, e.g. \"49:1260\"."
                        },
                        "depth": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 12,
                            "description": "Maximum child tree depth to serialize (default 6)."
                        }
                    },
                    "required": ["nodeId"],
                    "additionalProperties": false
                }
            },
            {
                "name": "export_node",
                "description": "Export a Figma node as SVG or PNG. Optionally saves directly to outputPath on disk.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "nodeId": {
                            "type": "string",
                            "minLength": 1,
                            "description": "Figma node ID to export, e.g. \"650:14144\"."
                        },
                        "format": {
                            "type": "string",
                            "enum": ["SVG", "PNG"],
                            "default": "SVG",
                            "description": "Export format: SVG or PNG."
                        },
                        "scale": {
                            "type": "number",
                            "minimum": 1,
                            "maximum": 4,
                            "description": "PNG export scale (1 to 4, default 2). Ignored for SVG."
                        },
                        "outputPath": {
                            "type": "string",
                            "description": "Optional absolute file path to save the exported SVG/PNG."
                        }
                    },
                    "required": ["nodeId"],
                    "additionalProperties": false
                }
            },
            {
                "name": "get_variables_and_styles",
                "description": "Read all local Figma variables (colors, numbers, strings) and local text/effect styles in the open file.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        ]
    })
}

async fn handle_tool_call(state: &BridgeState, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "ping_figma" => {
            let connected = state.is_connected().await;
            let payload = json!({
                "connected": connected,
                "bridgeUrl": format!("http://localhost:{}", state.port),
                "runtime": "rust",
            });
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
                }]
            }))
        }
        "get_selection" => {
            let depth = args.get("depth").and_then(|v| v.as_i64()).unwrap_or(6);
            let result = state
                .call_figma("get_selection", json!({ "depth": depth }))
                .await?;
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&result).unwrap_or_default()
                }]
            }))
        }
        "get_node" => {
            let node_id = args
                .get("nodeId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Missing required parameter: nodeId".to_string())?;
            let depth = args.get("depth").and_then(|v| v.as_i64()).unwrap_or(6);
            let result = state
                .call_figma("get_node", json!({ "nodeId": node_id, "depth": depth }))
                .await?;
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&result).unwrap_or_default()
                }]
            }))
        }
        "export_node" => {
            let node_id = args
                .get("nodeId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Missing required parameter: nodeId".to_string())?;
            let format = args
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("SVG");
            let scale = args.get("scale").and_then(|v| v.as_f64()).unwrap_or(2.0);
            let output_path = args.get("outputPath").and_then(|v| v.as_str());

            let result = state
                .call_figma(
                    "export_node",
                    json!({ "nodeId": node_id, "format": format, "scale": scale }),
                )
                .await?;

            let res_format = result
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or(format);

            if let Some(out) = output_path {
                if let Some(parent) = Path::new(out).parent() {
                    if !parent.as_os_str().is_empty() {
                        tokio::fs::create_dir_all(parent)
                            .await
                            .map_err(|e| format!("Failed to create output directory: {e}"))?;
                    }
                }
                if res_format == "SVG" {
                    if let Some(svg) = result.get("svg").and_then(|v| v.as_str()) {
                        tokio::fs::write(out, svg.as_bytes())
                            .await
                            .map_err(|e| format!("Failed to write SVG file: {e}"))?;
                    }
                } else if let Some(b64) = result.get("base64").and_then(|v| v.as_str()) {
                    let bytes = BASE64
                        .decode(b64)
                        .map_err(|e| format!("Failed to decode PNG base64: {e}"))?;
                    tokio::fs::write(out, bytes)
                        .await
                        .map_err(|e| format!("Failed to write PNG file: {e}"))?;
                }

                let saved = json!({
                    "saved": true,
                    "outputPath": out,
                    "nodeId": result.get("nodeId").cloned().unwrap_or(Value::Null),
                    "name": result.get("name").cloned().unwrap_or(Value::Null),
                    "format": res_format,
                });
                return Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&saved).unwrap_or_default()
                    }]
                }));
            }

            if res_format == "SVG" {
                let svg = result.get("svg").and_then(|v| v.as_str()).unwrap_or("");
                return Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": svg
                    }]
                }));
            }

            let b64 = result.get("base64").and_then(|v| v.as_str()).unwrap_or("");
            Ok(json!({
                "content": [{
                    "type": "image",
                    "data": b64,
                    "mimeType": "image/png"
                }]
            }))
        }
        "get_variables_and_styles" => {
            let result = state.call_figma("get_variables_and_styles", json!({})).await?;
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": serde_json::to_string_pretty(&result).unwrap_or_default()
                }]
            }))
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

async fn handle_rpc_request(state: &BridgeState, req: Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str())?;
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (no id) do not receive a JSON-RPC response.
    let id = id?;

    let response = match method {
        "initialize" => {
            let protocol_version = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2024-11-05");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": protocol_version,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "figma-local",
                        "version": "0.1.0"
                    }
                }
            })
        }
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": tools_list_value()
        }),
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match handle_tool_call(state, tool_name, &tool_args).await {
                Ok(result) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result
                }),
                Err(msg) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": msg }],
                        "isError": true
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
            }
        }),
    };

    Some(response)
}

fn enable_colors() {
    #[cfg(windows)]
    {
        let _ = colored::control::set_virtual_terminal(true);
    }
}

fn print_banner(port: u16) {
    let line = "──────────────────────────────────────────────────".bright_black();
    println!();
    println!(
        "  {} {} {}",
        "⚡".bright_yellow(),
        "Figma Local MCP".bold().bright_white(),
        "v0.1.0 · rust".bright_cyan()
    );
    println!(
        "  {}",
        "Local bridge for Figma Desktop · by @robiuzzaman4".bright_black()
    );
    println!("  {line}");
    println!(
        "  {}  {}",
        "Bridge URL ".bright_black(),
        format!("http://localhost:{port}").bright_cyan().bold()
    );
}

fn print_mcp_config() {
    let exe_path = std::env::current_exe()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .unwrap_or_else(|_| "C:/path/to/figma-local-mcp.exe".to_string());

    println!();
    println!("  {}", "MCP Client Config:".bold().bright_white());
    println!("  {}", "{".bright_black());
    println!("    {}", "\"mcpServers\": {".bright_black());
    println!("      {}", "\"figma-local\": {".bright_black());
    println!(
        "        {}: {}",
        "\"command\"".bright_blue(),
        format!("\"{exe_path}\"").bright_green()
    );
    println!("      {}", "}".bright_black());
    println!("    {}", "}".bright_black());
    println!("  {}", "}".bright_black());
    println!();
}

fn print_help(port: u16) {
    print_banner(port);
    println!();
    println!("  {}", "Usage:".bold().bright_white());
    println!(
        "    {}            {}",
        "figma-local-mcp".bright_cyan(),
        "Run interactive CLI (or stdio when piped)".bright_black()
    );
    println!(
        "    {}     {}",
        "figma-local-mcp status".bright_cyan(),
        "Check if the bridge is running on localhost".bright_black()
    );
    println!(
        "    {}    {}",
        "figma-local-mcp extract".bright_cyan(),
        "Extract Figma plugin files next to the .exe".bright_black()
    );
    println!(
        "    {}    {}",
        "figma-local-mcp --stdio".bright_cyan(),
        "Force MCP stdio mode".bright_black()
    );
    println!(
        "    {}  {}",
        "figma-local-mcp --version".bright_cyan(),
        "Show version".bright_black()
    );
    println!();
    println!("  {}", "Tools:".bold().bright_white());
    for (name, desc) in [
        ("ping_figma", "Check Figma Desktop plugin connection"),
        ("get_selection", "Read selected node(s) in Figma"),
        ("get_node", "Read a specific node by ID"),
        ("export_node", "Export a node as SVG or PNG"),
        ("get_variables_and_styles", "Read local variables & styles"),
    ] {
        println!("    {}  {}", format!("{name:<26}").bright_green(), desc.bright_black());
    }
    println!();
}

async fn check_existing_bridge(port: u16) -> Option<String> {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = timeout(Duration::from_millis(600), tokio::net::TcpStream::connect(&addr))
        .await
        .ok()?
        .ok()?;

    let req = format!("GET /health HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.ok()?;

    let mut buf = Vec::new();
    let _ = timeout(Duration::from_millis(600), stream.read_to_end(&mut buf)).await;
    let text = String::from_utf8_lossy(&buf);
    let body = text.split("\r\n\r\n").nth(1)?;
    let parsed: Value = serde_json::from_str(body.trim()).ok()?;
    let runtime = parsed
        .get("runtime")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    Some(runtime.to_string())
}

fn extract_plugin() -> Result<String, String> {
    let base_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    let plugin_dir = base_dir.join("plugin");
    std::fs::create_dir_all(&plugin_dir)
        .map_err(|e| format!("Failed to create {}: {e}", plugin_dir.display()))?;

    std::fs::write(plugin_dir.join("manifest.json"), PLUGIN_MANIFEST)
        .map_err(|e| format!("Failed to write manifest.json: {e}"))?;
    std::fs::write(plugin_dir.join("code.js"), PLUGIN_CODE_JS)
        .map_err(|e| format!("Failed to write code.js: {e}"))?;
    std::fs::write(plugin_dir.join("ui.html"), PLUGIN_UI_HTML)
        .map_err(|e| format!("Failed to write ui.html: {e}"))?;

    let manifest_path = plugin_dir.join("manifest.json");
    Ok(manifest_path.display().to_string().replace('\\', "/"))
}

fn print_plugin_path() {
    match extract_plugin() {
        Ok(manifest_path) => {
            println!(
                "  {}  {}",
                "Plugin     ".bright_black(),
                manifest_path.bright_magenta()
            );
        }
        Err(err) => {
            println!(
                "  {}  {}",
                "Plugin     ".bright_black(),
                err.bright_red()
            );
        }
    }
}

async fn run_interactive(port: u16, state: Arc<BridgeState>, app: Router) {
    print_banner(port);
    print_plugin_path();

    if let Some(runtime) = check_existing_bridge(port).await {
        println!(
            "  {}  {} {}",
            "Status     ".bright_black(),
            "● Active".bright_green().bold(),
            format!("(already running: {runtime})").bright_black()
        );
        print_mcp_config();
        println!(
            "  {}",
            "Press Enter to exit...".bright_black()
        );
        let mut line = String::new();
        let _ = BufReader::new(tokio::io::stdin()).read_line(&mut line).await;
        return;
    }

    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            println!(
                "  {}  {}",
                "Status     ".bright_black(),
                "● Listening (standalone preview)".bright_green().bold()
            );
            print_mcp_config();
            println!(
                "  {} Open Figma Desktop → Plugins > Development > Figma Local MCP",
                "Tip:".bright_yellow().bold()
            );
            println!(
                "  {} Press {} to stop.\n",
                "   ".bright_black(),
                "Ctrl+C".bright_white().bold()
            );

            tokio::spawn(async move {
                if let Err(err) = axum::serve(listener, app).await {
                    eprintln!("  {} HTTP bridge error: {err}", "✖".bright_red());
                }
            });

            let mut was_connected = false;
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("\n  {} Shutting down...", "👋".bright_yellow());
                        break;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {
                        let connected = state.is_connected().await;
                        if connected != was_connected {
                            was_connected = connected;
                            if connected {
                                println!(
                                    "  {} {}",
                                    "●".bright_green(),
                                    "Figma Desktop plugin connected".bright_green().bold()
                                );
                            } else {
                                println!(
                                    "  {} {}",
                                    "○".bright_yellow(),
                                    "Waiting for Figma Desktop plugin...".bright_yellow()
                                );
                            }
                        }
                    }
                }
            }
        }
        Err(err) => {
            println!(
                "  {}  {} {}",
                "Status     ".bright_black(),
                "✖ Port busy".bright_red().bold(),
                format!("({err})").bright_black()
            );
            print_mcp_config();
            println!("  {}", "Press Enter to exit...".bright_black());
            let mut line = String::new();
            let _ = BufReader::new(tokio::io::stdin()).read_line(&mut line).await;
        }
    }
}

#[tokio::main]
async fn main() {
    enable_colors();

    let port: u16 = std::env::var("FIGMA_BRIDGE_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3055);

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-v") {
        println!("figma-local-mcp 0.1.0 (rust)");
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help(port);
        return;
    }
    if args.iter().any(|a| a == "extract") {
        print_banner(port);
        print_plugin_path();
        println!();
        return;
    }
    if args.iter().any(|a| a == "status") {
        print_banner(port);
        match check_existing_bridge(port).await {
            Some(runtime) => println!(
                "  {}  {} {}\n",
                "Status     ".bright_black(),
                "● Online".bright_green().bold(),
                format!("(runtime: {runtime})").bright_black()
            ),
            None => println!(
                "  {}  {}\n",
                "Status     ".bright_black(),
                "○ Offline".bright_red().bold()
            ),
        }
        return;
    }

    let force_stdio = args.iter().any(|a| a == "--stdio");
    let state = Arc::new(BridgeState::new(port));

    let app = Router::new()
        .route("/health", get(handle_health))
        .route("/poll", get(handle_poll))
        .route("/result", post(handle_result))
        .route("/disconnect", post(handle_disconnect))
        .fallback(handle_fallback)
        .with_state(Arc::clone(&state));

    if !force_stdio && std::io::stdin().is_terminal() {
        run_interactive(port, state, app).await;
        return;
    }

    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            eprintln!("[figma-local-mcp] HTTP bridge listening on http://localhost:{port}");
            tokio::spawn(async move {
                if let Err(err) = axum::serve(listener, app).await {
                    eprintln!("[figma-local-mcp] HTTP bridge error: {err}");
                }
            });
        }
        Err(err) => {
            eprintln!("[figma-local-mcp] Failed to bind http://{addr}: {err}");
        }
    }

    eprintln!("[figma-local-mcp] MCP server running on stdio");

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut stdout = tokio::io::stdout();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if let Some(resp) = handle_rpc_request(&state, req).await {
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                if stdout.write_all(out.as_bytes()).await.is_err() {
                    break;
                }
                let _ = stdout.flush().await;
            }
        }
    }

    eprintln!("[figma-local-mcp] Shutting down (stdin closed)...");
}
