//! Port of hooks/use-ai-assistant.ts (+ the shared chat state studio-interface.tsx
//! threads between `AiChatSheet` and `AiThreadsSidebar`): one [`AiHub`] per
//! connection holds the thread list, the active thread, its messages, the live
//! trace and the pending approval. The chat panel and the threads panel both
//! observe it.

use crate::agent::{self, AgentEvent, ApprovalQuestion, ChatRequest};
use crate::agents_chat::{stream_agents_chat, AgentsChatRequest};
use crate::provider_types::AgentStreamEvent;
use crate::chat_store::{self, now_ms, random_id, StoredChat, StoredMessage};
use crate::db_tools::{self, CatalogTable, DbCtx};
use crate::settings;
use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use rexa_core::Session;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

pub struct AiHub {
    pub connection_id: i64,
    pub session: Arc<Session>,
    pub settings: Value,
    pub chats: Vec<StoredChat>,
    pub active_chat_id: Option<String>,
    pub messages: Vec<StoredMessage>,
    pub designs: Vec<(&'static str, String, String)>,
    pub dashboards: Vec<(String, String)>,
    pub steps: Vec<String>,
    pub is_sending: bool,
    pub is_loading: bool,
    pub threads_loading: bool,
    pub sending_since: Option<Instant>,
    pub last_elapsed: Option<std::time::Duration>,
    pub pending_approval: Option<(String, Vec<ApprovalQuestion>)>,
    pub catalog: Vec<CatalogTable>,
    pub current_provider: String,
    pub current_model: String,
    cancel: Option<Arc<AtomicBool>>,
    local_cancel: Option<tokio::sync::watch::Sender<bool>>,
    local_models: Vec<settings::ModelOption>,
    local_models_task: Option<Task<()>>,
    _task: Option<Task<()>>,
    _catalog_task: Option<Task<()>>,
}

#[derive(Default)]
struct Hubs(HashMap<i64, Entity<AiHub>>);
impl Global for Hubs {}

/// The hub for a connection (created on first use). When the connection was
/// reopened (e.g. after editing its host or database) the cached hub is
/// pointed at the new session, so AI tools never query the old driver.
pub fn hub_for(session: Arc<Session>, cx: &mut App) -> Entity<AiHub> {
    let id = session.connection.id;
    if let Some(h) = cx.default_global::<Hubs>().0.get(&id).cloned() {
        if !Arc::ptr_eq(&h.read(cx).session, &session) {
            h.update(cx, |hub, cx| hub.replace_session(session, cx));
        }
        return h;
    }
    let hub = cx.new(|cx| AiHub::new(session, cx));
    cx.default_global::<Hubs>().0.insert(id, hub.clone());
    hub
}

pub fn db_type_of(session: &Session) -> String {
    session.driver.kind().as_str().to_string()
}

/// The assistant message once a request ends: the full reply, the error, or
/// whatever streamed before a stop ("Stopped." when nothing did).
fn final_assistant_content(result: &anyhow::Result<String>, stopped: bool, streamed: String) -> String {
    match result {
        Ok(text) if !stopped && !text.is_empty() => text.clone(),
        Err(e) if !stopped => format!("{e:#}"),
        _ if stopped && streamed.is_empty() => "Stopped.".into(),
        _ => streamed,
    }
}

fn branch_before_prompt(messages: &[StoredMessage], message_id: &str, chat_id: &str) -> Option<(Vec<StoredMessage>, String)> {
    let selected = messages.iter().position(|m| m.id == message_id)?;
    let prompt = messages[..=selected].iter().rposition(|m| m.role == "user")?;
    let mut history = messages[..prompt].to_vec();
    for m in &mut history {
        m.chat_id = chat_id.to_owned();
        m.id = random_id();
    }
    Some((history, messages[prompt].content.clone()))
}

/// `messageTextForHistory`: artifacts are summarised by the original; we
/// keep the plain text.
fn history_text(m: &StoredMessage) -> String {
    m.content.clone()
}

fn design_names(connection:i64) -> Vec<(&'static str, String, String)> {
    let Ok(store) = rexa_store::open_read_only() else { return vec![] };
    let workflows = store.workflow_names(connection).unwrap_or_default();
    let diagrams = store.diagram_names(connection).unwrap_or_default();
    workflows.into_iter().map(|(id,name)| ("workflow",id,name))
        .chain(diagrams.into_iter().map(|(id,name)| ("erd-designer",id,name))).collect()
}

fn dashboard_names(connection_id: i64) -> Vec<(String, String)> {
    rexa_store::open_read_only().and_then(|store| store.dashboard_names(connection_id)).unwrap_or_default()
}

impl AiHub {
    fn new(session: Arc<Session>, cx: &mut Context<Self>) -> Self {
        let connection_id = session.connection.id;
        let settings = settings::load();
        let chats = chat_store::list_chats(connection_id);
        let active = chats.first().map(|c| c.id.clone());
        let messages = active.as_deref().and_then(|id| chat_store::load_chat(connection_id, id)).map(|(_, m)| m).unwrap_or_default();
        let mut hub = AiHub {
            connection_id,
            session,
            settings,
            chats,
            active_chat_id: active,
            messages,
            designs: design_names(connection_id),
            dashboards: dashboard_names(connection_id),
            steps: Vec::new(),
            is_sending: false,
            is_loading: false,
            threads_loading: false,
            sending_since: None,
            last_elapsed: None,
            pending_approval: None,
            catalog: Vec::new(),
            current_provider: String::new(),
            current_model: String::new(),
            cancel: None,
            local_cancel: None,
            local_models: Vec::new(),
            local_models_task: None,
            _task: None,
            _catalog_task: None,
        };
        hub.auto_select_model();
        hub.load_catalog(cx);
        hub.refresh_local_models(cx);
        hub
    }

