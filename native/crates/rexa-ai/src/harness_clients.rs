//! Port of lib/agents/harness-clients.ts (+ harness-helpers.ts and
//! mcp/config.ts `buildRexaMcpServerConfig` / `buildClaudeMcpConfigJson`):
//! how each agent CLI is launched (same arguments, MCP injection and env as the
//! original) and how its stdout is decoded into [`AgentStreamEvent`]s.
//!
//! - Claude Code: `claude --output-format stream-json --verbose … -p <prompt>`
//! - OpenCode: `opencode run --format json --dir <cwd> --auto … <prompt>`
//! - Codex: `codex exec --json --skip-git-repo-check --cd <cwd> … <prompt>`
//! - fx: `fx ask --json`, pi: `pi --print --mode json`
//! - Cursor (`cursor-agent acp`) and Grok Build (`grok agent stdio`) speak ACP
//!   JSON-RPC; see [`crate::run_harness`] for the session driver and
//!   [`acp_session_update`] for the notification decoder.
//!
//! The per-turn RexaDB MCP server is this binary itself (`rexadb --agent-mcp`,
//! the compiled-sidecar form of the original's `--agent-mcp`).

use crate::provider_types::AgentStreamEvent;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// `RexaMcpServerConfig`.
#[derive(Clone, Debug, PartialEq)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// `RexaMcpLaunchEnv`, in insertion order.
    pub env: Vec<(String, String)>,
}

/// `buildRexaMcpEnv` + `buildRexaMcpServerConfig`.
pub fn build_rexa_mcp_server_config(connection_string: &str, db_type: &str, connection_name: Option<&str>, mode: &crate::app_modes::RexaAgentAppMode) -> McpServerConfig {
    let command = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| "rexadb".into());
    McpServerConfig {
        name: "rexadb".into(),
        command,
        args: vec!["--agent-mcp".into()],
        env: vec![
            ("REXADB_CONNECTION_STRING".into(), connection_string.into()),
            ("REXADB_DB_TYPE".into(), if db_type.is_empty() { "unknown".into() } else { db_type.into() }),
            ("REXADB_CONNECTION_NAME".into(), connection_name.unwrap_or("").into()),
            ("REXADB_ALLOW_SQL_READ".into(), if mode.allow_sql_read { "1" } else { "0" }.into()),
            ("REXADB_ALLOW_SQL_WRITE".into(), if mode.allow_sql_write { "1" } else { "0" }.into()),
            ("REXADB_MODE".into(), mode.id.clone()),
        ],
    }
}

fn env_obj(env: &[(String, String)]) -> Value {
    Value::Object(env.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect())
}

/// `buildClaudeMcpConfigJson`.
pub fn claude_mcp_config_json(mcp: &McpServerConfig) -> String {
    json!({"mcpServers": {mcp.name.clone(): {"command": mcp.command, "args": mcp.args, "env": env_obj(&mcp.env)}}}).to_string()
}

/// ACP `mcpServers` entry (`toAcpMcpServer`).
pub fn acp_mcp_server(mcp: &McpServerConfig) -> Value {
    json!({
        "name": mcp.name,
        "command": mcp.command,
        "args": mcp.args,
        "env": mcp.env.iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>(),
    })
}

/// `HarnessSpawnOptions`.
#[derive(Clone, Debug, Default)]
pub struct HarnessSpawnOptions {
    pub prompt: String,
    pub model: Option<String>,
    pub binary_path: Option<String>,
    pub cwd: PathBuf,
    pub mode: Option<String>,
    pub mcp: Option<McpServerConfig>,
    /// Private per-run directory for config files that carry credentials
    /// (see `sandbox_cwd::SecretDir`); falls back to `cwd`.
    pub config_dir: Option<PathBuf>,
}

impl HarnessSpawnOptions {
    fn config_path(&self, name: &str) -> PathBuf {
        self.config_dir.as_ref().unwrap_or(&self.cwd).join(name)
    }
}

