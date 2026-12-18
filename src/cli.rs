use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::Router;
use colored::Colorize;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::{
    bridge::{check_existing_bridge, BridgeState},
    license::{cmd_auth, cmd_login, cmd_logout, ensure_valid_license_with_refresh},
};

const PLUGIN_MANIFEST: &str = include_str!("../plugin/manifest.json");
const PLUGIN_CODE_JS: &str = include_str!("../plugin/code.js");
const PLUGIN_UI_HTML: &str = include_str!("../plugin/ui.html");

pub fn enable_colors() {
    #[cfg(windows)]
    {
        let _ = colored::control::set_virtual_terminal(true);
    }
}

pub fn print_banner(port: u16) {
    let line = "──────────────────────────────────────────────────".bright_black();
    println!();
    println!(
        "  {} {} {}",
        "⚡".bright_yellow(),
        "Figma Local MCP".bold().bright_white(),
        "v0.1.0".bright_cyan()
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

pub fn print_mcp_config() {
    let exe_path = std::env::current_exe()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .unwrap_or_else(|_| "C:/path/to/figmalocalmcp.exe".to_string());

    println!();
    println!("  {}", "MCP Client Config:".bold().bright_white());
    println!("  {}", "{".bright_black());
    println!("    {}", "\"mcpServers\": {".bright_black());
    println!("      {}", "\"figma-local-mcp\": {".bright_black());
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

pub fn print_help(port: u16) {
    print_banner(port);
    println!();
    println!("  {}", "Usage:".bold().bright_white());
    println!(
        "    {}              {}",
        "figmalocalmcp".bright_cyan(),
        "Run interactive CLI (or stdio when piped)".bright_black()
    );
    println!(
        "    {}        {}",
        "figmalocalmcp login".bright_cyan(),
        "Authenticate in browser (starts 7-day trial)".bright_black()
    );
    println!(
        "    {}   {}",
        "figmalocalmcp auth <KEY>".bright_cyan(),
        "Save a license key directly".bright_black()
    );
    println!(
        "    {}       {}",
        "figmalocalmcp logout".bright_cyan(),
        "Remove saved license".bright_black()
    );
    println!(
        "    {}       {}",
        "figmalocalmcp status".bright_cyan(),
        "Check if the bridge is running on localhost".bright_black()
    );
    println!(
        "    {}      {}",
        "figmalocalmcp extract".bright_cyan(),
        "Extract Figma plugin files next to the .exe".bright_black()
    );
    println!(
        "    {}      {}",
        "figmalocalmcp --stdio".bright_cyan(),
        "Force MCP stdio mode".bright_black()
    );
    println!(
        "    {}    {}",
        "figmalocalmcp --version".bright_cyan(),
        "Show version".bright_black()
    );
    println!();
}

fn extract_plugin() -> Result<String, String> {
    let base_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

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

pub fn print_plugin_path() {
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

pub async fn run_interactive(port: u16, api_url: &str, state: Arc<BridgeState>, app: Router) {
    print_banner(port);
    print_plugin_path();

    if let Err(err) = ensure_valid_license_with_refresh(api_url, true).await {
        println!(
            "  {}  {} {}",
            "License    ".bright_black(),
            "○ Not active".bright_yellow().bold(),
            format!("— {err}").bright_black()
        );
        println!(
            "\n  {} Press {} to login in browser (or {} to skip)...",
            "→".bright_cyan(),
            "Enter".bright_white().bold(),
            "Ctrl+C".bright_black()
        );
        let mut input = String::new();
        if BufReader::new(tokio::io::stdin()).read_line(&mut input).await.is_ok() {
            cmd_login(api_url).await;
        }
    }

    match ensure_valid_license_with_refresh(api_url, false).await {
        Ok(lic) => {
            println!(
                "  {}  {} {}",
                "License    ".bright_black(),
                "● Active".bright_green().bold(),
                format!("({})", lic.plan).bright_black()
            );
        }
        Err(err) => {
            println!(
                "  {}  {} {}",
                "License    ".bright_black(),
                "○ Not active".bright_yellow().bold(),
                format!("— {err}").bright_black()
            );
        }
    }

    if check_existing_bridge(port).await {
        println!(
            "  {}  {} {}",
            "Status     ".bright_black(),
            "● Active".bright_green().bold(),
            "(bridge already running)".bright_black()
        );
        print_mcp_config();
        println!("  {}", "Press Enter to exit...".bright_black());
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
                "  {} Commands: {} | {} | {} | {} | {}",
                "Cmds:".bright_black(),
                "login".bright_cyan(),
                "auth <KEY>".bright_cyan(),
                "logout".bright_cyan(),
                "status".bright_cyan(),
                "exit".bright_cyan()
            );
            println!(
                "  {} Press {} to stop.\n",
                "    ".bright_black(),
                "Ctrl+C".bright_white().bold()
            );

            tokio::spawn(async move {
                if let Err(err) = axum::serve(listener, app).await {
                    eprintln!("  {} HTTP bridge error: {err}", "✖".bright_red());
                }
            });

            let mut stdin_lines = BufReader::new(tokio::io::stdin()).lines();
            let mut was_connected = false;
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("\n  {} Shutting down...", "👋".bright_yellow());
                        break;
                    }
                    line = stdin_lines.next_line() => {
                        match line {
                            Ok(Some(raw)) => {
                                let trimmed = raw.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let mut parts = trimmed.splitn(2, char::is_whitespace);
                                let cmd = parts.next().unwrap_or("");
                                let arg = parts.next().unwrap_or("").trim();
                                match cmd {
                                    "login" => cmd_login(api_url).await,
                                    "auth" if !arg.is_empty() => cmd_auth(api_url, arg).await,
                                    "auth" => println!("  Usage: auth <LICENSE_KEY>"),
                                    "logout" => cmd_logout(),
                                    "status" => {
                                        let connected = state.is_connected().await;
                                        println!(
                                            "  {} Bridge: {}",
                                            "●".bright_cyan(),
                                            if connected { "Connected".bright_green() } else { "Waiting for plugin".bright_yellow() }
                                        );
                                    }
                                    "exit" | "quit" => break,
                                    _ => println!("  Unknown command. Try: login, auth <KEY>, logout, status, exit"),
                                }
                            }
                            _ => break,
                        }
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
