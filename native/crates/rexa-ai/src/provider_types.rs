//! Port of lib/agents/provider-types.ts: the Agents window's provider, model,
//! mode, message, stream-event and work-log shapes (serde camelCase so the
//! JSON matches what the old app keeps in `rexa-agent-chat-*` /
//! `rexa-providers-cache`), plus `AGENT_PROVIDER_META`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `AgentProviderId`.
pub const PROVIDER_IDS: [&str; 8] = ["rexadb", "claude-code", "opencode", "codex", "grok-build", "cursor", "fx", "pi"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentModel {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_legacy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_custom: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_provider: Option<String>,
}

impl AgentModel {
    pub fn new(id: &str, label: &str) -> Self {
        Self { id: id.into(), label: label.into(), ..Default::default() }
    }
    pub fn legacy(&self) -> bool {
        self.is_legacy == Some(true)
    }
    pub fn default_flag(&self) -> bool {
        self.is_default == Some(true)
    }
}

/// `AgentMode`: `id` is the value passed to the CLI.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentMode {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_custom: Option<bool>,
}

impl AgentMode {
    pub fn custom(&self) -> bool {
        self.is_custom == Some(true)
    }
}

/// `defaultModeId`.
pub fn default_mode_id(modes: &[AgentMode]) -> String {
    modes.iter().find(|m| m.is_default == Some(true)).or(modes.first()).map(|m| m.id.clone()).unwrap_or_default()
}

/// `AgentProvider`. `status`: "installed" | "not-installed" | "auth-required" | "error".
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProvider {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub available: bool,
    pub status: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<AgentModel>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<AgentMode>>,
}

/// `AgentChatMessage`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatMessage {
    pub id: String,
    /// "user" | "assistant" | "system" | "tool"
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub timestamp: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
}

impl AgentChatMessage {
    pub fn duration_ms(&self) -> Option<f64> {
        self.metadata.as_ref()?.get("durationMs")?.as_f64()
    }
    pub fn interrupted(&self) -> bool {
        self.metadata.as_ref().and_then(|m| m.get("interrupted")).and_then(Value::as_bool) == Some(true)
    }
}

/// `AgentStreamEvent` (the `data:` payloads of `/api/agents/chat/stream`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentStreamEvent {
    /// text_delta | assistant_delta | tool_start | tool_output | error | done | assistant_done | studio_tags_changed
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<i64>,
}

impl AgentStreamEvent {
    pub fn new(kind: &str) -> Self {
        Self { kind: kind.into(), ..Default::default() }
    }
    pub fn text(content: impl Into<String>) -> Self {
        Self { content: Some(content.into()), ..Self::new("text_delta") }
    }
    pub fn error(content: impl Into<String>) -> Self {
        Self { content: Some(content.into()), ..Self::new("error") }
    }
    pub fn done() -> Self {
        Self::new("done")
    }
    pub fn tool_start(tool: impl Into<String>, id: Option<String>, input: Option<Value>, label: Option<String>) -> Self {
        Self { tool: Some(tool.into()), tool_call_id: id, input, label, ..Self::new("tool_start") }
    }
    pub fn tool_output(id: Option<String>, is_error: bool, output: impl Into<String>) -> Self {
        Self { tool_call_id: id, is_error: Some(is_error), output: Some(output.into()), ..Self::new("tool_output") }
    }
}

/// `AgentWorkLogEntry`. `status`: "inProgress" | "completed" | "failed".
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentWorkLogEntry {
    pub id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    pub status: String,
    #[serde(default)]
    pub created_at: u64,
}

pub struct ProviderMeta {
    pub name: &'static str,
    pub icon: &'static str,
    pub description: &'static str,
    pub binaries: &'static [&'static str],
}

/// `AGENT_PROVIDER_META` (minus models, see [`static_models`]).
pub fn provider_meta(id: &str) -> Option<ProviderMeta> {
    Some(match id {
        "rexadb" => ProviderMeta { name: "RexaDB Agent", icon: "Bot", description: "Built-in AI agent with database tools", binaries: &[] },
        "claude-code" => ProviderMeta { name: "Claude Code", icon: "Sparkles", description: "Anthropic's Claude Code CLI", binaries: &["claude"] },
        "opencode" => ProviderMeta { name: "OpenCode", icon: "Terminal", description: "OpenCode CLI agent", binaries: &["opencode"] },
        "codex" => ProviderMeta { name: "Codex", icon: "Code", description: "OpenAI Codex CLI", binaries: &["codex"] },
        "grok-build" => ProviderMeta { name: "Grok Build", icon: "Zap", description: "xAI Grok Build CLI", binaries: &["grok"] },
        "cursor" => ProviderMeta { name: "Cursor", icon: "Box", description: "Cursor Agent CLI", binaries: &["cursor-agent"] },
        "fx" => ProviderMeta { name: "fx", icon: "Zap", description: "fx CLI agent", binaries: &["fx"] },
        "pi" => ProviderMeta { name: "pi", icon: "Brain", description: "pi coding agent", binaries: &["pi"] },
        _ => return None,
    })
}

