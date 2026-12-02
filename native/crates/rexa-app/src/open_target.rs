//! Port of `rexadb open <database-url-or-file-path>` / database-URL handling:
//! `src-tauri/src/lib.rs` (`parse_open_target`, `normalize_open_target_in`,
//! `RunEvent::Opened`) + `lib/desktop-open.ts` (`openDatabaseTarget`,
//! `deriveOpenConnectionName`, `shouldUpdateStoredCredentials`) +
//! `components/desktop-open-handler.tsx` (queue, dedup, toast, route).

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Pending targets (argv at launch + Apple Events while running).
fn queue() -> &'static Mutex<Vec<String>> {
    static Q: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    Q.get_or_init(Default::default)
}

/// `OPEN_DEDUP_TTL_MS`: the same request arriving twice within 5s is delivered once.
fn seen() -> &'static Mutex<Vec<(String, Instant)>> {
    static S: OnceLock<Mutex<Vec<(String, Instant)>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn enqueue(raw: &str) {
    let target = normalize_open_target_in(raw, None);
    if target.is_empty() {
        return;
    }
    let mut s = seen().lock().unwrap();
    s.retain(|(_, at)| at.elapsed() < Duration::from_secs(5));
    let mut q = queue().lock().unwrap();
    if q.contains(&target) || s.iter().any(|(t, _)| t == &target) {
        return;
    }
    s.push((target.clone(), Instant::now()));
    q.push(target);
}

pub fn take_all() -> Vec<String> {
    std::mem::take(&mut *queue().lock().unwrap())
}

/// `parse_open_target`: `rexadb open <target>`.
pub fn parse_open_target(args: &[String], cwd: Option<&Path>) -> Option<String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "open" {
            let target = iter.next()?;
            let n = normalize_open_target_in(target, cwd);
            return (!n.is_empty()).then_some(n);
        }
    }
    None
}

fn expand_home(p: &str) -> PathBuf {
    if p == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return dirs::home_dir().unwrap_or_default().join(rest);
    }
    PathBuf::from(p)
}

fn absolutize_path(p: &str, cwd: Option<&Path>) -> String {
    let path = expand_home(p);
    let abs = if path.is_absolute() {
        path
    } else {
        cwd.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default().join(path)
    };
    // Lexical normalization (no symlink resolution), like path.resolve.
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}

/// `normalize_open_target_in`: URLs pass through; file paths are expanded and absolutized.
pub fn normalize_open_target_in(raw: &str, cwd: Option<&Path>) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return String::new();
    }
    if trimmed.eq_ignore_ascii_case(":memory:") {
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if (lower.starts_with("file:") || lower.starts_with("sqlite:")) && !trimmed.contains("://") {
        let colon = trimmed.find(':').unwrap_or(0);
        let (scheme, rest) = (&trimmed[..=colon], &trimmed[colon + 1..]);
        let (path_part, suffix) = match rest.find(['?', '#']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if path_part.is_empty() || path_part.eq_ignore_ascii_case(":memory:") {
            return trimmed.to_string();
        }
        return format!("{scheme}{}{suffix}", absolutize_path(path_part, cwd));
    }
    if trimmed.contains("://") {
        return trimmed.to_string();
    }
    absolutize_path(trimmed, cwd)
}

/// `deriveOpenConnectionName`.
pub fn derive_open_connection_name(target: &str) -> String {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return "Database".into();
    }
    if trimmed == ":memory:" {
        return "In-memory database".into();
    }
    let lower = trimmed.to_ascii_lowercase();
    let basename = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or("").split('?').next().unwrap_or("").to_string();
    if !trimmed.contains("://") || lower.starts_with("file:") || lower.starts_with("sqlite:") {
        let without = if lower.starts_with("file:") {
            &trimmed[5..]
        } else if lower.starts_with("sqlite:") {
            &trimmed[7..]
        } else {
            trimmed
        };
        let base = basename(without);
        let lb = base.to_ascii_lowercase();
        let stem = [".sqlite3", ".sqlite", ".duckdb", ".db", ".ddb"]
            .iter()
            .find(|ext| lb.ends_with(*ext))
            .map(|ext| base[..base.len() - ext.len()].to_string())
            .unwrap_or(base);
        return if stem.is_empty() { "Local database".into() } else { stem };
    }
    if let Ok(url) = url::Url::parse(trimmed) {
        let host = match (url.host_str(), url.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => String::new(),
        };
        let db = url.path().trim_matches('/').split('/').next().unwrap_or("");
        let db = urlencoding_decode(db);
        if !db.is_empty() && !host.is_empty() {
            return format!("{db} @ {host}");
        }
        if !host.is_empty() {
            return host;
        }
    }
    let base = basename(trimmed);
    if base.is_empty() { "Database".into() } else { base }
}

