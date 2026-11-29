//! Port of lib/agents/sandbox-cwd.ts: every Agents turn runs inside
//! `<tmp>/rexadb-pi-agent/conn-<id>` (never the user's project), with a
//! SCHEMA.md catalog dump and a README so filesystem-oriented CLIs see the live
//! database.

use crate::db_tools::CatalogTable;
use crate::system_prompt::render_schema_context;
use std::path::{Path, PathBuf};

pub const AGENT_SANDBOX_DIR_NAME: &str = "rexadb-pi-agent";
pub const AGENT_SCHEMA_FILENAME: &str = "SCHEMA.md";

/// `getAgentSandboxCwd`.
pub fn agent_sandbox_cwd(connection_id: Option<&str>) -> PathBuf {
    let root = std::env::temp_dir().join(AGENT_SANDBOX_DIR_NAME);
    let id: Option<String> = connection_id
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(64).collect());
    let cwd = match id {
        Some(id) => root.join(format!("conn-{id}")),
        None => root,
    };
    std::fs::create_dir_all(&cwd).ok();
    cwd
}

/// `sandboxProcessEnv`.
pub fn sandbox_process_env(cwd: &Path) -> Vec<(String, String)> {
    let c = cwd.to_string_lossy().to_string();
    vec![("PWD".into(), c.clone()), ("INIT_CWD".into(), c)]
}

pub struct SandboxInput<'a> {
    pub db_type: &'a str,
    pub connection_name: Option<&'a str>,
    pub connection_id: Option<i64>,
    pub selected_namespace: Option<&'a str>,
    pub schema: &'a [CatalogTable],
}

pub fn schema_markdown(input: &SandboxInput) -> String {
    let db_type = if input.db_type.is_empty() { "unknown" } else { input.db_type };
    let mut lines: Vec<String> = vec![
        "# Live database catalog (RexaDB connection)".into(),
        String::new(),
        "This is NOT a local project schema file.".into(),
        "It is a snapshot of the LIVE database RexaDB is connected to right now.".into(),
        "When the user says \"this database\" / \"this schema\", they mean THIS live connection.".into(),
        String::new(),
        "- **Hosted by:** RexaDB Agents".into(),
        format!("- **Database type:** {db_type}"),
    ];
    if let Some(n) = input.connection_name.filter(|s| !s.is_empty()) {
        lines.push(format!("- **Connection name:** {n}"));
    }
    if let Some(id) = input.connection_id {
        lines.push(format!("- **Connection id:** {id}"));
    }
    if let Some(ns) = input.selected_namespace.filter(|s| !s.is_empty()) {
        lines.push(format!("- **Current namespace/schema:** {ns}"));
    }
    lines.push(format!("- **Tables captured:** {}", input.schema.len()));
    lines.push(String::new());
    lines.push("## Tables (columns:types)".into());
    lines.push(String::new());
    lines.push(if input.schema.is_empty() {
        "_No tables were loaded for this connection. Ask the user to reconnect or check credentials._".into()
    } else {
        render_schema_context(input.schema)
    });
    lines.push(String::new());
    lines.join("\n")
}

fn readme_markdown(input: &SandboxInput) -> String {
    let db_type = if input.db_type.is_empty() { "unknown" } else { input.db_type };
    let mut lines: Vec<String> = vec![
        "# RexaDB live connection workspace".into(),
        String::new(),
        "This temporary folder is only a scratch pad for the agent.".into(),
        "It is NOT the database and NOT the RexaDB application source tree.".into(),
        String::new(),
        "## What you are connected to".into(),
        String::new(),
        "- A **live** database connection managed by RexaDB.".into(),
        format!("- Database type: **{db_type}**"),
    ];
    if let Some(n) = input.connection_name.filter(|s| !s.is_empty()) {
        lines.push(format!("- Connection name: **{n}**"));
    }
    lines.extend([
        String::new(),
        "## Where the schema is".into(),
        String::new(),
        format!("Read `{AGENT_SCHEMA_FILENAME}` — it is a catalog dump of the live connection."),
        "Answer questions about \"this database\" / \"this schema\" from that catalog and from DB tools, not by inventing a project.".into(),
        String::new(),
    ]);
    lines.join("\n")
}

/// `materializeAgentSandbox` → (schemaPath, readmePath).
pub fn materialize_agent_sandbox(cwd: &Path, input: &SandboxInput) -> std::io::Result<(PathBuf, PathBuf)> {
    std::fs::create_dir_all(cwd)?;
    let schema_path = cwd.join(AGENT_SCHEMA_FILENAME);
    std::fs::write(&schema_path, schema_markdown(input))?;
    let readme_path = cwd.join("README.md");
    std::fs::write(&readme_path, readme_markdown(input))?;
    Ok((schema_path, readme_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox() {
        let cwd = agent_sandbox_cwd(Some("12/../x"));
        assert!(cwd.ends_with("rexadb-pi-agent/conn-12x"));
        let t = [CatalogTable { schema: "public".into(), table: "users".into(), columns: vec![("id".into(), "int".into())] }];
        let md = schema_markdown(&SandboxInput { db_type: "postgresql", connection_name: Some("Local"), connection_id: Some(12), selected_namespace: None, schema: &t });
        assert!(md.contains("- **Tables captured:** 1"));
        assert!(md.contains("public.users (id:int)"));
    }
}