/// A process to launch: program, argv, extra env, files to write first (0600).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpawnSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub files: Vec<(PathBuf, String)>,
    /// Prompt written to stdin (instead of argv, which Windows caps at 32k).
    pub stdin: Option<String>,
    /// ACP harnesses keep stdin open for JSON-RPC; one-shot CLIs get it closed.
    pub interactive: bool,
}

fn real_model(o: &HarnessSpawnOptions) -> Option<&str> {
    o.model.as_deref().filter(|m| !m.is_empty() && *m != "default")
}

fn bin<'a>(o: &'a HarnessSpawnOptions, fallback: &'a str) -> String {
    o.binary_path.clone().filter(|b| !b.is_empty()).unwrap_or_else(|| fallback.to_string())
}

fn cwd_str(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

/// True for the ACP (JSON-RPC) harnesses.
pub fn is_interactive(provider: &str) -> bool {
    matches!(provider, "cursor" | "grok-build")
}

/// Windows rejects command lines over 32,767 UTF-16 units (`CreateProcess`).
/// The prompt is the only unbounded argument, so when a CLI has no stdin mode
/// clip its oldest history before spawning. Keeping the tail leaves the actual
/// user request intact; the clipped head is the earliest conversation.
fn prompt_arg(prompt: &str) -> String {
    if !cfg!(windows) {
        return prompt.to_string();
    }
    // Leave room for the program name and the fixed flags.
    const BUDGET: usize = 28_000;
    let units = prompt.encode_utf16().count();
    if units <= BUDGET {
        return prompt.to_string();
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 0;
    for ch in prompt.chars().rev() {
        let width = ch.len_utf16();
        if used + width > BUDGET {
            break;
        }
        used += width;
        kept.push(ch);
    }
    kept.reverse();
    format!("(earlier conversation omitted)\n{}", kept.into_iter().collect::<String>())
}

/// `getHarnessClient(provider).spawn(options)` as a launch spec.
pub fn spawn_spec(provider: &str, o: &HarnessSpawnOptions) -> anyhow::Result<SpawnSpec> {
    let mut s = SpawnSpec::default();
    match provider {
        "rexadb" => anyhow::bail!("RexaDB agent uses the built-in pi-coding-agent, not a CLI harness"),
        "claude-code" => {
            s.program = bin(o, "claude");
            s.args = vec!["--output-format".into(), "stream-json".into(), "--verbose".into()];
            if let Some(m) = real_model(o) {
                s.args.extend(["--model".into(), m.into()]);
            }
            if let Some(mode) = o.mode.as_deref().filter(|m| !m.is_empty()) {
                s.args.extend(["--permission-mode".into(), mode.into()]);
            }
            if let Some(mcp) = &o.mcp {
                let path = o.config_path("rexadb-mcp-claude.json");
                s.files.push((path.clone(), claude_mcp_config_json(mcp)));
                s.args.extend(["--mcp-config".into(), cwd_str(&path), "--allowedTools".into(), format!("mcp__{}__*", mcp.name)]);
            }
            // Claude reads the prompt from stdin when `-p` has no argument.
            s.args.push("-p".into());
            s.stdin = Some(o.prompt.clone());
        }
        "opencode" => {
            s.program = bin(o, "opencode");
            s.args = vec!["run".into(), "--format".into(), "json".into(), "--dir".into(), cwd_str(&o.cwd), "--auto".into()];
            if let Some(mode) = o.mode.as_deref().filter(|m| !m.is_empty()) {
                s.args.extend(["--agent".into(), mode.into()]);
            }
            if let Some(m) = real_model(o) {
                s.args.extend(["--model".into(), m.into()]);
            }
            if let Some(mcp) = &o.mcp {
                let path = o.config_path("opencode-mcp.json");
                let mut command = vec![mcp.command.clone()];
                command.extend(mcp.args.iter().cloned());
                let cfg = json!({"mcp": {mcp.name.clone(): {"type": "local", "command": command, "enabled": true, "environment": env_obj(&mcp.env)}}});
                s.files.push((path.clone(), serde_json::to_string_pretty(&cfg)?));
                s.env.push(("OPENCODE_CONFIG".into(), cwd_str(&path)));
            }
            s.args.push(prompt_arg(&o.prompt));
        }
        "codex" => {
            s.program = bin(o, "codex");
            s.args = vec!["exec".into(), "--json".into(), "--skip-git-repo-check".into(), "--cd".into(), cwd_str(&o.cwd)];
            if let Some(mode) = o.mode.as_deref().filter(|m| !m.is_empty()) {
                s.args.extend(["--sandbox".into(), mode.into()]);
            }
            if let Some(m) = real_model(o) {
                s.args.extend(["--model".into(), m.into()]);
            }
            if let Some(mcp) = &o.mcp {
                if !mcp.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') || mcp.name.is_empty() {
                    anyhow::bail!("Invalid MCP server name");
                }
                let key = format!("mcp_servers.{}", mcp.name);
                let keys: Vec<&String> = mcp.env.iter().map(|(k, _)| k).collect();
                s.args.extend(["-c".into(), format!("{key}.command={}", Value::String(mcp.command.clone()))]);
                s.args.extend(["-c".into(), format!("{key}.args={}", json!(mcp.args))]);
                // Forward credentials through the process environment, not argv.
                s.args.extend(["-c".into(), format!("{key}.env_vars={}", json!(keys))]);
                s.env.extend(mcp.env.iter().cloned());
            }
            // `codex exec -` reads the instructions from stdin.
            s.args.push("-".into());
            s.stdin = Some(o.prompt.clone());
        }
        "fx" => {
            s.program = bin(o, "fx");
            s.args = vec!["ask".into(), "--json".into()];
            match o.mode.as_deref() {
                Some("auto") => s.args.push("--auto".into()),
                Some("yolo") => s.args.push("--yolo".into()),
                _ => {}
            }
            s.args.push(prompt_arg(&o.prompt));
        }
        "pi" => {
            s.program = bin(o, "pi");
            s.args = vec!["--print".into(), "--mode".into(), "json".into()];
            if let Some(m) = real_model(o) {
                s.args.extend(["--model".into(), m.into()]);
            }
            s.args.push(prompt_arg(&o.prompt));
        }
        "grok-build" => {
            s.program = bin(o, "grok");
            s.interactive = true;
            if let Some(mode) = o.mode.as_deref().filter(|m| !m.is_empty() && *m != "default") {
                s.args.extend(["--permission-mode".into(), mode.into()]);
            }
            s.args.extend(["agent".into(), "stdio".into()]);
        }
        "cursor" => {
            s.program = bin(o, "cursor-agent");
            s.interactive = true;
            s.args = vec!["acp".into()];
        }
        other => anyhow::bail!("Unknown provider: {other}"),
    }
    Ok(s)
}

/// `textFallback`: unparseable JSONL surfaces as a text delta.
fn fallback(line: &str) -> Vec<AgentStreamEvent> {
    if line.trim().is_empty() {
        Vec::new()
    } else {
        vec![AgentStreamEvent::text(line)]
    }
}

fn str_or_json(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `parseLineAll` of each JSONL harness.
pub fn parse_line_all(provider: &str, line: &str) -> Vec<AgentStreamEvent> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        // Codex exec --json emits replies as structured agent_message events.
        // Plain stdout diagnostics should never become assistant text.
        return if provider == "codex" { Vec::new() } else { fallback(line) };
    };
    match provider {
        "claude-code" => parse_claude(&msg),
        "opencode" => parse_opencode(&msg),
        "codex" => parse_codex(&msg),
        "fx" => parse_fx(&msg),
        "pi" => parse_pi(&msg),
        _ => Vec::new(),
    }
}

