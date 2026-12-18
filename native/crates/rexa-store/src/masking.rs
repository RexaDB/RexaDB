//! PII masking rules per connection.
//!
//! A rule matches columns by name (case-insensitive glob, `*` = any run of
//! characters), optionally limited to tables (`users`, `public.users`,
//! `audit_*`). When masking is enabled for a connection, matching values are
//! masked in the table grid, SQL results, exports and — unless turned off —
//! everything handed to the AI chat and MCP tools.
//!
//! Results whose source table is unknown (ad-hoc SQL) are masked by every rule
//! whose column pattern matches, regardless of its table filter: fail closed.
//!
//! Rules live in `<app data>/masking/<connection id>.json` and are cached in
//! memory; [`save`] refreshes the cache.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MaskStrategy {
    /// `••••••••`
    Full,
    /// Keep the last 4 characters: `•••••4242`.
    Partial,
    /// `a•••@example.com`
    Email,
    /// Stable pseudonym (`h:3fa9c1d2e8b0`): equal inputs give equal outputs, so joins and grouping still work.
    Hash,
    /// Show as NULL.
    Null,
}

impl MaskStrategy {
    pub const ALL: [MaskStrategy; 5] = [MaskStrategy::Full, MaskStrategy::Partial, MaskStrategy::Email, MaskStrategy::Hash, MaskStrategy::Null];

