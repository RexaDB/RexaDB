//! Port of components/studio/redis/* (keys list, key details, create key) and
//! the Redis helpers they use from lib/db/{redis-utils,redis-create-commands}.ts.
//!
//! Registration mirrors studio-main-content.tsx for `dbType === "redis"`:
//! - `database-tables` (and the legacy `redis*` view ids) → `RedisKeysList`,
//! - `create-key` → `RedisCreateKeyView`,
//! - a `table` tab (a key opened from the list / sidebar) → `RedisKeyDetails`.
//!   The table tab is claimed with `Registry::tab_first`, ahead of the grid,
//!   and only for Redis sessions.
//!
//! The original runs every command through `runQuery(resolvedConnection, …)`
//! where `resolvedConnection` is the connection string with the selected
//! database (`updateRedisConnectionStringDatabase`). Natively the session's
//! driver is reused when the selected database is the connection's own, and a
//! short-lived driver is connected for any other database.

mod create_key;
mod key_details;
mod keys_list;

use gpui::{div, prelude::*, px, AnyElement, AnyView, App, AppContext, SharedString, WeakEntity, Window};
use rexa_core::{Registry, Session, TabSpec};
use rexa_drivers::{Driver, Kind, QueryResult};
use rexa_ui::{with_alpha, ActiveTokens, Select, SelectOption, Tw};
use serde_json::Value;
use std::sync::Arc;

pub fn init(cx: &mut App) {
    Registry::tab_first(cx, "rexa-providers-redis", |spec, session, window, cx| {
        let TabSpec::Table { schema, table } = spec else { return None };
        if session.driver.kind() != Kind::Redis {
            return None;
        }
        let (spec, db, key) = (spec.clone(), schema.clone(), table.clone());
        Some(cx.new(|cx| key_details::RedisKeyDetails::new(spec, session, db, key, window, cx)).into())
    });
}

pub fn build_tab(spec: &TabSpec, session: Arc<Session>, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    match spec {
        TabSpec::View { view, params } if matches!(view.as_str(), "redis" | "redis-keys" | "redis-browser") || (view == "database-tables" && session.driver.kind() == Kind::Redis) => {
            let spec = spec.clone();
            let db = params.get("schema").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            Some(cx.new(|cx| keys_list::RedisKeysList::new(spec, session, db, window, cx)).into())
        }
        TabSpec::Create { object, schema } if object == "key" && session.driver.kind() == Kind::Redis => {
            let spec = spec.clone();
            let db = schema.clone().filter(|s| !s.is_empty());
            Some(cx.new(|cx| create_key::RedisCreateKeyView::new(spec, session, db, window, cx)).into())
        }
        _ => None,
    }
}

// ---- lib/db/redis-utils.ts -------------------------------------------------------------

/// `normalizeRedisConnectionString`
pub fn normalize(input: &str) -> String {
    let raw = input.trim();
    if raw.is_empty() {
        return "redis://localhost:6379/0".into();
    }
    let l = raw.to_ascii_lowercase();
    if l.starts_with("redis://") || l.starts_with("rediss://") { raw.to_string() } else { format!("redis://{raw}") }
}

/// `getRedisDbLabel`
pub fn db_label(cs: &str) -> String {
    let index = url::Url::parse(&normalize(cs))
        .ok()
        .and_then(|u| {
            let path = u.path().trim_start_matches('/').trim().to_string();
            let digits: String = path.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u32>().ok()
        })
        .unwrap_or(0);
    format!("db{index}")
}

/// `updateRedisConnectionStringDatabase`
pub fn with_db(cs: &str, label: &str) -> String {
    let normalized = normalize(cs);
    let digits: String = label.trim().to_lowercase().chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    let index: u32 = digits.parse().unwrap_or(0);
    match url::Url::parse(&normalized) {
        Ok(mut u) => {
            u.set_path(&format!("/{index}"));
            u.to_string()
        }
        Err(_) => normalized,
    }
}

/// `quoteRedisArg` (redis-key-details.tsx). Redis treats apostrophes and
/// backslashes specially too, so quote those inputs like `redis_key_command`
/// does; otherwise `a'b` is read as `ab` and `C:\temp` loses its backslash.
pub fn quote_arg(raw: &str) -> String {
    if raw.is_empty() {
        return "\"\"".into();
    }
    if raw
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
    {
        return format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""));
    }
    raw.to_string()
}

