use std::path::Path;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};

use crate::{bridge::BridgeState, license::ensure_valid_license};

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

async fn handle_tool_call(
    state: &BridgeState,
    api_url: &str,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    ensure_valid_license(api_url).await?;

    match name {
        "ping_figma" => {
            let connected = state.is_connected().await;
            let payload = json!({
                "connected": connected,
                "bridgeUrl": format!("http://localhost:{}", state.port),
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

pub async fn handle_rpc_request(state: &BridgeState, api_url: &str, req: Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str())?;
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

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
                        "name": "figmalocalmcp",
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
            match handle_tool_call(state, api_url, tool_name, &tool_args).await {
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