    /// `useAiMentionCatalog`.
    pub fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let driver = self.session.driver.clone();
        let db_type = db_type_of(&self.session);
        let task = rexa_core::runtime::spawn(async move { Ok(db_tools::load_catalog(driver, &db_type).await) });
        self._catalog_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(catalog) = task.await {
                this.update(cx, |this, cx| {
                    this.catalog = catalog;
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    /// Swap in a reopened session for this connection and reload its catalog.
    /// An in-flight request keeps the driver it started with.
    fn replace_session(&mut self, session: Arc<Session>, cx: &mut Context<Self>) {
        self.session = session;
        self.catalog.clear();
        self.load_catalog(cx);
        cx.notify();
    }

    pub fn models(&self) -> Vec<settings::ModelOption> {
        let mut models = settings::configured_models(&self.settings);
        models.extend(self.local_models.iter().cloned());
        models
    }

    pub fn local_models_loading(&self) -> bool {
        self.local_models_task.is_some()
    }

    pub fn refresh_local_models(&mut self, cx: &mut Context<Self>) {
        if self.local_models_loading() {
            return;
        }
        let task = rexa_core::runtime::spawn(async {
            let mut result = crate::agents_api::refresh_agent_providers().await;
            if result.error.is_some() {
                result = crate::agents_api::detect_agent_providers().await;
            }
            Ok(settings::local_cli_models(&result.providers))
        });
        self.local_models_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.local_models_task = None;
                if let Ok(models) = result {
                    this.local_models = models;
                    if !this.is_sending {
                        this.auto_select_model();
                    }
                }
                cx.notify();
            }).ok();
        }));
        cx.notify();
    }

    /// Auto-select the first actual model once settings load.
    fn auto_select_model(&mut self) {
        let models = self.models();
        if !self.current_provider.is_empty() && models.iter().any(|m| m.provider == self.current_provider && m.model == self.current_model) {
            return;
        }
        if let Some(first) = models.first() {
            self.current_provider = first.provider.clone();
            self.current_model = first.model.clone();
        } else {
            self.current_provider.clear();
            self.current_model.clear();
        }
    }

    pub fn reload_settings(&mut self, cx: &mut Context<Self>) {
        self.settings = settings::load();
        self.auto_select_model();
        cx.notify();
    }

    pub fn select_model(&mut self, provider: &str, model: &str, cx: &mut Context<Self>) {
        self.current_provider = provider.to_string();
        self.current_model = model.to_string();
        cx.notify();
    }

    pub fn selected_model_key(&self) -> Option<String> {
        (!self.current_provider.is_empty()).then(|| format!("{}:{}", self.current_provider, self.current_model))
    }

    pub fn load_chats(&mut self, cx: &mut Context<Self>) {
        self.chats = chat_store::list_chats(self.connection_id);
        if self.active_chat_id.is_none() {
            self.active_chat_id = self.chats.first().map(|c| c.id.clone());
            self.load_messages();
        }
        cx.notify();
    }

    fn load_messages(&mut self) {
        self.messages = self.active_chat_id.as_deref().and_then(|id| chat_store::load_chat(self.connection_id, id)).map(|(_, m)| m).unwrap_or_default();
    }

    pub fn active_title(&self) -> String {
        self.chats.iter().find(|c| Some(&c.id) == self.active_chat_id.as_ref()).map(|c| c.title.clone()).unwrap_or_else(|| "New Chat".into())
    }

    pub fn select_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.is_sending {
            self.stop(cx);
            self.persist_outgoing();
        }
        self.active_chat_id = Some(chat_id.to_string());
        self.load_messages();
        self.steps.clear();
        cx.notify();
    }

    pub fn start_new_chat(&mut self, cx: &mut Context<Self>) {
        if self.is_sending {
            self.stop(cx);
            self.persist_outgoing();
        }
        self.active_chat_id = Some(random_id());
        self.messages.clear();
        self.steps.clear();
        cx.notify();
    }

    /// Save the conversation that is about to be replaced. Stopping does not
    /// wait for the request's final callback (and dropping its task on switch
    /// cancels that callback), so the messages received so far must be stored
    /// before `select_chat`/`start_new_chat` swap them out.
    fn persist_outgoing(&self) {
        if let Some(id) = self.active_chat_id.clone() {
            // Drop the still-empty assistant placeholder: if this request's
            // callback is cancelled by the next send it would otherwise leave
            // a blank reply in the transcript.
            let messages: Vec<StoredMessage> = self.messages.iter().filter(|m| !(m.role == "assistant" && m.content.is_empty())).cloned().collect();
            self.persist(&id, &messages);
        }
    }

    /// Restore the selected turn on a separate branch. Never replay a tool or SQL statement.
    pub fn restore_prompt(&mut self, message_id: &str, cx: &mut Context<Self>) -> anyhow::Result<String> {
        anyhow::ensure!(!self.is_sending && self.pending_approval.is_none(), "Wait for the current response to finish.");
        let id = random_id();
        let (messages, prompt) = branch_before_prompt(&self.messages, message_id, &id)
            .ok_or_else(|| anyhow::anyhow!("This message has no prompt to restore."))?;
        if !messages.is_empty() {
            let title = format!("Branch · {}", self.active_title());
            chat_store::save_chat(self.connection_id, &id, &title, &messages)?;
            self.chats = chat_store::list_chats(self.connection_id);
        }
        self.active_chat_id = Some(id);
        self.messages = messages;
        self.steps.clear();
        self.last_elapsed = None;
        cx.notify();
        Ok(prompt)
    }

    pub fn remove_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) -> std::io::Result<()> {
        chat_store::delete_chat(self.connection_id, chat_id)?;
        self.chats.retain(|c| c.id != chat_id);
        if self.active_chat_id.as_deref() == Some(chat_id) {
            self.active_chat_id = Some(self.chats.first().map(|c| c.id.clone()).unwrap_or_else(random_id));
            self.load_messages();
            self.steps.clear();
        }
        cx.notify();
        Ok(())
    }

    fn persist(&self, chat_id: &str, messages: &[StoredMessage]) {
        let title = self.chats.iter().find(|c| c.id == chat_id && c.title.starts_with("Branch · "))
            .map(|c| c.title.clone()).unwrap_or_else(|| messages.iter().find(|m| m.role == "user").map(|m| m.content.chars().take(80).collect::<String>()).unwrap_or_else(|| "Chat".into()));
        if let Err(e) = chat_store::save_chat(self.connection_id, chat_id, &title, messages) {
            eprintln!("[ai-chat] could not save chat: {e}");
        }
    }

    pub fn elapsed_label(&self) -> String {
        let d = self.sending_since.map(|s| s.elapsed()).or(self.last_elapsed).unwrap_or_default();
        format!("{:.1}s", d.as_secs_f32())
    }

    /// `sendMessage(prompt, provider, model)`.
    pub fn send_message(&mut self, prompt: String, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let trimmed = prompt.trim().to_string();
        if trimmed.is_empty() || self.is_sending {
            return Ok(());
        }
        let provider = if self.current_provider.is_empty() {
            self.settings["providers"].as_object().and_then(|p| p.keys().next().cloned()).unwrap_or_else(|| "openai".into())
        } else {
            self.current_provider.clone()
        };
        let local_provider = provider.strip_prefix("cli:");
        let cfg = if local_provider.is_some() {
            anyhow::ensure!(
                self.local_models.iter().any(|m| m.provider == provider && m.model == self.current_model),
                "Refresh local CLIs and select an available model."
            );
            None
        } else {
            Some(settings::provider_config(&self.settings, &provider, &self.current_model)?)
        };
        let chat_id = self.active_chat_id.clone().unwrap_or_else(random_id);
        let history: Vec<(String, String)> =
            self.messages.iter().filter(|m| m.role == "user" || m.role == "assistant").filter(|m| !m.content.is_empty()).map(|m| (m.role.clone(), history_text(m))).collect();
        let user = StoredMessage { id: random_id(), chat_id: chat_id.clone(), role: "user".into(), content: trimmed.clone(), timestamp: now_ms(), meta_json: None };
        let assistant_id = random_id();
        // The request keeps its own copy of the conversation (like the
        // original's `persistAssistantMessage` closure), so its messages are
        // saved even when the user switches chats before it finishes.
        let mut own_messages = self.messages.clone();
        own_messages.push(user.clone());
        self.active_chat_id = Some(chat_id.clone());
        self.messages.push(user);
        self.messages.push(StoredMessage { id: assistant_id.clone(), chat_id: chat_id.clone(), role: "assistant".into(), content: String::new(), timestamp: now_ms(), meta_json: None });
        self.steps.clear();
        self.is_sending = true;
        self.sending_since = Some(Instant::now());
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());

        let session = self.session.clone();
        let permission_mode = settings::permission_mode(&self.settings);
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<AgentEvent>();
        let refresh_canvases = permission_mode == "schema_with_data";
        let run: std::pin::Pin<Box<dyn Future<Output = anyhow::Result<String>>>> = if let Some(cfg) = cfg {
            let db = DbCtx {
                driver: session.driver.clone(),
                db_type: db_type_of(&session),
                connection_name: Some(session.connection.name.clone()),
                default_namespace: Some(session.driver.kind().default_schema(&session.connection.connection_string)).filter(|s| !s.is_empty()),
                allow_read: true,
                allow_write: false,
                connection_id: Some(session.connection.id),
            };
            let req = ChatRequest {
                provider: cfg,
                permission_mode: permission_mode.to_string(),
                db,
                exa_api_key: settings::exa_api_key(&self.settings),
                schema_context: self.catalog.clone(),
                history,
                prompt: trimmed,
                ask_user: true,
            };
            Box::pin(rexa_core::runtime::spawn(agent::run_chat(req, tx, cancel.clone())))
        } else {
            let (stop, stop_rx) = tokio::sync::watch::channel(false);
            self.local_cancel = Some(stop);
            let mut mode = crate::app_modes::plan_mode();
            mode.allow_sql_read = permission_mode == "schema_with_data";
            if mode.allow_sql_read {
                mode.kind = "custom".into();
                mode.id = "studio-chat".into();
                mode.label = "Ask AI".into();
                mode.prompt_rules = "Use RexaDB tools only. You can run read-only SQL with run_sql. Never modify source data. When asked to create a dashboard, inspect the schema, explore the data with run_sql to find what is actually populated, then call create_dashboard. If it reports widget problems, fix those widgets and call it again. For requested local workflow drafts use create_workflow, and for requested ERD designs use create_erd. Include the exact saved name in **bold**. Only report success after it returns saved=true. Do not write files.".into();
                if let Some(modes) = &mut mode.maps_to_provider_mode {
                    modes.insert("claude-code".into(), "default".into());
                }
            }
            let req = AgentsChatRequest {
                studio_chat: true,
                provider: local_provider.unwrap_or_default().to_string(),
                model: Some(self.current_model.clone()).filter(|m| m != "default"),
                mode: None,
                app_mode: mode,
                prompt: trimmed,
                history,
                connection_id: session.connection.id,
                connection_string: String::new(),
                connection_name: session.connection.name.clone(),
                db_type: db_type_of(&session),
                schema_context: self.catalog.clone(),
                driver: session.driver.clone(),
            };
            let vault = rexa_core::credential_vault(cx);
            Box::pin(rexa_core::runtime::spawn(async move {
                let conn = session.connection.clone();
                let connection_string = tokio::task::spawn_blocking(move || {
                    rexa_store::resolve_credentials(&conn, vault.as_deref()).map(|c| c.connection_string)
                }).await??;
                if *stop_rx.borrow() {
                    return Ok(String::new());
                }
                run_local_chat(AgentsChatRequest { connection_string, ..req }, tx, stop_rx).await
            }))
        };
        self._task = Some(cx.spawn(async move |this, cx| {
            let mut streamed = String::new();
            while let Some(ev) = rx.next().await {
                if let AgentEvent::Delta(t) = &ev {
                    streamed.push_str(t);
                }
                let alive = this
                    .update(cx, |this, cx| {
                        if this.active_chat_id.as_deref() != Some(chat_id.as_str()) {
                            return;
                        }
                        match ev {
                            AgentEvent::Delta(t) => {
                                if let Some(m) = this.messages.iter_mut().find(|m| m.id == assistant_id) {
                                    m.content.push_str(&t);
                                }
                            }
                            AgentEvent::Step(s) => this.steps.push(s),
                            AgentEvent::Approval { id, questions } => this.pending_approval = Some((id, questions)),
                            AgentEvent::ToolStart { .. } | AgentEvent::ToolEnd { .. } => {}
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
            let result = run.await;
            this.update(cx, |this, cx| {
                if refresh_canvases {
                    this.designs = design_names(this.connection_id);
                    this.dashboards = dashboard_names(this.connection_id);
                    rexa_core::emit_studio(rexa_core::StudioEvent::WorkflowsChanged { connection_id: this.connection_id }, cx);
                    rexa_core::emit_studio(rexa_core::StudioEvent::DiagramsChanged { connection_id: this.connection_id }, cx);
                    rexa_core::emit_studio(rexa_core::StudioEvent::DashboardsChanged { connection_id: this.connection_id }, cx);
                }
                this.is_sending = false;
                this.last_elapsed = this.sending_since.take().map(|s| s.elapsed());
                this.cancel = None;
                this.local_cancel = None;
                let stopped = cancel.load(Ordering::Relaxed);
                let content = final_assistant_content(&result, stopped, streamed);
                // The request always saves its own conversation, even if the
                // user switched chats (or switched back) while it was running.
                own_messages.push(StoredMessage { id: assistant_id.clone(), chat_id: chat_id.clone(), role: "assistant".into(), content: content.clone(), timestamp: now_ms(), meta_json: None });
                this.persist(&chat_id, &own_messages);
                if this.active_chat_id.as_deref() == Some(chat_id.as_str()) {
                    if let Some(m) = this.messages.iter_mut().find(|m| m.id == assistant_id) {
                        m.content = content;
                    }
                }
                this.pending_approval = None;
                this.chats = chat_store::list_chats(this.connection_id);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
        Ok(())
    }

    /// `stopGeneration`.
    ///
    /// The request's final callback still runs and saves its messages.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        if let Some(stop) = &self.local_cancel {
            let _ = stop.send(true);
        }
        if let Some((id, _)) = self.pending_approval.take() {
            agent::resolve_pending_approval(&id, json!([]));
        }
        self.is_sending = false;
        self.last_elapsed = self.sending_since.take().map(|s| s.elapsed());
        cx.notify();
    }

    /// `handleApprovalSubmit`: resolve the tool, or send the answers as a message.
    pub fn submit_approval(&mut self, answers: Vec<Value>, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let answered: Vec<Value> = answers
            .into_iter()
            .filter(|a| a["selected"].as_array().is_some_and(|s| !s.is_empty()) || a["custom"].as_str().is_some_and(|c| !c.trim().is_empty()))
            .collect();
        if let Some((id, _)) = self.pending_approval.take() {
            agent::resolve_pending_approval(&id, Value::Array(answered));
            cx.notify();
            return Ok(());
        }
        if answered.is_empty() {
            return Ok(());
        }
        let formatted = answered
            .iter()
            .map(|a| {
                let mut parts: Vec<String> = a["selected"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
                if let Some(c) = a["custom"].as_str().map(str::trim).filter(|c| !c.is_empty()) {
                    parts.push(c.to_string());
                }
                format!("Q: {}\nA: {}", a["question"].as_str().unwrap_or(""), parts.join(", "))
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        self.send_message(format!("Approval answers:\n{formatted}"), cx)
    }

    /// `handlePromptBarSend`: typed text answers a pending tool approval.
    pub fn send_from_prompt_bar(&mut self, text: String, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return Ok(());
        }
        if let Some((id, questions)) = self.pending_approval.take() {
            if let Some(first) = questions.first() {
                let lower = trimmed.to_lowercase();
                let matched = first.options.iter().find(|o| lower.contains(&o.to_lowercase()));
                let answers = match matched {
                    Some(o) => json!([{"question": first.q, "type": first.kind, "selected": [o]}]),
                    None => json!([{"question": first.q, "type": first.kind, "selected": [], "custom": trimmed}]),
                };
                agent::resolve_pending_approval(&id, answers);
                cx.notify();
                return Ok(());
            }
        }
        self.send_message(trimmed, cx)
    }

    /// `handleConfirmPermissions`.
    pub fn set_permission_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        if let Err(e) = settings::save_permission_mode(mode) {
            rexa_ui::toast::error(format!("{e:#}"), cx);
        }
        self.reload_settings(cx);
    }
}

async fn run_local_chat(
    req: AgentsChatRequest,
    tx: futures::channel::mpsc::UnboundedSender<AgentEvent>,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<String> {
    let (events, mut incoming) = futures::channel::mpsc::unbounded::<AgentStreamEvent>();
    let consume = async move {
        let mut text = String::new();
        let mut error = None;
        let mut after_tool = false;
        while let Some(event) = incoming.next().await {
            let content = event.content.or(event.message).unwrap_or_default();
            match event.kind.as_str() {
                "text_delta" | "assistant_delta" => {
                    if after_tool && !text.is_empty() && !content.is_empty() {
                        text.push_str("\n\n");
                        let _ = tx.unbounded_send(AgentEvent::Delta("\n\n".into()));
                    }
                    after_tool = false;
                    text.push_str(&content);
                    let _ = tx.unbounded_send(AgentEvent::Delta(content));
                }
                "tool_start" => {
                    after_tool = true;
                    let label = event.label.unwrap_or_else(|| format!("Using {}", event.tool.as_deref().unwrap_or("tool")));
                    let _ = tx.unbounded_send(AgentEvent::Step(label));
                }
                "warning" => {
                    let _ = tx.unbounded_send(AgentEvent::Step(content));
                }
                "error" => error = Some(content),
                "done" | "assistant_done" if !content.is_empty() => text = content,
                _ => {}
            }
        }
        if let Some(error) = error {
            anyhow::bail!("{error}");
        }
        anyhow::ensure!(!text.trim().is_empty(), "The local CLI returned no response. Check its sign-in and usage limits.");
        Ok(text)
    };
    let (result, text) = futures::join!(stream_agents_chat(req, events, cancel), consume);
    result?;
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_starts_before_selected_turn_and_preserves_original() {
        let messages: Vec<_> = ["user", "assistant", "user", "assistant"].iter().enumerate()
            .map(|(i, role)| StoredMessage {
                id: i.to_string(), chat_id: "source".into(), role: role.to_string(),
                content: format!("text {i}"), timestamp: i as u64, meta_json: None,
            }).collect();
        for selected in ["2", "3"] {
            let (prior, prompt) = branch_before_prompt(&messages, selected, "new").unwrap();
            assert_eq!(prompt, "text 2");
            assert_eq!(prior.len(), 2);
            assert_eq!(prior[1].content, "text 1");
            assert!(prior.iter().all(|m| m.chat_id == "new"));
            assert_ne!(prior[0].id, messages[0].id);
        }
        assert_eq!(messages[0].chat_id, "source");
        assert!(branch_before_prompt(&messages, "1", "new").unwrap().0.is_empty());
        assert!(branch_before_prompt(&messages, "missing", "new").is_none());
    }

    #[test]
    fn final_content() {
        assert_eq!(final_assistant_content(&Ok("full".into()), false, "fu".into()), "full");
        assert_eq!(final_assistant_content(&Ok(String::new()), true, String::new()), "Stopped.");
        assert_eq!(final_assistant_content(&Ok("x".into()), true, "partial".into()), "partial");
        assert_eq!(final_assistant_content(&Err(anyhow::anyhow!("boom")), false, String::new()), "boom");
        assert_eq!(final_assistant_content(&Err(anyhow::anyhow!("boom")), true, "p".into()), "p");
    }
}
