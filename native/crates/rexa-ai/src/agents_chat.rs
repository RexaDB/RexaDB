//! Port of the `POST /api/agents/chat/stream` route (server/index.ts): one
//! Agents-window turn. Materializes the per-connection sandbox, then either
//! runs the built-in RexaDB agent ([`crate::agent::run_chat`], first configured
//! API provider in the route's priority order) or spawns the selected CLI
//! harness with the RexaDB MCP server, streaming [`AgentStreamEvent`]s.

use crate::agent::{self, AgentEvent, ChatRequest};
use crate::app_modes::{normalize, resolve_provider_mode, RexaAgentAppMode};
use crate::db_tools::{CatalogTable, DbCtx};
use crate::harness_clients::{build_rexa_mcp_server_config, HarnessSpawnOptions};
use crate::provider_types::AgentStreamEvent;
use crate::sandbox_cwd::{agent_sandbox_cwd, materialize_agent_sandbox, SandboxInput, AGENT_SCHEMA_FILENAME};
use futures::channel::mpsc::{self, UnboundedSender};
use futures::StreamExt;
use rexa_drivers::Driver;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::watch;

pub struct AgentsChatRequest {
    pub provider: String,
    pub prompt: String,
    /// Last 20 user/assistant turns.
    pub history: Vec<(String, String)>,
    pub mode: Option<String>,
    pub app_mode: RexaAgentAppMode,
    pub connection_id: i64,
    /// Resolved connection string (credentials filled in) for the MCP server.
    pub connection_string: String,
    pub connection_name: String,
    pub db_type: String,
    pub schema_context: Vec<CatalogTable>,
    pub driver: Arc<dyn Driver>,
}

/// The route's `providerPriority` pick for the built-in agent.
pub fn pick_builtin_provider(settings: &Value) -> Option<(String, String)> {
    let providers = settings["providers"].as_object()?;
    let model_of = |p: &str, c: &Value| -> String {
        let m = c["models"][0].as_str().or(c["defaultModel"].as_str()).or(c["model"].as_str()).unwrap_or("").trim().to_string();
        if m.is_empty() && p == "ollama" {
            "llama3".into()
        } else {
            m
        }
    };
    for p in ["openai", "anthropic", "google", "openrouter", "kilo", "ollama", "external"] {
        let Some(c) = providers.get(p) else { continue };
        if c["enabled"] == Value::Bool(false) {
            continue;
        }
        if p != "ollama" && c["apiKey"].as_str().unwrap_or("").trim().is_empty() {
            continue;
        }
        let m = model_of(p, c);
        if !m.is_empty() {
            return Some((p.into(), m));
        }
    }
    for (p, c) in providers {
        if c["enabled"] == Value::Bool(false) {
            continue;
        }
        let m = c["models"][0].as_str().or(c["defaultModel"].as_str()).or(c["model"].as_str()).unwrap_or("").trim().to_string();
        if !c["apiKey"].as_str().unwrap_or("").trim().is_empty() && !m.is_empty() {
            return Some((p.clone(), m));
        }
    }
    None
}

