mod bridge;
mod cli;
mod license;
mod mcp;

use std::{io::IsTerminal, sync::Arc};

use colored::Colorize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[tokio::main]
async fn main() {
    cli::enable_colors();

    let port: u16 = std::env::var("FIGMA_BRIDGE_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3055);
    let api_url = license::api_base_url();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-v") {
        println!("figmalocalmcp 0.1.0");
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        cli::print_help(port);
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("login") {
        license::cmd_login(&api_url).await;
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("auth") {
        if let Some(key) = args.get(1) {
            license::cmd_auth(&api_url, key).await;
        } else {
            eprintln!("Usage: figmalocalmcp auth <LICENSE_KEY>");
        }
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("logout") {
        license::cmd_logout();
        return;
    }
    if args.iter().any(|a| a == "extract") {
        cli::print_banner(port);
        cli::print_plugin_path();
        println!();
        return;
    }
    if args.iter().any(|a| a == "status") {
        cli::print_banner(port);
        if bridge::check_existing_bridge(port).await {
            println!(
                "  {}  {}\n",
                "Status     ".bright_black(),
                "● Online".bright_green().bold()
            );
        } else {
            println!(
                "  {}  {}\n",
                "Status     ".bright_black(),
                "○ Offline".bright_red().bold()
            );
        }
        return;
    }

    let force_stdio = args.iter().any(|a| a == "--stdio");
    let state = Arc::new(bridge::BridgeState::new(port));
    let app = bridge::router(Arc::clone(&state));

    if !force_stdio && std::io::stdin().is_terminal() {
        cli::run_interactive(port, &api_url, state, app).await;
        return;
    }

    let addr = format!("127.0.0.1:{port}");
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            eprintln!("[figmalocalmcp] HTTP bridge listening on http://localhost:{port}");
            tokio::spawn(async move {
                if let Err(err) = axum::serve(listener, app).await {
                    eprintln!("[figmalocalmcp] HTTP bridge error: {err}");
                }
            });
        }
        Err(err) => {
            eprintln!("[figmalocalmcp] Failed to bind http://{addr}: {err}");
        }
    }

    eprintln!("[figmalocalmcp] MCP server running on stdio");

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

        if let Some(resp) = mcp::handle_rpc_request(&state, &api_url, req).await {
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                if stdout.write_all(out.as_bytes()).await.is_err() {
                    break;
                }
                let _ = stdout.flush().await;
            }
        }
    }

    eprintln!("[figmalocalmcp] Shutting down (stdin closed)...");
}