    pub fn id(self) -> &'static str {
        match self {
            MaskStrategy::Full => "full",
            MaskStrategy::Partial => "partial",
            MaskStrategy::Email => "email",
            MaskStrategy::Hash => "hash",
            MaskStrategy::Null => "null",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MaskStrategy::Full => "Full (••••)",
            MaskStrategy::Partial => "Last 4 visible",
            MaskStrategy::Email => "Email (a•••@domain)",
            MaskStrategy::Hash => "Hash (stable pseudonym)",
            MaskStrategy::Null => "NULL",
        }
    }

    pub fn from_id(id: &str) -> Option<MaskStrategy> {
        MaskStrategy::ALL.into_iter().find(|s| s.id() == id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskRule {
    /// Column-name glob (`email`, `*_ssn`, `phone*`).
    pub column: String,
    /// Optional table glob (`users`, `public.users`, `audit_*`). `None` = any table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    pub strategy: MaskStrategy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaskConfig {
    pub enabled: bool,
    /// Also mask rows handed to the AI chat / MCP tools.
    #[serde(default = "yes")]
    pub apply_to_ai: bool,
    /// Also mask exported files.
    #[serde(default = "yes")]
    pub apply_to_exports: bool,
    #[serde(default)]
    pub rules: Vec<MaskRule>,
}

fn yes() -> bool {
    true
}

impl Default for MaskConfig {
    fn default() -> Self {
        MaskConfig { enabled: false, apply_to_ai: true, apply_to_exports: true, rules: Vec::new() }
    }
}

/// Case-insensitive glob with `*` (any run) and `?` (one char).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

impl MaskRule {
    /// `table` is `schema.table`, `table`, or `None` when unknown.
    pub fn matches(&self, table: Option<&str>, column: &str) -> bool {
        if !glob_match(self.column.trim(), column) {
            return false;
        }
        match (self.table.as_deref().map(str::trim).filter(|t| !t.is_empty()), table) {
            (None, _) | (_, None) => true,
            (Some(pattern), Some(table)) => {
                let bare = table.rsplit('.').next().unwrap_or(table);
                glob_match(pattern, table) || glob_match(pattern, bare)
            }
        }
    }
}

impl MaskConfig {
    /// The first matching rule's strategy (`None` when disabled or unmatched).
    pub fn strategy_for(&self, table: Option<&str>, column: &str) -> Option<MaskStrategy> {
        if !self.enabled {
            return None;
        }
        self.rules.iter().find(|r| r.matches(table, column)).map(|r| r.strategy)
    }

    /// One entry per column; empty when nothing is masked (cheap to check).
    pub fn column_strategies(&self, table: Option<&str>, columns: &[String]) -> Vec<Option<MaskStrategy>> {
        if !self.enabled || self.rules.is_empty() {
            return Vec::new();
        }
        let out: Vec<_> = columns.iter().map(|c| self.strategy_for(table, c)).collect();
        if out.iter().all(Option::is_none) {
            Vec::new()
        } else {
            out
        }
    }

    /// Mask a row-major text table in place (`None` = NULL).
    pub fn apply(&self, table: Option<&str>, columns: &[String], rows: &mut [Vec<Option<String>>]) -> usize {
        let strategies = self.column_strategies(table, columns);
        apply_strategies(&strategies, rows)
    }
}

/// Apply per-column strategies to rows; returns the number of masked columns.
pub fn apply_strategies(strategies: &[Option<MaskStrategy>], rows: &mut [Vec<Option<String>>]) -> usize {
    if strategies.is_empty() {
        return 0;
    }
    for row in rows.iter_mut() {
        for (i, s) in strategies.iter().enumerate() {
            if let (Some(s), Some(cell)) = (s, row.get_mut(i)) {
                if let Some(v) = cell.as_deref() {
                    *cell = mask_value(*s, v);
                }
            }
        }
    }
    strategies.iter().filter(|s| s.is_some()).count()
}

const DOT: char = '•';

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Mask one non-NULL value. `None` = render as NULL.
pub fn mask_value(strategy: MaskStrategy, value: &str) -> Option<String> {
    let n = value.chars().count();
    Some(match strategy {
        MaskStrategy::Null => return None,
        MaskStrategy::Full => DOT.to_string().repeat(n.clamp(4, 8)),
        MaskStrategy::Partial => {
            if n <= 4 {
                DOT.to_string().repeat(n.max(1))
            } else {
                let tail: String = value.chars().skip(n - 4).collect();
                format!("{}{tail}", DOT.to_string().repeat((n - 4).min(8)))
            }
        }
        MaskStrategy::Email => match value.split_once('@') {
            Some((local, domain)) if !local.is_empty() => {
                let first: String = local.chars().take(1).collect();
                format!("{first}{}@{domain}", DOT.to_string().repeat(3))
            }
            _ => DOT.to_string().repeat(n.clamp(4, 8)),
        },
        MaskStrategy::Hash => format!("h:{:012x}", fnv1a(value) & 0xffff_ffff_ffff),
    })
}

/// A strategy for column names that usually hold personal data.
pub fn suggest_strategy(column: &str) -> Option<MaskStrategy> {
    let c = column.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| c.contains(w));
    if has(&["password", "passwd", "secret", "api_key", "apikey", "token", "ssn", "social_security", "tax_id", "passport", "national_id", "date_of_birth", "dob", "birth"]) {
        return Some(MaskStrategy::Full);
    }
    if has(&["email", "e_mail"]) {
        return Some(MaskStrategy::Email);
    }
    if has(&["phone", "mobile", "card_number", "credit_card", "cc_number", "iban", "account_number", "bank_account"]) {
        return Some(MaskStrategy::Partial);
    }
    if has(&["ip_address", "ipaddr", "last_ip", "device_id"]) || c == "ip" {
        return Some(MaskStrategy::Hash);
    }
    if has(&["first_name", "last_name", "full_name", "surname", "street", "address_line", "postal_code", "postcode", "zip_code"]) {
        return Some(MaskStrategy::Full);
    }
    None
}

fn dir() -> PathBuf {
    crate::app_data_dir().join("masking")
}

fn path(connection_id: i64) -> PathBuf {
    dir().join(format!("{connection_id}.json"))
}

fn read_file(path: &std::path::Path) -> MaskConfig {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_file(path: &std::path::Path, cfg: &MaskConfig) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("Could not create the masking directory")?;
    }
    std::fs::write(path, serde_json::to_string_pretty(cfg)?).context("Could not save masking rules")
}

fn cache() -> &'static Mutex<HashMap<i64, Arc<MaskConfig>>> {
    static CACHE: OnceLock<Mutex<HashMap<i64, Arc<MaskConfig>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The connection's masking config (default: disabled, no rules).
pub fn load(connection_id: i64) -> Arc<MaskConfig> {
    if let Some(c) = cache().lock().ok().and_then(|m| m.get(&connection_id).cloned()) {
        return c;
    }
    let cfg = Arc::new(read_file(&path(connection_id)));
    if let Ok(mut m) = cache().lock() {
        m.insert(connection_id, cfg.clone());
    }
    cfg
}