async fn run_builtin(req: AgentsChatRequest, tx: &UnboundedSender<AgentStreamEvent>, mut cancel: watch::Receiver<bool>) {
    let emit = |e: AgentStreamEvent| {
        tx.unbounded_send(e).ok();
    };
    let settings = crate::settings::load();
    let Some((provider, model)) = pick_builtin_provider(&settings) else {
        emit(AgentStreamEvent::error("No AI provider is configured. Please add an API key in Settings → AI (OpenAI, Anthropic, etc.) and try again."));
        emit(AgentStreamEvent::done());
        return;
    };
    let cfg = match crate::settings::provider_config(&settings, &provider, &model) {
        Ok(c) => c,
        Err(e) => {
            emit(AgentStreamEvent::error(format!("{e:#}")));
            emit(AgentStreamEvent::done());
            return;
        }
    };
    let mode = &req.app_mode;
    let permission_mode = if mode.allow_sql_write || mode.allow_sql_read { "schema_with_data" } else { "schema_only" };
    let prompt = if mode.prompt_rules.is_empty() { req.prompt.clone() } else { format!("{}\n\nUser request:\n{}", mode.prompt_rules, req.prompt) };
    let db = DbCtx {
        db_type: req.db_type.clone(),
        default_namespace: Some(req.driver.kind().default_schema(&req.connection_string)).filter(|s| !s.is_empty()),
        driver: req.driver.clone(),
        connection_name: Some(req.connection_name.clone()),
        allow_read: true,
        allow_write: false,
    };
    let chat = ChatRequest {
        provider: cfg,
        permission_mode: permission_mode.into(),
        db,
        exa_api_key: crate::settings::exa_api_key(&settings),
        schema_context: req.schema_context.clone(),
        history: req.history.clone(),
        prompt,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (atx, mut arx) = mpsc::unbounded::<AgentEvent>();
    let run = tokio::spawn(agent::run_chat(chat, atx, stop.clone()));
    loop {
        tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    stop.store(true, Ordering::Relaxed);
                }
            }
            ev = arx.next() => match ev {
                Some(AgentEvent::Delta(t)) => emit(AgentStreamEvent::text(t)),
                Some(AgentEvent::Step(label)) => emit(AgentStreamEvent { label: Some(label.clone()), ..AgentStreamEvent::tool_start("", None, Some(json!({"message": label})), None) }),
                Some(AgentEvent::ToolStart { input, .. }) => emit(AgentStreamEvent::tool_start("", None, Some(input), Some(String::new()))),
                Some(AgentEvent::ToolEnd { output, is_error, .. }) => emit(AgentStreamEvent { tool_call_id: None, ..AgentStreamEvent::tool_output(None, is_error, output) }),
                Some(AgentEvent::Approval { .. }) => {}
                None => break,
            }
        }
    }
    if stop.load(Ordering::Relaxed) {
        return;
    }
    match run.await {
        Ok(Ok(text)) if !text.trim().is_empty() => emit(AgentStreamEvent { content: Some(text), ..AgentStreamEvent::done() }),
        Ok(Ok(_)) => {
            emit(AgentStreamEvent::error("The assistant returned an empty response. Please try rephrasing your request or check that your AI provider is configured correctly."));
            emit(AgentStreamEvent::done());
        }
        Ok(Err(e)) => {
            emit(AgentStreamEvent::error(format!("{e:#}")));
            emit(AgentStreamEvent::done());
        }
        Err(e) => {
            emit(AgentStreamEvent::error(format!("{e}")));
            emit(AgentStreamEvent::done());
        }
    }
}

/// Run one Agents turn; events go to `tx`. Setting `cancel` to true stops it.
pub async fn stream_agents_chat(req: AgentsChatRequest, tx: UnboundedSender<AgentStreamEvent>, cancel: watch::Receiver<bool>) -> anyhow::Result<()> {
    let mode = normalize(&req.app_mode);
    let cwd = agent_sandbox_cwd(Some(&req.connection_id.to_string()));
    let sandbox = SandboxInput { db_type: &req.db_type, connection_name: Some(&req.connection_name), connection_id: Some(req.connection_id), selected_namespace: None, schema: &req.schema_context };
    if let Err(e) = materialize_agent_sandbox(&cwd, &sandbox) {
        eprintln!("[agents/chat/stream] sandbox: {e}");
    }
    if req.schema_context.is_empty() {
        eprintln!("[agents/chat/stream] warning: schemaContext empty — agent may not see tables");
    }
    if req.provider == "rexadb" {
        run_builtin(AgentsChatRequest { app_mode: mode, ..req }, &tx, cancel).await;
        return Ok(());
    }

    let mcp = (!req.connection_string.is_empty()).then(|| build_rexa_mcp_server_config(&req.connection_string, &req.db_type, Some(&req.connection_name), &mode));
    let provider_mode = req.mode.clone().filter(|m| !m.is_empty()).or_else(|| resolve_provider_mode(&mode, &req.provider));
    let schema_path = cwd.join(AGENT_SCHEMA_FILENAME).to_string_lossy().to_string();
    let db_context = crate::system_prompt::build_agent_database_context(&req.db_type, Some(&req.connection_name), Some(req.connection_id), None, &req.schema_context, Some(&schema_path));
    let mode_rules = if mode.prompt_rules.is_empty() { String::new() } else { format!("\n\nAgent mode ({}):\n{}", mode.label, mode.prompt_rules) };
    let prompt = format!("{db_context}{mode_rules}\n\nUser request:\n{}", req.prompt);
    let binary_path = crate::provider_cache::read_server_provider_cache().and_then(|c| c.providers.into_iter().find(|p| p.id == req.provider)).and_then(|p| p.binary_path);
    let opts = HarnessSpawnOptions { prompt, model: None, binary_path, cwd, mode: provider_mode, mcp };
    crate::run_harness::run_harness(&req.provider, opts, tx, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_pick() {
        let s = json!({"providers": {"anthropic": {"apiKey": "k", "models": ["claude-x"]}, "openai": {"apiKey": "", "models": ["g"]}, "ollama": {"enabled": false}}});
        assert_eq!(pick_builtin_provider(&s), Some(("anthropic".into(), "claude-x".into())));
        assert_eq!(pick_builtin_provider(&json!({"providers": {"ollama": {}}})), Some(("ollama".into(), "llama3".into())));
        assert_eq!(pick_builtin_provider(&json!({"providers": {}})), None);
    }
}
