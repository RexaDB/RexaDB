//! Port of lib/agents/list-provider-models.ts: live model lists from each CLI
//! (`opencode models`, `grok models`, `fx models`, `pi --list-models`, Codex
//! `app-server` JSON-RPC `model/list`), with the static fallback of
//! `AGENT_PROVIDER_META`.

use crate::cli_path::{local_cli_path, run_probe};
use crate::provider_types::{static_models, AgentModel, CURRENT_CODEX_MODELS};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `\b\w` → uppercase.
fn title_words(s: &str) -> String {
    let mut out = String::new();
    let mut prev_word = false;
    for c in s.chars() {
        if is_word(c) && !prev_word {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        prev_word = is_word(c);
    }
    out
}

/// `labelize` (models): last path segment, `-`/`:` → space, title-cased.
pub fn labelize(slug: &str) -> String {
    let name = slug.rsplit('/').next().unwrap_or(slug);
    title_words(&name.replace(['-', ':'], " "))
}

pub fn parse_opencode_models(output: &str) -> Vec<AgentModel> {
    output
        .lines()
        .map(str::trim)
        .filter(|t| !t.is_empty() && !t.starts_with('{') && !t.starts_with('}'))
        .filter_map(|t| {
            let slash = t.find('/')?;
            (slash > 0).then(|| AgentModel { sub_provider: Some(t[..slash].to_string()), ..AgentModel::new(t, &labelize(t)) })
        })
        .collect()
}

pub fn parse_grok_models(output: &str) -> Vec<AgentModel> {
    output
        .lines()
        .filter_map(|line| {
            let t = line.trim();
            let t = t.strip_prefix('*').unwrap_or(t).trim_start();
            let id = t.split_whitespace().next()?;
            if id.starts_with("You") || id.starts_with("Default") || id.starts_with("Available") {
                return None;
            }
            Some(AgentModel::new(id, &labelize(id)))
        })
        .collect()
}

pub fn parse_fx_models(output: &str) -> Vec<AgentModel> {
    output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- ").map(str::trim))
        .map(|slug| {
            let sub = slug.find('/').filter(|i| *i > 0).map(|i| slug[..i].to_string());
            AgentModel { sub_provider: sub, ..AgentModel::new(slug, &labelize(slug)) }
        })
        .collect()
}

/// `parsePiModels`: TSV table `provider model context max-out …`, dedup by slug.
pub fn parse_pi_models(output: &str) -> Vec<AgentModel> {
    let mut out: Vec<AgentModel> = Vec::new();
    for line in output.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("provider") {
            continue;
        }
        let parts: Vec<&str> = t.split_whitespace().collect();
        let digit = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_digit());
        if parts.len() >= 4 && digit(parts[2]) && digit(parts[3]) && !out.iter().any(|m| m.id == parts[1]) {
            out.push(AgentModel { sub_provider: Some(parts[0].into()), ..AgentModel::new(parts[1], &labelize(parts[1])) });
        }
    }
    out
}

/// t3code's `toDisplayName`.
fn codex_display_name(display: &str) -> String {
    let s = if display.len() >= 3 && display[..3].eq_ignore_ascii_case("gpt") { format!("GPT{}", &display[3..]) } else { display.to_string() };
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '-' {
            if let Some(n) = chars.peek().copied().filter(|n| n.is_ascii_lowercase()) {
                out.push(n.to_ascii_uppercase());
                chars.next();
            }
        }
    }
    out
}

