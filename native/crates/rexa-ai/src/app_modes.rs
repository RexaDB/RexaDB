//! Port of lib/agents/app-modes.ts: RexaDB's own Plan / Build (and custom)
//! agent modes — SQL permissions, prompt rules and the CLI mode each maps to.
//! Custom modes and the selection live under the original localStorage keys
//! (`rexa-agent-app-modes-<id>`, `rexa-agent-app-mode-<id>`), now in `app_settings`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RexaAgentAppMode {
    pub id: String,
    pub label: String,
    /// "plan" | "build" | "custom"
    #[serde(default = "plan_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "yes")]
    pub allow_sql_read: bool,
    #[serde(default)]
    pub allow_sql_write: bool,
    pub prompt_rules: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maps_to_provider_mode: Option<BTreeMap<String, String>>,
}

fn plan_kind() -> String {
    "plan".into()
}
fn yes() -> bool {
    true
}

fn maps(pairs: &[(&str, &str)]) -> Option<BTreeMap<String, String>> {
    Some(pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect())
}

pub const PLAN_ID: &str = "rexadb-plan";
pub const BUILD_ID: &str = "rexadb-build";

/// `REXADB_PLAN_MODE`.
pub fn plan_mode() -> RexaAgentAppMode {
    RexaAgentAppMode {
        id: PLAN_ID.into(),
        label: "Plan".into(),
        kind: "plan".into(),
        description: Some("Inspect and propose changes; no mutating SQL".into()),
        allow_sql_read: true,
        allow_sql_write: false,
        prompt_rules: [
            "You are in RexaDB PLAN mode.",
            "You may inspect the live database with tools (list tables, schema, read-only queries).",
            "You must NOT execute INSERT/UPDATE/DELETE/DDL or any mutating SQL.",
            "When proposing schema changes, ALWAYS emit a fenced ```schema-plan block (language tag must be schema-plan, NOT json) so the UI can render a green/red table gateway.",
            "Exact shape:",
            "```schema-plan",
            "{",
            "  \"title\": \"Short title\",",
            "  \"mode\": \"plan\",",
            "  \"tables\": [",
            "    {",
            "      \"schema\": \"public\",",
            "      \"table\": \"users\",",
            "      \"action\": \"alter\",",
            "      \"columns\": [",
            "        { \"name\": \"id\", \"type\": \"uuid\", \"change\": \"unchanged\" },",
            "        { \"name\": \"display_name\", \"type\": \"text\", \"change\": \"added\" },",
            "        { \"name\": \"legacy_flag\", \"type\": \"boolean\", \"change\": \"removed\" }",
            "      ]",
            "    }",
            "  ],",
            "  \"applySql\": \"ALTER TABLE ...\"",
            "}",
            "```",
            "change must be one of: added | removed | unchanged | modified.",
            "Do not put the plan in a ```json fence — use ```schema-plan.",
            "Optional applySql is for later — do not run it in plan mode.",
        ]
        .join("\n"),
        maps_to_provider_mode: maps(&[("opencode", "plan"), ("claude-code", "plan"), ("codex", "read-only"), ("grok-build", "plan"), ("fx", "default")]),
    }
}

/// `REXADB_BUILD_MODE`.
pub fn build_mode() -> RexaAgentAppMode {
    RexaAgentAppMode {
        id: BUILD_ID.into(),
        label: "Build".into(),
        kind: "build".into(),
        description: Some("Inspect and run SQL against the connected database".into()),
        allow_sql_read: true,
        allow_sql_write: true,
        prompt_rules: [
            "You are in RexaDB BUILD mode.",
            "You may inspect the live database and run SQL (including writes) via tools when appropriate.",
            "Prefer confirming destructive DDL with the user before running it.",
            "For schema change proposals, still prefer a ```schema-plan block so the UI can show added/removed columns.",
        ]
        .join("\n"),
        maps_to_provider_mode: maps(&[("opencode", "build"), ("claude-code", "acceptEdits"), ("codex", "workspace-write"), ("grok-build", "default"), ("fx", "auto")]),
    }
}

pub fn builtin_app_modes() -> Vec<RexaAgentAppMode> {
    vec![plan_mode(), build_mode()]
}

fn custom_key(connection_id: i64) -> String {
    format!("rexa-agent-app-modes-{connection_id}")
}

fn selection_key(connection_id: i64) -> String {
    format!("rexa-agent-app-mode-{connection_id}")
}

pub fn parse_custom_modes(raw: &str) -> Vec<RexaAgentAppMode> {
    serde_json::from_str::<Vec<Value>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m["id"].is_string() && m["label"].is_string() && m["promptRules"].is_string())
        .filter_map(|m| serde_json::from_value(m).ok())
        .collect()
}

pub fn load_custom_app_modes(connection_id: i64) -> Vec<RexaAgentAppMode> {
    rexa_settings::persist::local_get(&custom_key(connection_id)).map(|r| parse_custom_modes(&r)).unwrap_or_default()
}

pub fn save_custom_app_modes(connection_id: i64, modes: &[RexaAgentAppMode]) -> anyhow::Result<()> {
    rexa_settings::persist::local_set(&custom_key(connection_id), &serde_json::to_string(modes)?)
}

/// `listAppModes`.
pub fn list_app_modes(connection_id: i64) -> Vec<RexaAgentAppMode> {
    let mut v = builtin_app_modes();
    v.extend(load_custom_app_modes(connection_id));
    v
}

/// `getAppMode`: the mode by id, else Plan.
pub fn find_app_mode(modes: &[RexaAgentAppMode], id: Option<&str>) -> RexaAgentAppMode {
    id.and_then(|id| modes.iter().find(|m| m.id == id)).cloned().unwrap_or_else(plan_mode)
}

pub fn load_selected_app_mode_id(connection_id: i64) -> String {
    rexa_settings::persist::local_get(&selection_key(connection_id)).filter(|s| !s.is_empty()).unwrap_or_else(|| PLAN_ID.into())
}

pub fn save_selected_app_mode_id(connection_id: i64, id: &str) {
    rexa_settings::persist::local_set(&selection_key(connection_id), id).ok();
}

/// `resolveProviderModeForAppMode`.
pub fn resolve_provider_mode(mode: &RexaAgentAppMode, provider: &str) -> Option<String> {
    mode.maps_to_provider_mode.as_ref()?.get(provider).cloned()
}

/// The server's `resolvedAppMode` normalisation of the request's `appMode`.
pub fn normalize(mode: &RexaAgentAppMode) -> RexaAgentAppMode {
    let mut m = mode.clone();
    if m.kind != "build" && m.kind != "custom" {
        m.kind = "plan".into();
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        let raw = r#"[{"id":"x","label":"X","promptRules":"r","allowSqlWrite":true},{"id":"bad"}]"#;
        let c = parse_custom_modes(raw);
        assert_eq!(c.len(), 1);
        assert!(c[0].allow_sql_read && c[0].allow_sql_write);
        assert_eq!(find_app_mode(&builtin_app_modes(), Some("nope")).id, PLAN_ID);
        assert_eq!(resolve_provider_mode(&build_mode(), "codex").as_deref(), Some("workspace-write"));
        assert_eq!(serde_json::to_value(plan_mode()).unwrap()["allowSqlRead"], true);
    }
}