fn urlencoding_decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_else(|| s.to_string())
}

/// `dbTypeToProvider`.
fn provider_for(target: &str) -> String {
    let kind = rexa_drivers::detect::detect_connection_db_type(target, None);
    match kind.map(|k| k.as_str()) {
        Some("postgres") | None => "postgresql".into(),
        Some(k) => k.to_string(),
    }
}

/// `openDatabaseTarget`: reuse the saved connection for the same (secret-stripped)
/// target — updating its credentials when new ones were supplied — or create one.
/// The flag is true when a saved connection's credentials were replaced: the
/// caller must then drop any cached session for that id (like the connection
/// form does after saving) so the next connect uses the new credentials.
pub fn open_database_target(target: &str, vault: Option<&rexa_store::Vault>) -> Result<(i64, String, bool)> {
    use rexa_store::{has_connection_secret, strip_connection_secrets, ConnectionDraft};
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Empty target."));
    }
    let store = rexa_store::Store::open()?;
    let name = derive_open_connection_name(trimmed);
    let provider = provider_for(trimmed);
    let stripped = strip_connection_secrets(trimmed);
    let existing = store.connections()?;
    if let Some(m) = existing.iter().find(|c| c.connection_string == trimmed || strip_connection_secrets(&c.connection_string) == stripped) {
        let display = if m.name.is_empty() { name.clone() } else { m.name.clone() };
        // shouldUpdateStoredCredentials: only when the caller supplies secrets.
        if m.connection_string == trimmed || !has_connection_secret(trimmed, None, None) {
            return Ok((m.id, display, false));
        }
        let draft = ConnectionDraft {
            name: Some(display.clone()),
            connection_string: Some(trimmed.to_string()),
            connection_type: Some(if m.kind.is_empty() { provider.clone() } else { m.kind.clone() }),
            ..Default::default()
        };
        if store.update_connection_with_vault(m.id, draft, vault).is_ok() {
            return Ok((m.id, display, true));
        }
        // The update didn't stick: fall through and create a distinct connection.
    }
    let id = store.create_connection_with_vault(
        ConnectionDraft {
            name: Some(name.clone()),
            connection_string: Some(trimmed.to_string()),
            connection_type: Some(provider),
            ..Default::default()
        },
        vault,
    )?;
    Ok((id, name, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Platform-independent cases (URLs, flags, `:memory:`).
    #[test]
    fn parse_and_normalize() {
        let cwd = std::env::temp_dir();
        let cwd = cwd.as_path();
        assert_eq!(parse_open_target(&args(&["rexadb", "open", "postgres://u@h/db"]), Some(cwd)).as_deref(), Some("postgres://u@h/db"));
        assert_eq!(parse_open_target(&args(&["rexadb", "open", "--flag"]), Some(cwd)), None);
        assert_eq!(parse_open_target(&args(&["rexadb"]), Some(cwd)), None);
        assert_eq!(normalize_open_target_in(":memory:", Some(cwd)), ":memory:");
        assert_eq!(normalize_open_target_in("file::memory:", Some(cwd)), "file::memory:");
    }

    /// Path absolutization uses the platform's `PathBuf`, so the expected
    /// strings differ per platform.
    #[cfg(unix)]
    #[test]
    fn normalize_paths_unix() {
        let cwd = Path::new("/tmp/work");
        assert_eq!(parse_open_target(&args(&["rexadb", "open", "./data.db"]), Some(cwd)).as_deref(), Some("/tmp/work/data.db"));
        assert_eq!(normalize_open_target_in("file:../x.db?mode=ro", Some(cwd)), "file:/tmp/x.db?mode=ro");
    }

    #[cfg(windows)]
    #[test]
    fn normalize_paths_windows() {
        let cwd = Path::new(r"C:\tmp\work");
        assert_eq!(parse_open_target(&args(&["rexadb", "open", r".\data.db"]), Some(cwd)).as_deref(), Some(r"C:\tmp\work\data.db"));
        assert_eq!(normalize_open_target_in("file:../x.db?mode=ro", Some(cwd)), r"file:C:\tmp\x.db?mode=ro");
    }

    #[test]
    fn names() {
        assert_eq!(derive_open_connection_name("postgres://u:p@localhost:5432/app"), "app @ localhost:5432");
        assert_eq!(derive_open_connection_name("/x/y/shop.sqlite3"), "shop");
        assert_eq!(derive_open_connection_name("redis://cache.local"), "cache.local");
        assert_eq!(derive_open_connection_name(":memory:"), "In-memory database");
    }
}
