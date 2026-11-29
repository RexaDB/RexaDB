//! Port of server/agents-api.ts (`createProviderDiscoveryEffects`): the
//! `/api/agents/detect` and `/api/agents/models/:id` logic, run in-process on
//! the I/O runtime instead of the sidecar. Probes every CLI (path, login,
//! models, modes) and keeps the result in the server provider cache
//! (fresh 30 s, stale-but-usable 5 min, background refresh de-duplicated).

use crate::chat_store::now_ms;
use crate::detect_providers::{detect_provider, detect_providers};
use crate::list_provider_models::list_provider_models;
use crate::list_provider_modes::list_provider_modes;
use crate::provider_cache::{merge_cached_providers, read_server_provider_cache, write_server_provider_cache};
use crate::provider_types::{AgentModel, AgentProvider};
use std::sync::atomic::{AtomicBool, Ordering};

const FRESH_MS: u64 = 30_000;
const STALE_MS: u64 = 5 * 60_000;

static REFRESHING: AtomicBool = AtomicBool::new(false);

/// `probeProviders`.
pub async fn probe_providers() -> Vec<AgentProvider> {
    let providers = detect_providers().await;
    futures::future::join_all(providers.into_iter().map(|mut p| async move {
        let bin = p.binary_path.clone();
        let (models, modes) = futures::join!(list_provider_models(&p.id, bin.as_deref()), list_provider_modes(&p.id, bin.as_deref()));
        p.models = Some(models);
        p.modes = Some(modes);
        p
    }))
    .await
}

/// `refreshProvidersCache` (one in flight at a time; `None` when another run owns it).
pub async fn refresh_providers_cache() -> Option<Vec<AgentProvider>> {
    if REFRESHING.swap(true, Ordering::SeqCst) {
        return None;
    }
    let previous = read_server_provider_cache();
    let live = probe_providers().await;
    let merged = merge_cached_providers(live, previous.as_ref().map(|p| p.providers.as_slice()));
    write_server_provider_cache(&merged);
    REFRESHING.store(false, Ordering::SeqCst);
    Some(merged)
}

fn refresh_in_background() {
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn(async {
            refresh_providers_cache().await;
        });
    }
}

#[derive(Clone, Debug, Default)]
pub struct DetectResult {
    pub providers: Vec<AgentProvider>,
    pub cached: bool,
    pub stale: bool,
    pub error: Option<String>,
}

/// `detectEffect` (`GET /api/agents/detect`).
pub async fn detect_agent_providers() -> DetectResult {
    let cached = read_server_provider_cache();
    let now = now_ms();
    if let Some(c) = &cached {
        let age = now.saturating_sub(c.cached_at);
        if age < FRESH_MS {
            return DetectResult { providers: c.providers.clone(), cached: true, ..Default::default() };
        }
        if age < STALE_MS || !c.providers.is_empty() {
            refresh_in_background();
            return DetectResult { providers: c.providers.clone(), cached: true, stale: true, error: None };
        }
    }
    if let Some(r) = refresh_providers_cache().await.filter(|r| !r.is_empty()) {
        return DetectResult { providers: r, ..Default::default() };
    }
    let providers = probe_providers().await;
    write_server_provider_cache(&providers);
    DetectResult { providers, ..Default::default() }
}

/// `refreshAgentProvidersEffect` (`?refresh=1`).
pub async fn refresh_agent_providers() -> DetectResult {
    match refresh_providers_cache().await {
        Some(p) => DetectResult { providers: p, ..Default::default() },
        None => DetectResult { error: Some("Could not refresh local CLI providers.".into()), ..Default::default() },
    }
}

/// `modelsEffect` (`GET /api/agents/models/:providerId`).
pub async fn list_agent_provider_models(provider_id: &str) -> Vec<AgentModel> {
    if let Some(hit) = read_server_provider_cache().and_then(|c| c.providers.into_iter().find(|p| p.id == provider_id)) {
        if let Some(models) = hit.models.filter(|m| !m.is_empty()) {
            return models;
        }
    }
    let p = detect_provider(provider_id, None).await;
    list_provider_models(provider_id, p.binary_path.as_deref()).await
}