/// `formatRedisRows`: a single scalar cell as text, anything else as the
/// `JSON.stringify(rows, null, 2)` of `{ column: value }` objects.
/// Nested replies (XRANGE entries) arrive from the driver as JSON text; they
/// are parsed back so the output nests like the original.
pub fn format_rows(result: &QueryResult) -> String {
    use rexa_drivers::Cell;
    if result.rows.is_empty() {
        return String::new();
    }
    if result.rows.len() == 1 && result.columns.len() == 1 {
        return match &result.rows[0][0] {
            Cell::Null => String::new(),
            Cell::Text(s) => s.clone(),
        };
    }
    let rows: Vec<Value> = result
        .rows
        .iter()
        .map(|row| {
            let mut obj = serde_json::Map::new();
            for (i, col) in result.columns.iter().enumerate() {
                let v = match row.get(i) {
                    None | Some(Cell::Null) => Value::Null,
                    Some(Cell::Text(s)) if s.starts_with('[') => serde_json::from_str::<Value>(s).ok().filter(Value::is_array).unwrap_or_else(|| Value::String(s.clone())),
                    Some(Cell::Text(s)) => Value::String(s.clone()),
                };
                obj.insert(col.clone(), v);
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap_or_default()
}

/// The session driver when `db` is the connection's own database, otherwise
/// a driver connected to `updateRedisConnectionStringDatabase(cs, db)`.
pub async fn driver_for_db(session: Arc<Session>, vault: Option<Arc<rexa_store::Vault>>, db: Option<String>) -> anyhow::Result<Arc<dyn Driver>> {
    let Some(db) = db else { return Ok(session.driver.clone()) };
    let s = session.clone();
    let cs = tokio::task::spawn_blocking(move || crate::supabase::connection_string(&s, vault.as_deref())).await?;
    if db_label(&cs) == db.trim().to_lowercase() {
        return Ok(session.driver.clone());
    }
    rexa_drivers::connect_detect(&session.connection.kind, &with_db(&cs, &db)).await
}

/// The database label the connection string points at (`getRedisDbLabel`), off the UI thread.
pub async fn connection_db_label(session: Arc<Session>, vault: Option<Arc<rexa_store::Vault>>) -> String {
    tokio::task::spawn_blocking(move || db_label(&crate::supabase::connection_string(&session, vault.as_deref())))
        .await
        .unwrap_or_else(|_| "db0".into())
}

// ---- redis-ttl-unit-select.tsx ----------------------------------------------------------

/// `TTL_UNITS`
pub const TTL_UNITS: [(&str, &str, f64); 4] = [("seconds", "Seconds", 1.), ("minutes", "Minutes", 60.), ("hours", "Hours", 3600.), ("days", "Days", 86400.)];

pub fn ttl_multiplier(unit: &str) -> f64 {
    TTL_UNITS.iter().find(|u| u.0 == unit).map_or(1., |u| u.2)
}

/// `TtlUnitSelect`: `h-8 w-[120px] rounded-lg bg-muted/20 text-sm` trigger.
pub fn ttl_unit_select<V: 'static>(id: &'static str, value: &str, view: WeakEntity<V>, set: fn(&mut V, String), cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .w(px(120.))
        .flex_shrink_0()
        .tw_rounded_lg()
        .bg(with_alpha(t.muted, 0.2))
        .child(
            Select::new(id)
                .w(px(120.))
                .placeholder("Seconds")
                .options(TTL_UNITS.iter().map(|(v, l, _)| SelectOption::new(*v, *l)))
                .value(Some(SharedString::from(value.to_string())))
                .on_change(move |v, _, cx| {
                    view.update(cx, |s, cx| {
                        set(s, v.to_string());
                        cx.notify();
                    })
                    .ok();
                }),
        )
        .into_any_element()
}

/// `TTL_UNITS.find(...).multiplier` applied like `handleApplyTtl`:
/// `Math.max(1, Math.floor(numeric * multiplier))`, `None` for invalid drafts.
pub fn ttl_seconds(draft: &str, unit: &str) -> Option<i64> {
    let raw = draft.trim();
    let n: f64 = raw.parse().ok()?;
    if raw.is_empty() || !n.is_finite() || n <= 0. {
        return None;
    }
    Some(((n * ttl_multiplier(unit)).floor() as i64).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexa_drivers::Cell;

    #[test]
    fn redis_utils() {
        assert_eq!(db_label("redis://h:6379/4"), "db4");
        assert_eq!(db_label("h:6379"), "db0");
        assert_eq!(with_db("redis://h:6379/1", "db7"), "redis://h:6379/7");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("x\"y"), "\"x\\\"y\"");
        assert_eq!(quote_arg("a'b"), "\"a'b\"");
        assert_eq!(quote_arg("C:\\temp"), "\"C:\\\\temp\"");
        assert_eq!(quote_arg("plain"), "plain");
        assert_eq!(ttl_seconds("2", "minutes"), Some(120));
        assert_eq!(ttl_seconds("0.1", "seconds"), Some(1));
        assert_eq!(ttl_seconds("-1", "seconds"), None);
        assert_eq!(ttl_seconds("", "seconds"), None);
    }

    #[test]
    fn format_rows_like_the_original() {
        let mut r = QueryResult { columns: vec!["result".into()], ..Default::default() };
        r.rows = vec![vec![Cell::Text("hello".into())]];
        assert_eq!(format_rows(&r), "hello");
        let mut r = QueryResult { columns: vec!["value".into()], ..Default::default() };
        r.rows = vec![vec![Cell::Text("f".into())], vec![Cell::Text("v".into())]];
        assert_eq!(format_rows(&r), "[\n  {\n    \"value\": \"f\"\n  },\n  {\n    \"value\": \"v\"\n  }\n]");
        assert_eq!(format_rows(&QueryResult::default()), "");
    }
}