fn parse_claude(msg: &Value) -> Vec<AgentStreamEvent> {
    let mut ev = Vec::new();
    let t = msg["type"].as_str().unwrap_or("");
    let content = &msg["message"]["content"];
    if t == "assistant" && !content.is_null() {
        if let Some(blocks) = content.as_array() {
            let text: String = blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
            if !text.is_empty() {
                ev.push(AgentStreamEvent::text(text));
            }
            for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
                let input = b.get("input").cloned();
                ev.push(AgentStreamEvent {
                    content: Some(input.clone().unwrap_or(json!({})).to_string()),
                    ..AgentStreamEvent::tool_start(b["name"].as_str().unwrap_or(""), b["id"].as_str().map(str::to_string), input, None)
                });
            }
        } else if let Some(s) = content.as_str().filter(|s| !s.is_empty()) {
            ev.push(AgentStreamEvent::text(s));
        }
        return ev;
    }
    if t == "user" && !content.is_null() {
        for b in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
            ev.push(AgentStreamEvent::tool_output(b["tool_use_id"].as_str().map(str::to_string), b["is_error"] == Value::Bool(true), String::new()).with_raw_content(&b["content"]));
        }
        return ev;
    }
    if t == "result" {
        let subtype = msg["subtype"].as_str().unwrap_or("");
        let is_error = msg["is_error"] == Value::Bool(true);
        if subtype == "success" && !is_error {
            ev.push(AgentStreamEvent::done());
        } else if is_error || !msg["error"].is_null() || subtype.starts_with("error") {
            let errors = msg["errors"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).filter(|s| !s.is_empty());
            let content = msg["error"].as_str().map(str::to_string).or(errors).or(msg["result"].as_str().map(str::to_string)).unwrap_or_else(|| format!("Claude Code: {}", if subtype.is_empty() { "error" } else { subtype }));
            ev.push(AgentStreamEvent::error(content));
        } else {
            ev.push(AgentStreamEvent::done());
        }
    }
    ev
}