/// One `model/list` page entry → AgentModel (`None` when hidden).
pub fn codex_model(entry: &Value) -> (AgentModel, bool) {
    let id = entry["model"].as_str().filter(|s| !s.is_empty()).or(entry["id"].as_str()).unwrap_or("").to_string();
    let display = entry["displayName"].as_str().unwrap_or(&id).to_string();
    let model = AgentModel {
        id: id.clone(),
        label: codex_display_name(&display),
        description: entry["description"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
        is_custom: Some(false),
        is_default: (entry["isDefault"] == Value::Bool(true)).then_some(true),
        is_legacy: (!CURRENT_CODEX_MODELS.contains(&id.as_str())).then_some(true),
        ..Default::default()
    };
    (model, entry["hidden"] == Value::Bool(true))
}

async fn list_codex_models(bin: &str) -> Option<Vec<AgentModel>> {
    let mut child = tokio::process::Command::from(rexa_store::process::command(bin))
        .arg("app-server")
        .env("PATH", local_cli_path())
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let run = async {
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-01", "capabilities": {}, "clientInfo": {"name": "rexadb", "version": "0.0.0"}}});
        stdin.write_all(format!("{init}\n").as_bytes()).await.ok()?;
        let mut request_id = 1i64;
        let mut all: Vec<(AgentModel, bool)> = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { continue };
            let id = msg["id"].as_i64().unwrap_or(-1);
            let mut next_cursor: Option<Option<String>> = None;
            if id == 1 && !msg["result"].is_null() {
                request_id = 2;
                next_cursor = Some(None);
            } else if id >= 2 && msg["result"]["data"].is_array() {
                all.extend(msg["result"]["data"].as_array().unwrap().iter().map(codex_model));
                match msg["result"]["nextCursor"].as_str().filter(|s| !s.is_empty()) {
                    Some(c) => {
                        request_id += 1;
                        next_cursor = Some(Some(c.to_string()));
                    }
                    None => {
                        let mut visible: Vec<AgentModel> = Vec::new();
                        for (m, hidden) in &all {
                            if !hidden && !visible.iter().any(|v| v.id == m.id) {
                                visible.push(m.clone());
                            }
                        }
                        return Some(if visible.is_empty() { all.into_iter().map(|(m, _)| m).collect() } else { visible });
                    }
                }
            }
            if let Some(cursor) = next_cursor {
                let params = match cursor {
                    Some(c) => json!({"cursor": c}),
                    None => json!({}),
                };
                let req = json!({"jsonrpc": "2.0", "id": request_id, "method": "model/list", "params": params});
                stdin.write_all(format!("{req}\n").as_bytes()).await.ok()?;
            }
        }
        None
    };
    let out = tokio::time::timeout(Duration::from_secs(8), run).await.ok().flatten();
    child.start_kill().ok();
    out
}

async fn run_cli(bin: &str, args: &[&str]) -> Option<String> {
    let o = run_probe(bin, args, None, Duration::from_secs(8)).await?;
    o.ok.then_some(o.stdout)
}

/// `listProviderModels`.
pub async fn list_provider_models(id: &str, binary_path: Option<&str>) -> Vec<AgentModel> {
    if id == "rexadb" || id == "claude-code" {
        return static_models(id);
    }
    if let Some(bin) = binary_path {
        let live = match id {
            "codex" => list_codex_models(bin).await,
            "opencode" => run_cli(bin, &["models"]).await.map(|o| parse_opencode_models(&o)),
            "grok-build" => run_cli(bin, &["models"]).await.map(|o| parse_grok_models(&o)),
            "fx" => run_cli(bin, &["models"]).await.map(|o| parse_fx_models(&o)),
            "pi" => run_cli(bin, &["--list-models"]).await.map(|o| parse_pi_models(&o)),
            _ => None,
        };
        if let Some(models) = live.filter(|m| !m.is_empty()) {
            return models;
        }
    }
    static_models(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(labelize("anthropic/claude-sonnet-5"), "Claude Sonnet 5");
        assert_eq!(labelize("gpt-5.6-terra"), "Gpt 5.6 Terra");
        let oc = parse_opencode_models("anthropic/claude-x\n{\nnope\n");
        assert_eq!(oc.len(), 1);
        assert_eq!(oc[0].sub_provider.as_deref(), Some("anthropic"));
        let g = parse_grok_models("Available models:\n* grok-4.6 (default)\n  grok-code\n");
        assert_eq!(g.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["grok-4.6", "grok-code"]);
        assert_eq!(parse_fx_models("[models] 2 available\n- openai/gpt-x\n- local\n").len(), 2);
        let pi = parse_pi_models("provider model context max-out\nanthropic claude-x 200000 64000 yes\nopenrouter claude-x 200000 64000 yes\nNo models available\n");
        assert_eq!(pi.len(), 1);
        let (m, hidden) = codex_model(&json!({"model": "gpt-5.6-terra", "displayName": "gpt-5.6-terra", "isDefault": true}));
        assert_eq!(m.label, "GPT-5.6-Terra");
        assert!(!hidden && m.is_legacy.is_none() && m.is_default == Some(true));
    }
}
