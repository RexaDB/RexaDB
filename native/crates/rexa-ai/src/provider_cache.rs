//! Port of lib/agents/provider-cache.ts (client cache under the
//! `rexa-providers-cache` localStorage key, now `app_settings`; freshness
//! checks; `mergeCachedProviders`) and lib/agents/provider-cache-server.ts
//! (the sidecar's `~/.cache/rexadb/providers-cache.json`, same file).

use crate::chat_store::now_ms;
use crate::provider_types::AgentProvider;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

pub const CACHE_KEY: &str = "rexa-providers-cache";
pub const CACHE_TTL_MS: u64 = 5 * 60 * 1000;
pub const STALE_WHILE_REVALIDATE_MS: u64 = 30 * 60 * 1000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersCachePayload {
    pub providers: Vec<AgentProvider>,
    pub cached_at: u64,
}

pub fn is_cache_fresh(p: &ProvidersCachePayload, ttl: u64) -> bool {
    now_ms().saturating_sub(p.cached_at) < ttl
}

pub fn is_cache_stale_usable(p: &ProvidersCachePayload) -> bool {
    now_ms().saturating_sub(p.cached_at) < STALE_WHILE_REVALIDATE_MS
}

fn parse(raw: &str) -> Option<ProvidersCachePayload> {
    serde_json::from_str(raw).ok()
}

// ---- client (app_settings) ---------------------------------------------------------

pub fn read_providers_cache() -> Option<ProvidersCachePayload> {
    parse(&rexa_settings::persist::local_get(CACHE_KEY)?)
}

pub fn write_providers_cache(providers: &[AgentProvider]) {
    let payload = ProvidersCachePayload { providers: providers.to_vec(), cached_at: now_ms() };
    if let Ok(s) = serde_json::to_string(&payload) {
        rexa_settings::persist::local_set(CACHE_KEY, &s).ok();
    }
}

/// `mergeCachedProviders`: keep cached models when the live probe came back
/// empty, and append cached models the live list lacks.
pub fn merge_cached_providers(live: Vec<AgentProvider>, cached: Option<&[AgentProvider]>) -> Vec<AgentProvider> {
    let Some(cached) = cached.filter(|c| !c.is_empty()) else { return live };
    live.into_iter()
        .map(|mut p| {
            let Some(c) = cached.iter().find(|c| c.id == p.id) else { return p };
            let live_models = p.models.clone().unwrap_or_default();
            let cached_models = c.models.clone().unwrap_or_default();
            if live_models.is_empty() && !cached_models.is_empty() {
                p.models = Some(cached_models);
                if p.modes.as_ref().is_none_or(|m| m.is_empty()) {
                    p.modes = c.modes.clone();
                }
                return p;
            }
            if cached_models.len() > live_models.len() {
                let missing: Vec<_> = cached_models.into_iter().filter(|m| !live_models.iter().any(|l| l.id == m.id)).collect();
                if !missing.is_empty() {
                    let mut all = live_models;
                    all.extend(missing);
                    p.models = Some(all);
                }
            }
            p
        })
        .collect()
}

// ---- server file cache ---------------------------------------------------------------

fn cache_path() -> PathBuf {
    let candidates: Vec<PathBuf> = [
        std::env::var("XDG_CACHE_HOME").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(|x| PathBuf::from(x).join("rexadb")),
        Some(PathBuf::from(crate::cli_path::home_dir()).join(".cache").join("rexadb")),
        Some(std::env::temp_dir().join("rexadb-cache")),
    ]
    .into_iter()
    .flatten()
    .collect();
    for dir in candidates {
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir.join("providers-cache.json");
        }
    }
    std::env::temp_dir().join("rexadb-providers-cache.json")
}

static MEMORY: Mutex<Option<ProvidersCachePayload>> = Mutex::new(None);

pub fn read_server_provider_cache() -> Option<ProvidersCachePayload> {
    if let Some(m) = MEMORY.lock().unwrap().clone() {
        return Some(m);
    }
    let data = parse(&std::fs::read_to_string(cache_path()).ok()?)?;
    *MEMORY.lock().unwrap() = Some(data.clone());
    Some(data)
}

pub fn write_server_provider_cache(providers: &[AgentProvider]) {
    let payload = ProvidersCachePayload { providers: providers.to_vec(), cached_at: now_ms() };
    *MEMORY.lock().unwrap() = Some(payload.clone());
    if let Ok(s) = serde_json::to_string_pretty(&payload) {
        std::fs::write(cache_path(), s).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_types::AgentModel;

    fn p(id: &str, models: &[&str]) -> AgentProvider {
        AgentProvider { id: id.into(), name: id.into(), status: "installed".into(), models: Some(models.iter().map(|m| AgentModel::new(m, m)).collect()), ..Default::default() }
    }

    #[test]
    fn merge() {
        let merged = merge_cached_providers(vec![p("a", &[]), p("b", &["x"])], Some(&[p("a", &["m"]), p("b", &["x", "y"])]));
        assert_eq!(merged[0].models.as_ref().unwrap()[0].id, "m");
        assert_eq!(merged[1].models.as_ref().unwrap().len(), 2);
        let raw = r#"{"providers":[{"id":"codex","name":"Codex","icon":"Code","available":true,"status":"installed","description":"d","binaryPath":"/x"}],"cachedAt":5}"#;
        assert_eq!(parse(raw).unwrap().providers[0].binary_path.as_deref(), Some("/x"));
    }
}
