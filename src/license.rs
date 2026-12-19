use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use colored::Colorize;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use crate::cli::print_banner;

const DEFAULT_API_URL: &str = "https://figmcp.xyz";
const CACHE_TTL_SECS: u64 = 60 * 60;
const OFFLINE_GRACE_SECS: u64 = 72 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseFile {
    pub license_key: String,
    pub plan: String,
    pub expires_at: Option<String>,
    pub last_verified_secs: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyResponse {
    valid: bool,
    plan: Option<String>,
    expires_at: Option<String>,
    reason: Option<String>,
    upgrade_url: Option<String>,
}

enum VerifyError {
    Transient(String),
    Rejected(String),
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn api_base_url() -> String {
    std::env::var("FIGMA_MCP_API_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_API_URL.to_string())
        .trim_end_matches('/')
        .to_string()
}

pub fn config_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    home.join(".figmalocalmcp")
}

fn license_file_path() -> PathBuf {
    config_dir().join("license.json")
}

fn load_license_file() -> Option<LicenseFile> {
    let path = license_file_path();
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_license_file(file: &LicenseFile) -> Result<(), String> {
    let path = license_file_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(file)
        .map_err(|e| format!("Failed to serialize license: {e}"))?;
    std::fs::write(&path, body)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

async fn verify_with_server(
    api_url: &str,
    license_key: &str,
) -> Result<VerifyResponse, VerifyError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| VerifyError::Transient(format!("HTTP client error: {e}")))?;

    let url = format!("{api_url}/api/license/verify");
    let resp = client
        .post(&url)
        .json(&json!({ "licenseKey": license_key }))
        .send()
        .await
        .map_err(|e| VerifyError::Transient(format!("Network error: {e}")))?;

    let status = resp.status();
    if status.is_server_error() {
        return Err(VerifyError::Transient(format!("Server returned {status}")));
    }

    let parsed = resp
        .json::<VerifyResponse>()
        .await
        .map_err(|e| VerifyError::Transient(format!("Invalid server response: {e}")))?;

    if !parsed.valid {
        let reason = parsed
            .reason
            .clone()
            .unwrap_or_else(|| "invalid_or_expired".to_string());
        let upgrade = parsed
            .upgrade_url
            .clone()
            .unwrap_or_else(|| format!("{api_url}/dashboard"));
        return Err(VerifyError::Rejected(format!(
            "License inactive ({reason}). Upgrade or manage your plan at {upgrade}"
        )));
    }

    Ok(parsed)
}

pub async fn ensure_valid_license_with_refresh(
    api_url: &str,
    force_refresh: bool,
) -> Result<LicenseFile, String> {
    let Some(mut cached) = load_license_file() else {
        return Err(format!(
            "Not authenticated. Run `figmcp.exe login` (or sign up at {api_url}) to start your 7-day free trial."
        ));
    };

    let now = now_secs();
    if !force_refresh && now.saturating_sub(cached.last_verified_secs) < CACHE_TTL_SECS {
        return Ok(cached);
    }

    match verify_with_server(api_url, &cached.license_key).await {
        Ok(res) => {
            cached.plan = res.plan.unwrap_or(cached.plan);
            cached.expires_at = res.expires_at;
            cached.last_verified_secs = now;
            let _ = save_license_file(&cached);
            Ok(cached)
        }
        Err(VerifyError::Rejected(msg)) => Err(msg),
        Err(VerifyError::Transient(err)) => {
            if now.saturating_sub(cached.last_verified_secs) < OFFLINE_GRACE_SECS {
                Ok(cached)
            } else {
                Err(format!(
                    "Unable to verify license ({err}). Connect to the internet and run `figmcp.exe status`."
                ))
            }
        }
    }
}

pub async fn ensure_valid_license(api_url: &str) -> Result<LicenseFile, String> {
    ensure_valid_license_with_refresh(api_url, false).await
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

pub async fn cmd_auth(api_url: &str, key: &str) {
    let key = key.trim();
    if !key.starts_with("flm_") {
        eprintln!(
            "  {} Invalid key format (expected flm_...).",
            "✖".bright_red()
        );
        return;
    }

    match verify_with_server(api_url, key).await {
        Ok(res) => {
            let plan = res.plan.unwrap_or_else(|| "trial".to_string());
            let file = LicenseFile {
                license_key: key.to_string(),
                plan: plan.clone(),
                expires_at: res.expires_at,
                last_verified_secs: now_secs(),
            };
            match save_license_file(&file) {
                Ok(()) => println!(
                    "\n  {} Authenticated! Plan: {}\n",
                    "●".bright_green(),
                    plan.bright_cyan().bold()
                ),
                Err(err) => eprintln!("  {} {err}", "✖".bright_red()),
            }
        }
        Err(VerifyError::Rejected(msg)) | Err(VerifyError::Transient(msg)) => {
            eprintln!("\n  {} {msg}\n", "✖".bright_red());
        }
    }
}

pub async fn cmd_login(api_url: &str) {
    let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
        eprintln!("  {} Failed to bind local callback listener.", "✖".bright_red());
        return;
    };
    let Ok(local_addr) = listener.local_addr() else {
        return;
    };
    let port = local_addr.port();
    let login_url = format!("{api_url}/cli-auth?port={port}");

    print_banner(3055);
    println!(
        "  {} Opening browser to authenticate...",
        "→".bright_cyan()
    );
    println!("  {}\n", login_url.bright_black());
    open_browser(&login_url);

    let result = timeout(Duration::from_secs(180), async {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            let mut buf = [0u8; 4096];
            let Ok(n) = stream.read(&mut buf).await else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if let Some(path) = first_line.split_whitespace().nth(1) {
                if let Some(query) = path.split('?').nth(1) {
                    let mut found_key: Option<String> = None;
                    let mut found_plan: Option<String> = None;
                    for pair in query.split('&') {
                        if let Some(val) = pair.strip_prefix("key=") {
                            found_key = Some(val.replace("%20", " "));
                        } else if let Some(val) = pair.strip_prefix("plan=") {
                            found_plan = Some(val.to_string());
                        }
                    }
                    if let Some(key) = found_key {
                        let html = "<!doctype html><html><body style='font-family:system-ui;padding:40px;text-align:center'><h2>Authorized!</h2><p>You can close this tab and return to FigMCP.</p></body></html>";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            html.len(),
                            html
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.flush().await;
                        let _ = stream.shutdown().await;
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        return Some((key, found_plan));
                    }
                }
            }
            let _ = stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n")
                .await;
        }
    })
    .await;

    match result {
        Ok(Some((key, Some(plan)))) if key.starts_with("flm_") => {
            let file = LicenseFile {
                license_key: key,
                plan: plan.clone(),
                expires_at: None,
                last_verified_secs: now_secs(),
            };
            match save_license_file(&file) {
                Ok(()) => println!(
                    "\n  {} Authenticated! Plan: {}\n",
                    "●".bright_green(),
                    plan.bright_cyan().bold()
                ),
                Err(err) => eprintln!("  {} {err}", "✖".bright_red()),
            }
        }
        Ok(Some((key, _))) => cmd_auth(api_url, &key).await,
        _ => eprintln!(
            "  {} Login timed out. You can also run `figmcp.exe auth <KEY>`.\n",
            "✖".bright_red()
        ),
    }
}

pub fn cmd_logout() {
    let path = license_file_path();
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    println!("\n  {} Logged out. Local license removed.\n", "●".bright_yellow());
}