impl AgentStreamEvent {
    /// Claude `tool_result.content`: string as-is, anything else JSON-encoded.
    fn with_raw_content(mut self, content: &Value) -> Self {
        self.output = Some(match content {
            Value::String(s) => s.clone(),
            Value::Null => "\"\"".into(),
            other => other.to_string(),
        });
        self
    }
}

fn parse_opencode(msg: &Value) -> Vec<AgentStreamEvent> {
    let mut ev = Vec::new();
    let part = &msg["part"];
    let t = msg["type"].as_str().unwrap_or("");
    if t == "text" {
        if let Some(text) = part["text"].as_str().filter(|s| !s.is_empty()) {
            ev.push(AgentStreamEvent::text(text));
        }
    }
    let tool = part["tool"].as_str().or(part["name"].as_str()).filter(|s| !s.is_empty());
    if (t == "tool_use" || part["type"] == "tool") && tool.is_some() {
        let state = &part["state"];
        let call_id = part["callID"].as_str().or(part["id"].as_str()).map(str::to_string);
        let status = state["status"].as_str().unwrap_or("");
        ev.push(AgentStreamEvent::tool_start(tool.unwrap(), call_id.clone(), state.get("input").cloned(), state["title"].as_str().filter(|s| !s.is_empty()).map(str::to_string)));
        if status == "completed" || status == "error" {
            let out = state.get("output").filter(|v| !v.is_null()).or(state.get("error").filter(|v| !v.is_null())).map(str_or_json).unwrap_or_default();
            ev.push(AgentStreamEvent::tool_output(call_id, status == "error", out));
        }
    }
    // Only the FINAL step finishes the turn; "tool-calls" means more steps follow.
    if t == "step_finish" && part["reason"] != "tool-calls" {
        ev.push(AgentStreamEvent::done());
    }
    ev
}