pub fn save(connection_id: i64, cfg: &MaskConfig) -> Result<()> {
    write_file(&path(connection_id), cfg)?;
    if let Ok(mut m) = cache().lock() {
        m.insert(connection_id, Arc::new(cfg.clone()));
    }
    Ok(())
}

/// Drop the cached config (e.g. after the file was edited outside the app).
pub fn forget(connection_id: i64) {
    if let Ok(mut m) = cache().lock() {
        m.remove(&connection_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("email", "EMAIL"));
        assert!(glob_match("*_ssn", "user_ssn"));
        assert!(glob_match("phone*", "phone_number"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("email", "emails"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("a*b", "acd"));
    }

    #[test]
    fn values() {
        assert_eq!(mask_value(MaskStrategy::Full, "secret").as_deref(), Some("••••••"));
        assert_eq!(mask_value(MaskStrategy::Partial, "4242424242424242").as_deref(), Some("••••••••4242"));
        assert_eq!(mask_value(MaskStrategy::Partial, "abc").as_deref(), Some("•••"));
        assert_eq!(mask_value(MaskStrategy::Email, "ada@example.com").as_deref(), Some("a•••@example.com"));
        assert_eq!(mask_value(MaskStrategy::Null, "x"), None);
        let h = mask_value(MaskStrategy::Hash, "10.0.0.1").unwrap();
        assert_eq!(h, mask_value(MaskStrategy::Hash, "10.0.0.1").unwrap());
        assert_ne!(h, mask_value(MaskStrategy::Hash, "10.0.0.2").unwrap());
        assert!(h.starts_with("h:") && h.len() == 14);
    }

    #[test]
    fn rules_and_tables() {
        let cfg = MaskConfig {
            enabled: true,
            rules: vec![
                MaskRule { column: "email".into(), table: Some("users".into()), strategy: MaskStrategy::Email },
                MaskRule { column: "*phone*".into(), table: None, strategy: MaskStrategy::Partial },
            ],
            ..Default::default()
        };
        assert_eq!(cfg.strategy_for(Some("public.users"), "email"), Some(MaskStrategy::Email));
        assert_eq!(cfg.strategy_for(Some("public.orders"), "email"), None);
        assert_eq!(cfg.strategy_for(None, "email"), Some(MaskStrategy::Email), "unknown table fails closed");
        assert_eq!(cfg.strategy_for(Some("x"), "mobile_phone"), Some(MaskStrategy::Partial));
        let cols = vec!["id".to_string(), "email".to_string()];
        let mut rows = vec![vec![Some("1".into()), Some("ada@x.io".into())], vec![Some("2".into()), None]];
        assert_eq!(cfg.apply(Some("users"), &cols, &mut rows), 1);
        assert_eq!(rows[0][1].as_deref(), Some("a•••@x.io"));
        assert_eq!(rows[1][1], None);
        assert_eq!(rows[0][0].as_deref(), Some("1"));
        let off = MaskConfig { enabled: false, ..cfg };
        assert!(off.column_strategies(None, &cols).is_empty());
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggest_strategy("customer_email"), Some(MaskStrategy::Email));
        assert_eq!(suggest_strategy("password_hash"), Some(MaskStrategy::Full));
        assert_eq!(suggest_strategy("phone"), Some(MaskStrategy::Partial));
        assert_eq!(suggest_strategy("last_ip"), Some(MaskStrategy::Hash));
        assert_eq!(suggest_strategy("created_at"), None);
        assert_eq!(suggest_strategy("name"), None);
    }

    #[test]
    fn persists() {
        let tmp = std::env::temp_dir().join(format!("rexa-mask-{}", std::process::id()));
        let file = tmp.join("masking").join("1.json");
        let cfg = MaskConfig { enabled: true, rules: vec![MaskRule { column: "ssn".into(), table: None, strategy: MaskStrategy::Full }], ..Default::default() };
        write_file(&file, &cfg).unwrap();
        assert_eq!(read_file(&file), cfg);
        assert_eq!(read_file(&tmp.join("missing.json")), MaskConfig::default());
        let _ = std::fs::remove_dir_all(tmp);
    }
}
