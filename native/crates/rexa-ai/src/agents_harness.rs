//! Port of hooks/use-agent-harness.ts plus the thread bookkeeping of
//! app/studio/[id]/agents/AgentsClient.tsx: one [`AgentsHarness`] entity per
//! Agents window holds providers (detected CLIs), the active provider / mode /
//! app mode / model, threads, the loaded conversation, its work log and the
//! live stream.
//!
//! Persisted under the original localStorage keys (now `app_settings`, read
//! once from the WebKit store): `rexa-agent-threads-<cid>`,
//! `rexa-agent-chat-<cid>:<threadId>` (`{messages, workLog, savedAt}`),
//! `rexa-agent-provider-<cid>`, `rexa-agent-mode-<cid>-<provider>`,
//! `rexa-agent-app-mode(s)-<cid>`, `rexa-providers-cache`.

use crate::agents_chat::{stream_agents_chat, AgentsChatRequest};
use crate::app_modes::{self, RexaAgentAppMode};
use crate::chat_store::{now_ms, random_id};
use crate::db_tools::{self, CatalogTable};
use crate::provider_cache::{self, is_cache_fresh, is_cache_stale_usable, merge_cached_providers, CACHE_TTL_MS};
use crate::provider_types::{default_mode_id, rexadb_provider, static_models, AgentChatMessage, AgentModel, AgentProvider, AgentStreamEvent, AgentWorkLogEntry};
use crate::work_log::describe_tool_use;
use futures::StreamExt;
use gpui::{Context, Task};
use rexa_core::Session;
use rexa_settings::persist::{local_get, local_remove, local_set};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// `AgentThread`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentThread {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StoredThread {
    #[serde(default)]
    messages: Vec<AgentChatMessage>,
    #[serde(default)]
    work_log: Vec<AgentWorkLogEntry>,
    #[serde(default)]
    saved_at: u64,
}

fn threads_key(cid: i64) -> String {
    format!("rexa-agent-threads-{cid}")
}
pub fn chat_key(cid: i64, thread: &str) -> String {
    format!("rexa-agent-chat-{cid}:{thread}")
}
fn provider_key(cid: i64) -> String {
    format!("rexa-agent-provider-{cid}")
}
fn mode_key(cid: i64, provider: &str) -> String {
    format!("rexa-agent-mode-{cid}-{provider}")
}

pub fn load_threads(cid: i64) -> Vec<AgentThread> {
    local_get(&threads_key(cid)).and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default()
}

fn save_threads(cid: i64, threads: &[AgentThread]) {
    if let Ok(s) = serde_json::to_string(threads) {
        local_set(&threads_key(cid), &s).ok();
    }
}

fn read_stored(key: &str) -> Option<StoredThread> {
    serde_json::from_str(&local_get(key)?).ok()
}

