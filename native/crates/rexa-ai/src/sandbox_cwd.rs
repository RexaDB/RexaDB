//! Port of lib/agents/sandbox-cwd.ts: every Agents turn runs inside
//! `<tmp>/rexadb-pi-agent/conn-<id>` (never the user's project), with a
//! SCHEMA.md catalog dump and a README so filesystem-oriented CLIs see the live
//! database.

use crate::db_tools::CatalogTable;
use crate::system_prompt::render_schema_context;
use std::path::{Path, PathBuf};

pub const AGENT_SANDBOX_DIR_NAME: &str = "rexadb-pi-agent";
pub const AGENT_SCHEMA_FILENAME: &str = "SCHEMA.md";

/// Create `path` (one level) as a directory only the current user can use, or
/// verify an existing one is exactly that: a real directory (not a symlink)
/// owned by us, tightened to 0700. Errors when another user owns it — on Linux
/// `/tmp` is shared, and the sandbox holds MCP configs carrying credentials.
pub fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        match std::fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = std::fs::symlink_metadata(path)?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() };
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} is not a private directory owned by the current user", path.display())));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

/// [`ensure_private_dir`] for a sandbox cwd and, for a `conn-<id>` dir, its
/// sandbox root too — another user owning the root could rename our dir away.
pub fn ensure_private_sandbox(cwd: &Path) -> std::io::Result<()> {
    if let Some(root) = cwd.parent().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(AGENT_SANDBOX_DIR_NAME))) {
        ensure_private_dir(root)?;
    }
    ensure_private_dir(cwd)
}

/// The private sandbox root: `<tmp>/rexadb-pi-agent` like the original, or —
/// when another user already owns that name (shared `/tmp`) —
/// `<tmp>/rexadb-pi-agent-<uid>`.
fn sandbox_root() -> PathBuf {
    let tmp = std::env::temp_dir();
    let primary = tmp.join(AGENT_SANDBOX_DIR_NAME);
    if ensure_private_dir(&primary).is_ok() {
        return primary;
    }
    #[cfg(unix)]
    {
        // SAFETY: see ensure_private_dir.
        let fallback = tmp.join(format!("{AGENT_SANDBOX_DIR_NAME}-{}", unsafe { libc::geteuid() }));
        ensure_private_dir(&fallback).ok();
        fallback
    }
    #[cfg(not(unix))]
    primary
}

/// `getAgentSandboxCwd`.
pub fn agent_sandbox_cwd(connection_id: Option<&str>) -> PathBuf {
    let root = sandbox_root();
    let id: Option<String> = connection_id
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(64).collect());
    let cwd = match id {
        Some(id) => root.join(format!("conn-{id}")),
        None => root,
    };
    ensure_private_dir(&cwd).ok();
    cwd
}

/// A fresh per-run directory (0700, random name, created exclusively) inside
/// the private sandbox for files holding credentials (MCP configs). Removed
/// when dropped, i.e. once the CLI run is over.
pub struct SecretDir(PathBuf);

impl SecretDir {
    pub fn create(sandbox: &Path) -> std::io::Result<Self> {
        ensure_private_sandbox(sandbox)?;
        let path = sandbox.join(format!(".rexadb-run-{}", uuid::Uuid::new_v4().simple()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path)?; // fails if anything already exists there
        Ok(SecretDir(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Write `body` to a new 0600 file. `create_new` (O_EXCL) never follows
    /// or reuses an existing entry.
    pub fn write(path: &Path, body: &str) -> std::io::Result<()> {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        opts.open(path)?.write_all(body.as_bytes())
    }
}

impl Drop for SecretDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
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
    // Never write into a directory someone else controls (symlinked files).
    ensure_private_sandbox(cwd)?;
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

    #[cfg(unix)]
    #[test]
    fn secret_dir_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("rexa-ai-test-{}", uuid::Uuid::new_v4().simple()));
        ensure_private_dir(&base).unwrap();
        assert_eq!(std::fs::metadata(&base).unwrap().permissions().mode() & 0o777, 0o700);
        let file;
        {
            let dir = SecretDir::create(&base).unwrap();
            assert_eq!(std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
            file = dir.path().join("cfg.json");
            SecretDir::write(&file, "secret").unwrap();
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
            // An existing entry (e.g. a planted symlink) is never written through.
            assert!(SecretDir::write(&file, "again").is_err());
        }
        assert!(!file.exists());
        // A symlink in place of the sandbox is refused.
        let link = base.join("link");
        std::os::unix::fs::symlink(&base, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());
        std::fs::remove_dir_all(&base).ok();
    }
}
