//! Port of lib/agents/detect-providers.ts: find each agent CLI on the PATH and
//! check whether it is logged in.

use crate::cli_path::{home_dir, run_probe, which_binary};
use crate::provider_types::{provider_meta, AgentProvider, PROVIDER_IDS};
use std::path::{Path, PathBuf};
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

async fn probe(bin: &str, args: &[&str]) -> Result<(String, String), ()> {
    match run_probe(bin, args, None, PROBE_TIMEOUT).await {
        Some(o) if o.ok => Ok((o.stdout, o.stderr)),
        _ => Err(()),
    }
}

fn exists(p: &Path) -> bool {
    p.exists()
}

fn home() -> PathBuf {
    PathBuf::from(home_dir())
}

/// `checkClaudeAuth`: `claude auth status` → `{ loggedIn }`.
async fn check_claude(bin: &str) -> Result<&'static str, ()> {
    let (stdout, _) = probe(bin, &["auth", "status"]).await?;
    let v: serde_json::Value = serde_json::from_str(&stdout).map_err(|_| ())?;
    Ok(if v["loggedIn"] == serde_json::Value::Bool(true) { "installed" } else { "auth-required" })
}

/// `checkCodexAuth`: codex writes login status to stderr.
async fn check_codex(bin: &str) -> Result<&'static str, ()> {
    let (o, e) = probe(bin, &["login", "status"]).await?;
    Ok(if format!("{o}\n{e}").to_lowercase().contains("logged in") { "installed" } else { "auth-required" })
}

fn check_opencode() -> &'static str {
    let h = home();
    if exists(&h.join(".local/share/opencode/auth.json")) || exists(&h.join(".config/opencode/config.json")) {
        "installed"
    } else {
        "auth-required"
    }
}

fn check_grok() -> &'static str {
    if exists(&home().join(".grok/auth.json")) {
        "installed"
    } else {
        "auth-required"
    }
}

fn check_cursor() -> &'static str {
    let h = home();
    if exists(&h.join(".cursor")) || exists(&h.join("Library/Application Support/Cursor")) {
        "installed"
    } else {
        "auth-required"
    }
}

async fn check_pi(bin: &str) -> Result<&'static str, ()> {
    let (stdout, _) = probe(bin, &["--list-models"]).await?;
    Ok(if stdout.to_lowercase().contains("no models available") { "auth-required" } else { "installed" })
}

async fn auth_status(id: &str, bin: &str) -> &'static str {
    let r = match id {
        "claude-code" => check_claude(bin).await,
        "codex" => check_codex(bin).await,
        "opencode" => Ok(check_opencode()),
        "grok-build" => Ok(check_grok()),
        "cursor" => Ok(check_cursor()),
        "pi" => check_pi(bin).await,
        _ => Ok("installed"),
    };
    r.unwrap_or("auth-required")
}

fn is_executable(p: &str) -> bool {
    let path = Path::new(p);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

/// `detectProvider`: reuse a cached path when still executable, recheck login.
pub async fn detect_provider(id: &str, cached: Option<&AgentProvider>) -> AgentProvider {
    let meta = provider_meta(id).unwrap_or_else(|| provider_meta("rexadb").unwrap());
    let mut binary_path: Option<String> = cached.filter(|c| c.id == id).and_then(|c| c.binary_path.clone()).filter(|p| is_executable(p));
    let mut status = if id == "rexadb" { "installed" } else { "not-installed" };
    if binary_path.is_none() {
        for b in meta.binaries {
            binary_path = which_binary(b).await;
            if binary_path.is_some() {
                break;
            }
        }
    }
    if let Some(bin) = &binary_path {
        status = auth_status(id, bin).await;
    }
    AgentProvider {
        id: id.into(),
        name: meta.name.into(),
        icon: meta.icon.into(),
        description: meta.description.into(),
        available: id == "rexadb" || binary_path.is_some(),
        status: status.into(),
        binary_path,
        models: None,
        modes: None,
    }
}

/// `detectProviders`.
pub async fn detect_providers() -> Vec<AgentProvider> {
    futures::future::join_all(PROVIDER_IDS.iter().map(|id| detect_provider(id, None))).await
}
