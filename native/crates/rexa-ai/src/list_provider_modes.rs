//! Port of lib/agents/list-provider-modes.ts: OpenCode's primary agents are
//! listed live (`opencode agent list`); the other CLIs use their documented
//! mode flags.

use crate::cli_path::run_probe;
use crate::provider_types::AgentMode;
use std::time::Duration;

/// `labelize` (modes): `-`/`_` → space, title-cased.
fn labelize(slug: &str) -> String {
    let mut out = String::new();
    let mut prev_word = false;
    for c in slug.replace(['-', '_'], " ").chars() {
        let word = c.is_alphanumeric() || c == '_';
        if word && !prev_word {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        prev_word = word;
    }
    out
}

fn mode(id: &str, label: &str, description: Option<&str>, flag: &str, kind: &str, is_default: bool) -> AgentMode {
    AgentMode {
        id: id.into(),
        label: label.into(),
        description: description.map(str::to_string),
        flag: Some(flag.into()),
        kind: Some(kind.into()),
        is_default: is_default.then_some(true),
        is_custom: None,
    }
}

/// `parseOpenCodeAgents`: lines `name (primary|subagent)`.
pub fn parse_opencode_agents(output: &str) -> Vec<AgentMode> {
    const HIDDEN: [&str; 3] = ["compaction", "summary", "title"];
    const BUILTIN: [&str; 2] = ["build", "plan"];
    let mut out: Vec<AgentMode> = Vec::new();
    for line in output.lines() {
        let t = line.trim();
        let Some((id, rest)) = t.split_once(char::is_whitespace) else { continue };
        let rest = rest.trim();
        let kind = match rest {
            "(primary)" => "primary",
            "(subagent)" => "subagent",
            _ => continue,
        };
        if kind != "primary" || HIDDEN.contains(&id) || out.iter().any(|m| m.id == id) {
            continue;
        }
        let mut m = mode(id, &labelize(id), None, "agent", "primary", id == "build");
        m.is_default = Some(id == "build");
        m.is_custom = Some(!BUILTIN.contains(&id));
        out.push(m);
    }
    out
}

pub fn fallback_modes(id: &str) -> Vec<AgentMode> {
    let p = "permission-mode";
    match id {
        "claude-code" => vec![
            mode("plan", "Plan", Some("Read-only; propose a plan before making changes"), p, "permission", false),
            mode("acceptEdits", "Accept edits", Some("Apply file edits without asking"), p, "permission", true),
            mode("auto", "Auto", Some("Automatically approve allowed tool use"), p, "permission", false),
            mode("manual", "Manual", Some("Ask before each tool use"), p, "permission", false),
            mode("dontAsk", "Don't ask", Some("Skip permission prompts"), p, "permission", false),
            mode("bypassPermissions", "Bypass permissions", Some("Skip all permission checks"), p, "permission", false),
        ],
        "codex" => vec![
            mode("workspace-write", "Workspace write", Some("Write inside the workspace sandbox"), "sandbox", "sandbox", true),
            mode("read-only", "Read only", Some("Inspect only — no writes or shell side effects"), "sandbox", "sandbox", false),
            mode("danger-full-access", "Full access", Some("No sandbox (dangerous)"), "sandbox", "sandbox", false),
        ],
        "grok-build" => {
            let g = "grok-permission";
            vec![
                mode("default", "Default", Some("Grok's default permission mode"), g, "permission", true),
                mode("plan", "Plan", Some("Read-only; propose a plan first"), g, "permission", false),
                mode("acceptEdits", "Accept edits", None, g, "permission", false),
                mode("auto", "Auto", None, g, "permission", false),
                mode("dontAsk", "Don't ask", None, g, "permission", false),
                mode("bypassPermissions", "Bypass permissions", None, g, "permission", false),
            ]
        }
        "fx" => vec![
            mode("default", "Default", Some("Prompt for permissions when needed"), "fx", "permission", true),
            mode("auto", "Auto", Some("Automatically review unresolved permission requests"), "fx", "permission", false),
            mode("yolo", "Yolo", Some("Disable permission checks and command sandboxing"), "fx", "permission", false),
        ],
        "opencode" => vec![
            mode("build", "Build", Some("Full access — edit, run, and implement"), "agent", "primary", true),
            mode("plan", "Plan", Some("Read-only analysis and planning"), "agent", "primary", false),
        ],
        _ => Vec::new(),
    }
}

/// `listProviderModes`.
pub async fn list_provider_modes(id: &str, binary_path: Option<&str>) -> Vec<AgentMode> {
    if let (Some(bin), "opencode") = (binary_path, id) {
        let cwd = crate::sandbox_cwd::agent_sandbox_cwd(None);
        if let Some(o) = run_probe(bin, &["agent", "list"], Some(&cwd), Duration::from_secs(8)).await {
            let live = parse_opencode_agents(&o.stdout);
            if !live.is_empty() {
                return live;
            }
        }
    }
    fallback_modes(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_agents() {
        let m = parse_opencode_agents("build (primary)\nplan (primary)\ngeneral (subagent)\ntitle (primary)\nmy-reviewer (primary)\n");
        assert_eq!(m.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["build", "plan", "my-reviewer"]);
        assert_eq!(m[2].label, "My Reviewer");
        assert!(m[2].custom() && !m[0].custom());
        assert_eq!(crate::provider_types::default_mode_id(&fallback_modes("claude-code")), "acceptEdits");
    }
}