/// t3code's CURRENT_CLAUDE_MODELS.
const CURRENT_CLAUDE_MODELS: [&str; 3] = ["claude-fable-5", "claude-opus-5", "claude-sonnet-5"];
/// t3code's CURRENT_CODEX_MODELS.
pub const CURRENT_CODEX_MODELS: [&str; 3] = ["gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol"];

fn m(id: &str, label: &str) -> AgentModel {
    AgentModel::new(id, label)
}

fn with_desc(mut model: AgentModel, d: &str) -> AgentModel {
    model.description = Some(d.into());
    model
}

/// The static model list of `AGENT_PROVIDER_META[id].models`.
pub fn static_models(id: &str) -> Vec<AgentModel> {
    match id {
        "rexadb" => vec![
            m("claude-sonnet-4-20250514", "Claude Sonnet 4"),
            m("claude-3-5-sonnet-20241022", "Claude 3.5 Sonnet"),
            m("gpt-4o", "GPT-4o"),
            m("gpt-4o-mini", "GPT-4o Mini"),
            m("gemini-2.0-flash", "Gemini 2.0 Flash"),
        ],
        "claude-code" => [
            ("claude-fable-5", "Claude Fable 5", false),
            ("claude-opus-5", "Claude Opus 5", false),
            ("claude-opus-4-8", "Claude Opus 4.8", true),
            ("claude-opus-4-7", "Claude Opus 4.7", true),
            ("claude-opus-4-6", "Claude Opus 4.6", true),
            ("claude-opus-4-5", "Claude Opus 4.5", true),
            ("claude-sonnet-5", "Claude Sonnet 5", false),
            ("claude-sonnet-4-6", "Claude Sonnet 4.6", true),
            ("claude-haiku-4-5", "Claude Haiku 4.5", true),
        ]
        .into_iter()
        .map(|(id, label, legacy)| AgentModel { is_legacy: Some(!CURRENT_CLAUDE_MODELS.contains(&id) || legacy), ..m(id, label) })
        .collect(),
        "opencode" => vec![
            m("anthropic/claude-sonnet-4", "Claude Sonnet 4"),
            m("anthropic/claude-3.5-sonnet", "Claude 3.5 Sonnet"),
            m("openai/gpt-4o", "GPT-4o"),
            m("google/gemini-2.0-flash", "Gemini 2.0 Flash"),
            with_desc(m("default", "Default"), "Use OpenCode config"),
        ],
        "codex" => vec![
            AgentModel { is_default: Some(true), is_legacy: Some(false), ..with_desc(m("gpt-5.6-terra", "GPT-5.6-Terra"), "Balanced agentic coding model for everyday work") },
            AgentModel { is_legacy: Some(false), ..with_desc(m("gpt-5.6-luna", "GPT-5.6-Luna"), "Fast and affordable agentic coding model") },
            AgentModel { is_legacy: Some(true), ..with_desc(m("gpt-5.5", "GPT-5.5"), "Frontier model for complex coding, research, and real-world work") },
            AgentModel { is_legacy: Some(true), ..with_desc(m("gpt-5.4-mini", "GPT-5.4-Mini"), "Small, fast, and cost-efficient model for simpler coding tasks") },
        ],
        "grok-build" => vec![AgentModel { is_custom: Some(false), ..m("grok-build", "Grok Build") }],
        "cursor" => vec![m("claude-sonnet-4", "Claude Sonnet 4"), m("gpt-4o", "GPT-4o"), with_desc(m("default", "Default"), "Let Cursor decide")],
        "fx" => vec![with_desc(m("default", "Default"), "Use fx config")],
        "pi" => vec![with_desc(m("default", "Default"), "Use pi config")],
        _ => Vec::new(),
    }
}

/// The built-in RexaDB provider entry (`{ ...AGENT_PROVIDER_META.rexadb, id, available, status }`).
pub fn rexadb_provider() -> AgentProvider {
    let meta = provider_meta("rexadb").unwrap();
    AgentProvider {
        id: "rexadb".into(),
        name: meta.name.into(),
        icon: meta.icon.into(),
        available: true,
        status: "installed".into(),
        description: meta.description.into(),
        binary_path: None,
        models: Some(static_models("rexadb")),
        modes: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shapes() {
        let e: AgentStreamEvent = serde_json::from_str(r#"{"type":"tool_start","tool":"bash","toolCallId":"t1","input":{"command":"ls"}}"#).unwrap();
        assert_eq!(e.kind, "tool_start");
        assert_eq!(e.tool_call_id.as_deref(), Some("t1"));
        let w = AgentWorkLogEntry { id: "a".into(), turn_id: "b".into(), tool: "x".into(), label: "l".into(), status: "inProgress".into(), ..Default::default() };
        assert_eq!(serde_json::to_value(&w).unwrap()["turnId"], "b");
        assert!(static_models("claude-code").iter().find(|m| m.id == "claude-opus-5").is_some_and(|m| !m.legacy()));
        assert!(static_models("claude-code").iter().find(|m| m.id == "claude-opus-4-8").is_some_and(|m| m.legacy()));
        assert_eq!(default_mode_id(&[]), "");
    }
}