fn parse_codex(msg: &Value) -> Vec<AgentStreamEvent> {
    let mut ev = Vec::new();
    let t = msg["type"].as_str().unwrap_or("");
    match t {
        "thread.started" | "turn.started" => return ev,
        "turn.completed" => return vec![AgentStreamEvent::done()],
        "turn.failed" | "error" => {
            let m = msg["error"]["message"].as_str().or(msg["message"].as_str()).unwrap_or("Codex turn failed");
            if t == "error" && m.starts_with("Codex is ignoring ")
                && m.contains("unrecognized configuration setting")
            {
                return vec![AgentStreamEvent { message: Some(m.into()), ..AgentStreamEvent::new("warning") }];
            }
            return vec![AgentStreamEvent::error(m)];
        }
        _ => {}
    }
    let item = &msg["item"];
    if item.is_null() {
        return ev;
    }
    let itype = item["type"].as_str().unwrap_or("");
    let id = item["id"].as_str().map(str::to_string);
    if t == "item.completed" && itype == "agent_message" {
        if let Some(text) = item["text"].as_str().filter(|s| !s.is_empty()) {
            return vec![AgentStreamEvent::text(text)];
        }
    }
    if t != "item.started" && t != "item.completed" {
        return ev;
    }
    let completed = t == "item.completed";
    match itype {
        "command_execution" => {
            let command = item["command"].as_str().unwrap_or("");
            let program = command.split_whitespace().next().unwrap_or("command");
            ev.push(AgentStreamEvent::tool_start("bash", id.clone(), Some(json!({"command": command})), Some(format!("Running {program}"))));
            if completed {
                let failed = item["exit_code"].as_i64().is_some_and(|c| c != 0);
                ev.push(AgentStreamEvent::tool_output(id, failed, item["aggregated_output"].as_str().unwrap_or("")));
            }
        }
        "file_change" => {
            let changes = item["changes"].as_array().cloned().unwrap_or_default();
            let label = if changes.len() == 1 { format!("Edit {}", changes[0]["path"].as_str().unwrap_or("file")) } else { format!("Changed {} files", changes.len()) };
            ev.push(AgentStreamEvent::tool_start("edit", id.clone(), Some(json!({})), Some(label)));
            if completed {
                let paths = changes.iter().filter_map(|c| c["path"].as_str()).collect::<Vec<_>>().join("\n");
                ev.push(AgentStreamEvent::tool_output(id, item["status"] == "failed", paths));
            }
        }
        "mcp_tool_call" => {
            let tool = item["tool"].as_str().filter(|s| !s.is_empty());
            ev.push(AgentStreamEvent::tool_start(tool.unwrap_or("mcp"), id.clone(), item.get("arguments").cloned(), tool.map(|t| format!("MCP {t}"))));
            if completed {
                let out = match &item["result"] {
                    Value::String(s) => s.clone(),
                    Value::Null => "\"\"".into(),
                    o => o.to_string(),
                };
                ev.push(AgentStreamEvent::tool_output(id, item["status"] == "failed", out));
            }
        }
        "web_search" => {
            let q = item["query"].as_str().filter(|s| !s.is_empty());
            ev.push(AgentStreamEvent::tool_start("websearch", id.clone(), Some(json!({"query": item["query"]})), Some(q.map(|q| format!("Search web {q}")).unwrap_or_else(|| "Search web".into()))));
            if completed {
                ev.push(AgentStreamEvent { tool_call_id: id, output: Some(String::new()), ..AgentStreamEvent::new("tool_output") });
            }
        }
        "error" => ev.push(AgentStreamEvent::error(item["message"].as_str().unwrap_or("Codex error"))),
        _ => {}
    }
    ev
}

fn parse_fx(msg: &Value) -> Vec<AgentStreamEvent> {
    let mut ev = Vec::new();
    let t = msg["type"].as_str().unwrap_or("");
    if matches!(t, "text" | "content" | "assistant") {
        let c = [&msg["text"], &msg["content"], &msg["message"]].into_iter().find_map(|v| v.as_str().filter(|s| !s.is_empty())).unwrap_or("");
        if !c.is_empty() {
            ev.push(AgentStreamEvent::text(c));
        }
    }
    if matches!(t, "tool_use" | "tool_call") {
        ev.push(AgentStreamEvent::tool_start(msg["name"].as_str().unwrap_or(""), msg["id"].as_str().map(str::to_string), msg.get("input").cloned(), None));
    }
    if matches!(t, "tool_result" | "tool_output") {
        let out = msg["output"].as_str().filter(|s| !s.is_empty()).or(msg["result"].as_str()).unwrap_or("");
        ev.push(AgentStreamEvent::tool_output(msg["id"].as_str().map(str::to_string), msg["is_error"] == Value::Bool(true), out));
    }
    if matches!(t, "done" | "complete" | "end") {
        ev.push(AgentStreamEvent::done());
    }
    ev
}