/// `getThreadPreview`: last non-empty message, whitespace collapsed, 80 chars.
pub fn thread_preview(messages: &[AgentChatMessage]) -> Option<String> {
    messages.iter().rev().find_map(|m| {
        let c = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        (!c.is_empty()).then(|| if c.chars().count() > 80 { format!("{}…", c.chars().take(80).collect::<String>()) } else { c })
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SchemaStatus {
    Idle,
    Loading,
    Ready,
    Error,
}

pub struct AgentsHarness {
    pub connection_id: i64,
    pub session: Arc<Session>,
    pub db_type: String,
    pub providers: Vec<AgentProvider>,
    pub active_provider: String,
    pub selected_mode: String,
    pub selected_model: String,
    pub app_mode_id: String,
    pub app_modes: Vec<RexaAgentAppMode>,
    pub messages: Vec<AgentChatMessage>,
    pub work_log: Vec<AgentWorkLogEntry>,
    pub is_streaming: bool,
    pub streaming_started_at: Option<u64>,
    pub is_detecting: bool,
    pub threads: Vec<AgentThread>,
    pub active_thread: Option<String>,
    pub previews: HashMap<String, String>,
    pub schema_context: Vec<CatalogTable>,
    pub schema_status: SchemaStatus,
    loaded_thread_key: Option<String>,
    cancel: Option<tokio::sync::watch::Sender<bool>>,
    _stream: Option<Task<()>>,
    _detect: Option<Task<()>>,
    _schema: Option<Task<()>>,
}

impl AgentsHarness {
    pub fn new(session: Arc<Session>, cx: &mut Context<Self>) -> Self {
        let cid = session.connection.id;
        let db_type = session.driver.kind().as_str().to_string();
        let active_provider = local_get(&provider_key(cid)).filter(|s| !s.is_empty()).unwrap_or_else(|| "rexadb".into());
        let mut this = Self {
            connection_id: cid,
            session,
            db_type,
            providers: Vec::new(),
            active_provider,
            selected_mode: String::new(),
            selected_model: "claude-sonnet-4-20250514".into(),
            app_mode_id: app_modes::load_selected_app_mode_id(cid),
            app_modes: app_modes::list_app_modes(cid),
            messages: Vec::new(),
            work_log: Vec::new(),
            is_streaming: false,
            streaming_started_at: None,
            is_detecting: true,
            threads: Vec::new(),
            active_thread: None,
            previews: HashMap::new(),
            schema_context: Vec::new(),
            schema_status: SchemaStatus::Idle,
            loaded_thread_key: None,
            cancel: None,
            _stream: None,
            _detect: None,
            _schema: None,
        };
        this.load_thread_list();
        this.detect_providers(cx);
        this.load_schema(cx);
        this
    }

    // ---- threads (AgentsClient) ---------------------------------------------------------

    /// Load threads, backfill `providerId`, restore the most recent one.
    fn load_thread_list(&mut self) {
        let stored = load_threads(self.connection_id);
        let migrated: Vec<AgentThread> = stored.iter().cloned().map(|mut t| {
            if t.provider_id.is_none() {
                t.provider_id = Some("rexadb".into());
            }
            t
        }).collect();
        if migrated != stored {
            save_threads(self.connection_id, &migrated);
        }
        self.threads = migrated;
        self.refresh_previews();
        self.active_thread = self.threads.iter().max_by_key(|t| t.updated_at).map(|t| t.id.clone());
        if let Some(id) = self.active_thread.clone() {
            self.restore_thread_provider(&id);
            self.load_thread(&id);
        }
    }

    fn refresh_previews(&mut self) {
        let cid = self.connection_id;
        self.previews = self.threads.iter().filter_map(|t| Some((t.id.clone(), thread_preview(&read_stored(&chat_key(cid, &t.id))?.messages)?))).collect();
    }

    pub fn sorted_threads(&self) -> Vec<AgentThread> {
        let mut v = self.threads.clone();
        v.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        v
    }

    fn restore_thread_provider(&mut self, thread_id: &str) {
        if let Some(p) = self.threads.iter().find(|t| t.id == thread_id).and_then(|t| t.provider_id.clone()) {
            if p != self.active_provider {
                self.active_provider = p.clone();
                local_set(&provider_key(self.connection_id), &p).ok();
                self.sync_mode();
                self.sync_model();
            }
        }
    }

    /// `setActiveThread` + the load / provider-restore effects.
    pub fn select_thread(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.active_thread = id.clone();
        if let Some(id) = id {
            self.restore_thread_provider(&id);
            if !self.is_streaming {
                self.load_thread(&id);
            }
        }
        cx.notify();
    }

    /// `createThread`.
    pub fn create_thread(&mut self, cx: &mut Context<Self>) {
        let id = format!("thread-{}", now_ms());
        let thread = AgentThread { id: id.clone(), title: "New session".into(), updated_at: now_ms(), provider_id: Some(self.active_provider.clone()) };
        self.threads.insert(0, thread);
        save_threads(self.connection_id, &self.threads);
        self.active_thread = Some(id.clone());
        if !self.is_streaming {
            self.load_thread(&id);
        }
        cx.notify();
    }

    /// `deleteThread`.
    pub fn delete_thread(&mut self, id: &str, cx: &mut Context<Self>) {
        self.threads.retain(|t| t.id != id);
        save_threads(self.connection_id, &self.threads);
        local_remove(&chat_key(self.connection_id, id)).ok();
        self.previews.remove(id);
        if self.active_thread.as_deref() == Some(id) {
            self.active_thread = None;
            self.clear_messages(cx);
        }
        cx.notify();
    }

    /// `renameThread`.
    pub fn rename_thread(&mut self, id: &str, title: &str, cx: &mut Context<Self>) {
        let t = title.trim().chars().take(80).collect::<String>();
        for th in self.threads.iter_mut().filter(|th| th.id == id) {
            if !t.is_empty() {
                th.title = t.clone();
            }
            th.updated_at = now_ms();
        }
        save_threads(self.connection_id, &self.threads);
        cx.notify();
    }

    // ---- conversation storage (use-agent-harness) ------------------------------------------

    fn persist(&mut self, key: Option<String>) {
        let Some(key) = key else { return };
        if self.messages.is_empty() && self.work_log.is_empty() {
            return;
        }
        let stored = StoredThread { messages: self.messages.clone(), work_log: self.work_log.clone(), saved_at: now_ms() };
        if let Ok(s) = serde_json::to_string(&stored) {
            local_set(&key, &s).ok();
        }
        if let Some(tid) = key.rsplit(':').next() {
            if let Some(p) = thread_preview(&self.messages) {
                self.previews.insert(tid.to_string(), p);
            }
        }
    }

    /// `readStoredThread`: this connection's key, then the legacy `-0:` key.
    fn read_stored_thread(&self, thread_id: &str) -> (Vec<AgentChatMessage>, Vec<AgentWorkLogEntry>) {
        for key in [chat_key(self.connection_id, thread_id), chat_key(0, thread_id)] {
            if let Some(s) = read_stored(&key).filter(|s| !s.messages.is_empty()) {
                let wl = s.work_log.into_iter().map(|mut e| {
                    if e.status == "inProgress" {
                        e.status = "completed".into();
                    }
                    e
                });
                return (s.messages, wl.collect());
            }
        }
        (Vec::new(), Vec::new())
    }

    /// `loadThread`.
    pub fn load_thread(&mut self, thread_id: &str) {
        let key = chat_key(self.connection_id, thread_id);
        let prev = self.loaded_thread_key.clone();
        if prev.as_ref().is_some_and(|p| *p != key) {
            self.persist(prev.clone());
        }
        if prev.as_deref() == Some(key.as_str()) && !self.messages.is_empty() {
            self.persist(Some(key));
            return;
        }
        let (messages, work_log) = self.read_stored_thread(thread_id);
        if messages.is_empty() && !self.messages.is_empty() && (prev.as_deref() == Some(key.as_str()) || prev.is_none()) {
            self.loaded_thread_key = Some(key.clone());
            self.persist(Some(key));
            return;
        }
        self.loaded_thread_key = Some(key);
        self.messages = messages;
        self.work_log = work_log;
    }

    /// `clearMessages`.
    pub fn clear_messages(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.loaded_thread_key.take() {
            let stored = StoredThread { messages: self.messages.clone(), work_log: self.work_log.clone(), saved_at: now_ms() };
            if let Ok(s) = serde_json::to_string(&stored) {
                local_set(&prev, &s).ok();
            }
        }
        self.messages.clear();
        self.work_log.clear();
        cx.notify();
    }

    /// `revertToMessage`.
    pub fn revert_to_message(&mut self, message_id: &str, cx: &mut Context<Self>) {
        let Some(idx) = self.messages.iter().position(|m| m.id == message_id) else { return };
        let keep: Vec<String> = self.messages[..=idx].iter().map(|m| m.id.clone()).collect();
        self.messages.truncate(idx + 1);
        self.work_log.retain(|e| keep.contains(&e.turn_id));
        let key = self.loaded_thread_key.clone();
        self.persist(key);
        cx.notify();
    }

    // ---- providers / modes ---------------------------------------------------------------

    pub fn active_provider_meta(&self) -> Option<&AgentProvider> {
        self.providers.iter().find(|p| p.id == self.active_provider).or(self.providers.first())
    }

    /// `getProviderModels`.
    pub fn provider_models(&self, id: &str) -> Vec<AgentModel> {
        match self.providers.iter().find(|p| p.id == id).and_then(|p| p.models.clone()).filter(|m| !m.is_empty()) {
            Some(m) => m,
            None => static_models(id),
        }
    }

    pub fn active_modes(&self) -> Vec<crate::provider_types::AgentMode> {
        self.providers.iter().find(|p| p.id == self.active_provider).and_then(|p| p.modes.clone()).unwrap_or_default()
    }

    pub fn app_mode(&self) -> RexaAgentAppMode {
        app_modes::find_app_mode(&self.app_modes, Some(&self.app_mode_id))
    }

    /// The selected-mode effect: app-mode mapping, else stored, else default.
    fn sync_mode(&mut self) {
        let modes = self.active_modes();
        if let Some(mapped) = app_modes::resolve_provider_mode(&self.app_mode(), &self.active_provider) {
            if modes.iter().any(|m| m.id == mapped) {
                self.selected_mode = mapped;
                return;
            }
        }
        if modes.is_empty() {
            self.selected_mode.clear();
            return;
        }
        let stored = local_get(&mode_key(self.connection_id, &self.active_provider)).unwrap_or_default();
        self.selected_mode = if !stored.is_empty() && modes.iter().any(|m| m.id == stored) { stored } else { default_mode_id(&modes) };
    }

    /// The selected-model effect of AgentsClient.
    fn sync_model(&mut self) {
        let Some(models) = self.providers.iter().find(|p| p.id == self.active_provider).and_then(|p| p.models.clone()).filter(|m| !m.is_empty()) else { return };
        if models.iter().any(|m| m.id == self.selected_model) {
            return;
        }
        self.selected_model = models.iter().find(|m| m.default_flag()).unwrap_or(&models[0]).id.clone();
    }

    pub fn set_active_provider(&mut self, id: &str, cx: &mut Context<Self>) {
        self.active_provider = id.to_string();
        local_set(&provider_key(self.connection_id), id).ok();
        self.sync_mode();
        self.sync_model();
        cx.notify();
    }

    pub fn set_selected_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.selected_mode = mode.to_string();
        local_set(&mode_key(self.connection_id, &self.active_provider), mode).ok();
        cx.notify();
    }

    /// The composer's model for a request: only when it is one of the
    /// provider's models (a stale pick from another provider is not passed
    /// to a CLI as `--model`), and never the "default" placeholder.
    fn request_model(&self, provider: &str) -> Option<String> {
        let m = self.selected_model.trim();
        (!m.is_empty() && m != "default" && self.provider_models(provider).iter().any(|x| x.id == m)).then(|| m.to_string())
    }

    pub fn set_selected_model(&mut self, model: &str, cx: &mut Context<Self>) {
        self.selected_model = model.to_string();
        cx.notify();
    }

    pub fn set_app_mode_id(&mut self, id: &str, cx: &mut Context<Self>) {
        self.app_mode_id = id.to_string();
        app_modes::save_selected_app_mode_id(self.connection_id, id);
        if let Some(mapped) = app_modes::resolve_provider_mode(&self.app_mode(), &self.active_provider) {
            self.set_selected_mode(&mapped, cx);
        }
        self.sync_mode();
        cx.notify();
    }

    fn set_providers(&mut self, providers: Vec<AgentProvider>) {
        self.providers = providers;
        self.sync_mode();
        self.sync_model();
    }

    /// `detectProviders`: client cache (fresh → show + revalidate; stale →
    /// show + await), then the server-side detection.
    pub fn detect_providers(&mut self, cx: &mut Context<Self>) {
        let cached = provider_cache::read_providers_cache();
        let mut await_refresh = true;
        if let Some(c) = &cached {
            if is_cache_fresh(c, CACHE_TTL_MS) {
                self.set_providers(c.providers.clone());
                self.is_detecting = false;
                await_refresh = false;
            } else if is_cache_stale_usable(c) {
                self.set_providers(c.providers.clone());
                self.is_detecting = true;
            }
        }
        if await_refresh {
            self.is_detecting = true;
        }
        let cached_providers = cached.map(|c| c.providers);
        let task = rexa_core::runtime::spawn(async move { Ok(crate::agents_api::detect_agent_providers().await) });
        self._detect = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Ok(r) = result {
                    if !r.providers.is_empty() {
                        let merged = merge_cached_providers(r.providers, cached_providers.as_deref());
                        provider_cache::write_providers_cache(&merged);
                        this.set_providers(merged);
                    } else if let Some(e) = r.error {
                        eprintln!("Failed to detect agents: {e}");
                    }
                }
                if this.providers.is_empty() {
                    this.set_providers(vec![rexadb_provider()]);
                }
                this.is_detecting = false;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The schema-context effect (`fetchAllTablesWithColumns` → groupSchemaRows).
    fn load_schema(&mut self, cx: &mut Context<Self>) {
        if self.db_type == "redis" {
            self.schema_status = SchemaStatus::Ready;
            return;
        }
        self.schema_status = SchemaStatus::Loading;
        let driver = self.session.driver.clone();
        let db_type = self.db_type.clone();
        let task = rexa_core::runtime::spawn(async move { Ok(db_tools::load_catalog(driver, &db_type).await) });
        self._schema = Some(cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                match r {
                    Ok(c) => {
                        this.schema_context = c;
                        this.schema_status = SchemaStatus::Ready;
                    }
                    Err(_) => this.schema_status = SchemaStatus::Error,
                }
                cx.notify();
            })
            .ok();
        }));
    }

    // ---- sending ---------------------------------------------------------------------------

    /// AgentsClient `sendMessage` (thread title / provider bookkeeping) + the hook's `sendMessage`.
    pub fn send_message(&mut self, content: String, cx: &mut Context<Self>) {
        let trimmed = content.trim().to_string();
        if trimmed.is_empty() || self.is_streaming {
            return;
        }
        let provider = if self.active_provider.is_empty() { "rexadb".to_string() } else { self.active_provider.clone() };
        let cid = self.connection_id;
        if self.messages.is_empty() {
            match self.active_thread.clone() {
                None => {
                    let id = format!("thread-{}", now_ms());
                    self.active_thread = Some(id.clone());
                    self.threads.insert(0, AgentThread { id: id.clone(), title: content.chars().take(60).collect(), updated_at: now_ms(), provider_id: Some(provider.clone()) });
                    save_threads(cid, &self.threads);
                    self.load_thread(&id);
                }
                Some(active) => {
                    for t in self.threads.iter_mut().filter(|t| t.id == active) {
                        if t.title.starts_with("New session") || t.title == "New Chat" {
                            t.title = content.chars().take(60).collect();
                        }
                        t.updated_at = now_ms();
                        t.provider_id = Some(provider.clone());
                    }
                    save_threads(cid, &self.threads);
                }
            }
        } else if let Some(active) = self.active_thread.clone() {
            if self.threads.iter().find(|t| t.id == active).and_then(|t| t.provider_id.as_deref()) != Some(provider.as_str()) {
                for t in self.threads.iter_mut().filter(|t| t.id == active) {
                    t.provider_id = Some(provider.clone());
                    t.updated_at = now_ms();
                }
                save_threads(cid, &self.threads);
            }
        }
        if let (Some(t), None) = (&self.active_thread, &self.loaded_thread_key) {
            self.loaded_thread_key = Some(chat_key(cid, t));
        }

        let history: Vec<(String, String)> = {
            let h: Vec<_> = self.messages.iter().filter(|m| m.role == "user" || m.role == "assistant").map(|m| (m.role.clone(), m.content.clone())).collect();
            h[h.len().saturating_sub(20)..].to_vec()
        };
        self.messages.push(AgentChatMessage { id: random_id(), role: "user".into(), content: trimmed.clone(), provider: provider.clone(), timestamp: now_ms(), metadata: None });
        let turn_id = random_id();
        self.messages.push(AgentChatMessage { id: turn_id.clone(), role: "assistant".into(), content: String::new(), provider: provider.clone(), timestamp: now_ms(), metadata: None });
        self.is_streaming = true;
        let started = now_ms();
        self.streaming_started_at = Some(started);
        let key = self.loaded_thread_key.clone();
        self.persist(key);

        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        self.cancel = Some(cancel_tx);
        let session = self.session.clone();
        let vault = rexa_core::credential_vault(cx);
        let req_base = (
            provider.clone(),
            trimmed,
            history,
            Some(self.selected_mode.clone()).filter(|m| !m.is_empty()),
            self.request_model(&provider),
            self.app_mode(),
            self.db_type.clone(),
            self.schema_context.clone(),
        );
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<AgentStreamEvent>();
        let run = rexa_core::runtime::spawn(async move {
            let (provider, prompt, history, mode, model, app_mode, db_type, schema_context) = req_base;
            let conn = session.connection.clone();
            let connection_string = tokio::task::spawn_blocking(move || rexa_store::resolve_credentials(&conn, vault.as_deref()).map(|c| c.connection_string))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_else(|| session.connection.connection_string.clone());
            let req = AgentsChatRequest {
                studio_chat: false,
                provider,
                prompt,
                history,
                mode,
                model,
                app_mode,
                connection_id: session.connection.id,
                connection_string,
                connection_name: session.connection.name.clone(),
                db_type,
                schema_context,
                driver: session.driver.clone(),
            };
            stream_agents_chat(req, tx, cancel_rx).await
        });
        self._stream = Some(cx.spawn(async move |this, cx| {
            let mut full = String::new();
            while let Some(ev) = rx.next().await {
                let stop = this.update(cx, |this, cx| {
                    let done = this.apply_event(&turn_id, &mut full, ev);
                    cx.notify();
                    done
                });
                match stop {
                    Ok(true) | Err(_) => break,
                    Ok(false) => {}
                }
            }
            let result = run.await;
            this.update(cx, |this, cx| {
                let interrupted = this.cancel.as_ref().is_some_and(|c| *c.borrow());
                if let Err(e) = result {
                    if let Some(m) = this.messages.iter_mut().find(|m| m.id == turn_id) {
                        if m.content.is_empty() {
                            m.content = format!("Error: {e:#}");
                        }
                    }
                }
                this.settle_turn(&turn_id, started, interrupted);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn set_content(&mut self, turn_id: &str, content: &str) {
        if let Some(m) = self.messages.iter_mut().find(|m| m.id == turn_id) {
            m.content = content.to_string();
        }
    }

    /// One `data:` event of the stream. Returns true on `done`.
    fn apply_event(&mut self, turn_id: &str, full: &mut String, ev: AgentStreamEvent) -> bool {
        match ev.kind.as_str() {
            "studio_tags_changed" => {}
            "text_delta" | "assistant_delta" => {
                let delta = ev.content.or(ev.message).unwrap_or_default();
                if !delta.is_empty() {
                    full.push_str(&delta);
                    self.set_content(turn_id, full);
                }
            }
            "tool_start" => {
                let tool = ev.tool.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "tool".into());
                let described = describe_tool_use(&tool, ev.input.as_ref());
                let label = ev.label.clone().filter(|l| !l.is_empty()).unwrap_or(described.label.clone());
                let raw = ev.input.as_ref().map(|i| serde_json::to_string_pretty(i).unwrap_or_default()).or(ev.content.clone());
                if let Some(id) = &ev.tool_call_id {
                    if let Some(e) = self.work_log.iter_mut().find(|e| e.tool_call_id.as_ref() == Some(id) && e.status == "inProgress") {
                        e.title = Some(described.title);
                        e.label = label;
                        e.detail = described.detail;
                        e.command = described.command;
                        if e.raw.is_none() {
                            e.raw = raw;
                        }
                        return false;
                    }
                }
                self.work_log.push(AgentWorkLogEntry {
                    id: random_id(),
                    turn_id: turn_id.to_string(),
                    tool_call_id: ev.tool_call_id,
                    tool,
                    title: Some(described.title),
                    label,
                    detail: described.detail,
                    command: described.command,
                    raw,
                    status: "inProgress".into(),
                    created_at: now_ms(),
                });
            }
            "tool_output" => {
                let status = if ev.is_error == Some(true) { "failed" } else { "completed" };
                let by_id = ev.tool_call_id.as_ref().and_then(|id| self.work_log.iter().rposition(|e| e.tool_call_id.as_ref() == Some(id) && e.status == "inProgress"));
                let target = by_id.or_else(|| self.work_log.iter().rposition(|e| e.turn_id == turn_id && e.status == "inProgress"));
                if let Some(i) = target {
                    self.work_log[i].status = status.into();
                }
                if ev.is_error == Some(true) {
                    if let Some(out) = ev.output.filter(|o| !o.is_empty()) {
                        full.push_str(&format!("\n\n**Error:** {out}"));
                        self.set_content(turn_id, full);
                    }
                }
            }
            "error" => {
                let msg = ev.content.or(ev.message).unwrap_or_else(|| "Unknown error".into());
                full.push_str(&format!("\n\n**Error:** {msg}"));
                for e in self.work_log.iter_mut().filter(|e| e.turn_id == turn_id && e.status == "inProgress") {
                    e.status = "failed".into();
                }
                self.set_content(turn_id, full);
            }
            "done" | "assistant_done" => {
                if let Some(c) = ev.content.or(ev.message).filter(|c| !c.is_empty() && c != full) {
                    *full = c;
                    self.set_content(turn_id, full);
                }
                return true;
            }
            _ => {}
        }
        false
    }

    /// `settleTurn` + the stream-end work-log settling + `finally`.
    fn settle_turn(&mut self, turn_id: &str, started: u64, interrupted: bool) {
        let to = if interrupted { "failed" } else { "completed" };
        for e in self.work_log.iter_mut().filter(|e| e.turn_id == turn_id && e.status == "inProgress") {
            e.status = to.into();
        }
        if let Some(m) = self.messages.iter_mut().find(|m| m.id == turn_id) {
            let meta = m.metadata.get_or_insert_with(Default::default);
            meta.insert("durationMs".into(), json!(now_ms().saturating_sub(started)));
            meta.insert("interrupted".into(), Value::Bool(interrupted));
        }
        self.is_streaming = false;
        self.streaming_started_at = None;
        self.cancel = None;
        let key = self.loaded_thread_key.clone();
        self.persist(key);
        self.load_deferred_thread();
    }

    /// AgentsClient re-runs its load effect when `isStreaming` turns false: a
    /// thread selected (or created) mid-reply is loaded once the reply ends,
    /// so the next message goes to — and is saved under — that thread.
    fn load_deferred_thread(&mut self) {
        if let Some(id) = deferred_thread(self.connection_id, self.active_thread.as_deref(), self.loaded_thread_key.as_deref()) {
            self.load_thread(&id);
        }
    }

    /// `stopStreaming`.
    pub fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.cancel {
            c.send(true).ok();
        }
        self.is_streaming = false;
        // Save the stopped turn under its thread, then switch to a thread
        // selected meanwhile (the turn's late `settle_turn` then only touches
        // messages that are no longer shown).
        let key = self.loaded_thread_key.clone();
        self.persist(key);
        self.load_deferred_thread();
        cx.notify();
    }
}

/// The active thread when it is not the one whose messages are loaded.
fn deferred_thread(connection_id: i64, active: Option<&str>, loaded_key: Option<&str>) -> Option<String> {
    let active = active?;
    (loaded_key != Some(chat_key(connection_id, active).as_str())).then(|| active.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_thread_load() {
        let a = chat_key(1, "thread-a");
        assert_eq!(deferred_thread(1, Some("thread-b"), Some(&a)).as_deref(), Some("thread-b"));
        assert_eq!(deferred_thread(1, Some("thread-a"), Some(&a)), None);
        assert_eq!(deferred_thread(1, None, Some(&a)), None);
        assert_eq!(deferred_thread(1, Some("thread-b"), None).as_deref(), Some("thread-b"));
    }

    #[test]
    fn preview_and_shapes() {
        let m = |c: &str| AgentChatMessage { content: c.into(), ..Default::default() };
        assert_eq!(thread_preview(&[m("first"), m("  a \n b  "), m("")]).as_deref(), Some("a b"));
        let t: Vec<AgentThread> = serde_json::from_str(r#"[{"id":"thread-1","title":"x","updatedAt":3}]"#).unwrap();
        assert!(t[0].provider_id.is_none());
        let s: StoredThread = serde_json::from_str(r#"{"messages":[{"id":"a","role":"user","content":"hi","provider":"rexadb","timestamp":1}],"workLog":[],"savedAt":2}"#).unwrap();
        assert_eq!(s.messages.len(), 1);
        assert_eq!(chat_key(3, "t"), "rexa-agent-chat-3:t");
    }
}
