//! Port of components/studio/agents/provider-icons.tsx (agent logos, as asset
//! SVGs under `assets/providers/agent-*.svg` with their light/dark fills) and
//! components/shared/provider-logo.tsx (the connection-type logo).
//!
//! `dark:invert` on the RexaDB agent PNG is not emulated (GPUI cannot invert an
//! image); the light variant is shown in both themes.

use gpui::{img, prelude::*, px, AnyElement};

fn themed(base: &str, dark: bool) -> String {
    format!("providers/agent-{base}-{}.svg", if dark { "dark" } else { "light" })
}

/// Asset path for an agent provider id (`ProviderIcon` / `PROVIDER_ICON_MAP`).
pub fn provider_icon_path(id: &str, dark: bool) -> String {
    match id {
        "claude-code" => "providers/agent-claude.svg".into(),
        "opencode" => themed("opencode", dark),
        "codex" => themed("openai", dark),
        "grok-build" => themed("grok", dark),
        "cursor" => themed("cursor", dark),
        "fx" => "providers/fx.png".into(),
        "pi" => "providers/agent-pi.svg".into(),
        _ => "providers/ai-agent.png".into(),
    }
}

/// Rounded-[3px] for the raster marks (RexaDB, fx), like the original `<img>`s.
pub fn provider_icon(id: &str, size: f32, dark: bool) -> AnyElement {
    let raster = matches!(id, "fx") || !matches!(id, "claude-code" | "opencode" | "codex" | "grok-build" | "cursor" | "pi");
    img(provider_icon_path(id, dark)).size(px(size)).flex_shrink_0().when(raster, |i| i.rounded(px(3.))).into_any_element()
}

/// `SUB_PROVIDER_ICON_MAP` → the provider id whose logo to show.
pub fn sub_provider_icon_id(sub: &str) -> Option<&'static str> {
    Some(match sub.to_lowercase().as_str() {
        "anthropic" | "claude" => "claude-code",
        "openai" => "codex",
        "xai" | "x-ai" | "grok" => "grok-build",
        "opencode" => "opencode",
        _ => return None,
    })
}

/// `ProviderLogo` for a connection type.
pub fn db_logo(kind: &str, size: f32) -> AnyElement {
    let file = match kind {
        "mysql" => "providers/mysql.png",
        "mariadb" => "providers/mariadb.png",
        "mongo" | "mongodb" => "providers/MongoDB.png",
        "redis" => "providers/redis.png",
        "sqlite" | "rqlite" | "valtown" => "providers/sqlite.png",
        "turso" => "providers/Turso.png",
        "clickhouse" => "providers/clickhouse.png",
        "sqlserver" | "mssql" => "providers/sqlserver.png",
        "supabase" | "supabase-mgmt" => "providers/supabase.png",
        "neon" => "providers/neon.png",
        "timescale" => "providers/timescale.png",
        "planetscale" => "providers/planetscale.png",
        "cockroachdb" => "providers/cockroachdb.png",
        "jdbc" => "providers/jdbc.svg",
        "oracle" => "providers/Oracle.svg",
        _ => "providers/postgres.png",
    };
    img(file).size(px(size)).flex_shrink_0().into_any_element()
}