fn parse_pi(msg: &Value) -> Vec<AgentStreamEvent> {
    match msg["type"].as_str().unwrap_or("") {
        "message_update" => {
            let e = &msg["assistantMessageEvent"];
            match e["delta"].as_str().filter(|d| e["type"] == "text_delta" && !d.is_empty()) {
                Some(d) => vec![AgentStreamEvent::text(d)],
                None => Vec::new(),
            }
        }
        "tool_execution_start" => vec![AgentStreamEvent::tool_start(msg["toolName"].as_str().unwrap_or("tool"), msg["toolCallId"].as_str().map(str::to_string), msg.get("args").cloned(), None)],
        "tool_execution_end" => {
            let out = msg["result"]["content"].as_array().map(|parts| parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            vec![AgentStreamEvent::tool_output(msg["toolCallId"].as_str().map(str::to_string), msg["isError"].as_bool().unwrap_or(false), out)]
        }
        "message_end" if msg["message"]["role"] == "assistant" => {
            let m = &msg["message"];
            let err = m["errorMessage"].as_str().filter(|s| !s.is_empty());
            if m["stopReason"] == "error" || err.is_some() {
                vec![AgentStreamEvent::error(err.map(str::to_string).unwrap_or_else(|| format!("pi returned stopReason \"{}\".", m["stopReason"].as_str().unwrap_or(""))))]
            } else {
                Vec::new()
            }
        }
        "agent_end" => vec![AgentStreamEvent::done()],
        _ => Vec::new(),
    }
}

/// `AcpInteractiveClient.handleSessionUpdate` (t3code's parseSessionUpdateEvent).
pub fn acp_session_update(update: &Value) -> Vec<AgentStreamEvent> {
    let mut ev = Vec::new();
    match update["sessionUpdate"].as_str().unwrap_or("") {
        "agent_message_chunk" => {
            if let Some(t) = update["content"]["text"].as_str().filter(|t| update["content"]["type"] == "text" && !t.is_empty()) {
                ev.push(AgentStreamEvent::text(t));
            }
        }
        "tool_call" | "tool_call_update" => {
            let Some(id) = update["toolCallId"].as_str().filter(|s| !s.is_empty()) else { return ev };
            let raw_status = update["status"].as_str().unwrap_or("").to_lowercase();
            let failed = raw_status == "failed";
            let settled = failed || raw_status == "completed";
            let kind = update["kind"].as_str().filter(|s| !s.is_empty());
            let label = update["title"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or(kind.map(|k| format!("{k} tool call")));
            ev.push(AgentStreamEvent::tool_start(kind.unwrap_or("tool"), Some(id.into()), update.get("rawInput").cloned().filter(|v| !v.is_null()), label));
            if settled {
                let out = match update["rawOutput"].as_str().filter(|s| !s.is_empty()) {
                    Some(s) => s.to_string(),
                    None => update["content"].as_array().map(|a| a.iter().filter_map(|c| c["text"].as_str()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")).unwrap_or_default(),
                };
                ev.push(AgentStreamEvent::tool_output(Some(id.into()), failed, out));
            }
        }
        _ => {}
    }
    ev
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> HarnessSpawnOptions {
        HarnessSpawnOptions { prompt: "hi".into(), cwd: PathBuf::from("/tmp/sb"), mode: Some("plan".into()), ..Default::default() }
    }

    fn mcp() -> McpServerConfig {
        McpServerConfig { name: "rexadb".into(), command: "/bin/rexadb".into(), args: vec!["--agent-mcp".into()], env: vec![("REXADB_CONNECTION_STRING".into(), "pg://x".into())] }
    }

    #[test]
    fn spawn_args() {
        let mut o = opts();
        o.mcp = Some(mcp());
        o.model = Some("claude-opus-5".into());
        let c = spawn_spec("claude-code", &o).unwrap();
        assert_eq!(c.program, "claude");
        assert_eq!(&c.args[..3], &["--output-format", "stream-json", "--verbose"]);
        assert!(c.args.windows(2).any(|w| w == ["--permission-mode", "plan"]));
        assert!(c.args.windows(2).any(|w| w == ["--allowedTools", "mcp__rexadb__*"]));
        assert_eq!(c.args[c.args.len() - 1], "-p");
        assert_eq!(c.stdin.as_deref(), Some("hi"));
        assert!(c.files[0].1.contains("\"mcpServers\""));

        let x = spawn_spec("codex", &o).unwrap();
        assert!(x.args.contains(&"mcp_servers.rexadb.env_vars=[\"REXADB_CONNECTION_STRING\"]".to_string()));
        assert!(!x.args.iter().any(|a| a.contains("pg://x")));
        assert_eq!(x.args[x.args.len() - 1], "-");
        assert_eq!(x.stdin.as_deref(), Some("hi"));
        assert!(x.env.iter().any(|(k, _)| k == "REXADB_CONNECTION_STRING"));

        let oc = spawn_spec("opencode", &o).unwrap();
        assert_eq!(&oc.args[..6], &["run", "--format", "json", "--dir", "/tmp/sb", "--auto"]);
        assert!(oc.env.iter().any(|(k, _)| k == "OPENCODE_CONFIG"));

        let g = spawn_spec("grok-build", &o).unwrap();
        assert_eq!(g.args, vec!["--permission-mode", "plan", "agent", "stdio"]);
        assert!(g.interactive);
        assert!(spawn_spec("rexadb", &o).is_err());
    }

    #[test]
    fn claude_parse() {
        let ev = parse_line_all("claude-code", r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/a"}}]}}"#);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[1].tool_call_id.as_deref(), Some("t1"));
        let ev = parse_line_all("claude-code", r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}]}}"#);
        assert_eq!(ev[0].output.as_deref(), Some("ok"));
        assert_eq!(parse_line_all("claude-code", r#"{"type":"result","subtype":"success"}"#)[0].kind, "done");
        assert_eq!(parse_line_all("claude-code", r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#)[0].content.as_deref(), Some("Claude Code: error_max_turns"));
        assert_eq!(parse_line_all("claude-code", "not json")[0].content.as_deref(), Some("not json"));
    }

    #[test]
    fn other_parsers() {
        let ev = parse_line_all("opencode", r#"{"type":"tool_use","part":{"type":"tool","tool":"read","callID":"c","state":{"status":"completed","input":{},"output":"x"}}}"#);
        assert_eq!(ev.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["tool_start", "tool_output"]);
        assert!(parse_line_all("opencode", r#"{"type":"step_finish","part":{"reason":"tool-calls"}}"#).is_empty());
        assert_eq!(parse_line_all("opencode", r#"{"type":"step_finish","part":{"reason":"stop"}}"#)[0].kind, "done");
        let ev = parse_line_all("codex", r#"{"type":"item.completed","item":{"id":"i","type":"command_execution","command":"ls -a","exit_code":1,"aggregated_output":"e"}}"#);
        assert_eq!(ev[0].label.as_deref(), Some("Running ls"));
        assert_eq!(ev[1].is_error, Some(true));
        assert!(parse_line_all("codex", "Check for typos or deprecated settings.").is_empty());
        let warning = parse_line_all("codex", r#"{"type":"error","message":"Codex is ignoring 1 unrecognized configuration setting."}"#);
        assert_eq!(warning[0].kind, "warning");
        let reply = parse_line_all("codex", r#"{"type":"item.completed","item":{"type":"agent_message","text":"Hello"}}"#);
        assert_eq!(reply[0].content.as_deref(), Some("Hello"));
        assert_eq!(parse_line_all("codex", r#"{"type":"turn.failed","error":{"message":"boom"}}"#)[0].content.as_deref(), Some("boom"));
        assert_eq!(parse_line_all("pi", r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"d"}}"#)[0].content.as_deref(), Some("d"));
        let a = acp_session_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "x", "status": "completed", "kind": "read", "content": [{"text": "a"}]}));
        assert_eq!(a[0].label.as_deref(), Some("read tool call"));
        assert_eq!(a[1].output.as_deref(), Some("a"));
    }
}
