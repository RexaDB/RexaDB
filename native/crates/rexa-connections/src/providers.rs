//! Provider detection, labels, logos and the card subtitle, ported from
//! components/connections/connection-manager.tsx (`detectProvider`,
//! `providerCards`, `getConnectionTarget`) and shared/provider-logo.tsx.

use rexa_store::SavedConnection;

pub struct ProviderCard {
    pub id: &'static str,
    pub label: &'static str,
    pub logo: &'static str,
    pub placeholder: &'static str,
    pub hint: &'static str,
}

pub const PROVIDER_CARDS: &[ProviderCard] = &[
    ProviderCard { id: "postgresql", label: "PostgreSQL", logo: "providers/postgres.png" , placeholder: "postgresql://user:password@host:5432/database", hint: "Standard PostgreSQL" },
    ProviderCard { id: "timescale", label: "TimescaleDB", logo: "providers/timescale.png" , placeholder: "postgresql://user:password@host:5432/database", hint: "Time-series on Postgres" },
    ProviderCard { id: "supabase", label: "Supabase", logo: "providers/supabase.png" , placeholder: "postgresql://postgres:[password]@db.[project].supabase.co:5432/postgres", hint: "Hosted Postgres" },
    ProviderCard { id: "neon", label: "Neon", logo: "providers/neon.png" , placeholder: "postgresql://user:password@ep-*.aws.neon.tech/db?sslmode=require", hint: "Serverless Postgres" },
    ProviderCard { id: "planetscale", label: "PlanetScale", logo: "providers/planetscale.png" , placeholder: "postgresql://user:password@aws.connect.psdb.cloud/database?sslmode=require", hint: "PlanetScale Postgres • Available now" },
    ProviderCard { id: "cockroachdb", label: "CockroachDB", logo: "providers/cockroachdb.png" , placeholder: "postgresql://user:password@cluster-id.cockroachlabs.cloud:26257/database?sslmode=verify-full", hint: "Postgres-compatible" },
    ProviderCard { id: "yugabytedb", label: "YugabyteDB", logo: "providers/yogabyte.png" , placeholder: "postgresql://user:password@host:5433/database?sslmode=require", hint: "Distributed Postgres-compatible" },
    ProviderCard { id: "redshift", label: "Redshift", logo: "providers/redshift.png" , placeholder: "postgresql://user:password@cluster-id.region.redshift.amazonaws.com:5439/database?sslmode=require", hint: "AWS data warehouse (Postgres wire)" },
    ProviderCard { id: "mongodb", label: "MongoDB", logo: "providers/MongoDB.png" , placeholder: "mongodb+srv://user:password@cluster0.example.mongodb.net/app", hint: "Document database" },
    ProviderCard { id: "redis", label: "Redis", logo: "providers/redis.png" , placeholder: "redis://user:password@host:6379/0", hint: "In-memory key-value store" },
    ProviderCard { id: "mysql", label: "MySQL", logo: "providers/mysql.png" , placeholder: "mysql://user:password@host:3306/database", hint: "MySQL database" },
    ProviderCard { id: "mariadb", label: "MariaDB", logo: "providers/mariadb.png" , placeholder: "mariadb://user:password@host:3306/database", hint: "MariaDB server" },
    ProviderCard { id: "mssql", label: "SQL Server", logo: "providers/sqlserver.png" , placeholder: "sqlserver://user:password@host:1433/database", hint: "Microsoft SQL Server" },
    ProviderCard { id: "oracle", label: "Oracle", logo: "providers/Oracle.svg" , placeholder: "oracle://user:password@host:1521/FREEPDB1?sslmode=disable", hint: "Native Oracle — pick Service Name or SID" },
    ProviderCard { id: "clickhouse", label: "ClickHouse", logo: "providers/clickhouse.png" , placeholder: "clickhouse://user:password@host:8123/database", hint: "Columnar analytics DB" },
    ProviderCard { id: "sqlite", label: "SQLite", logo: "providers/sqlite.png" , placeholder: "sqlite:///absolute/path/to/database.db", hint: "Single-file SQL database" },
    ProviderCard { id: "turso", label: "Turso", logo: "providers/Turso.png" , placeholder: "libsql://your-db-your-org.turso.io?authToken=YOUR_TOKEN", hint: "Hosted SQLite (libSQL)" },
    ProviderCard { id: "rqlite", label: "rqlite", logo: "providers/sqlite.png" , placeholder: "rqlite://host:4001", hint: "Distributed SQLite (HTTP)" },
    ProviderCard { id: "d1", label: "Cloudflare D1", logo: "providers/cloudflare.svg", placeholder: "d1://ACCOUNT_ID/DATABASE_ID?token=CF_API_TOKEN", hint: "Cloudflare edge SQLite" },
    ProviderCard { id: "starbase", label: "StarbaseDB", logo: "providers/cloudflare.svg" , placeholder: "starbase://host:8787?token=YOUR_TOKEN", hint: "SQLite on Durable Objects" },
    ProviderCard { id: "valtown", label: "Val.town", logo: "providers/sqlite.png" , placeholder: "valtown://?token=VAL_TOWN_TOKEN", hint: "Val.town SQLite API" },
    ProviderCard { id: "duckdb", label: "DuckDB", logo: "providers/duckdb-logo.svg" , placeholder: "duckdb:///path/to/database.duckdb", hint: "Embedded analytics database" },
    ProviderCard { id: "federated", label: "Federated", logo: "providers/federated.svg" , placeholder: "federated://...", hint: "Join saved SQL connections" },
    ProviderCard { id: "spacetimedb", label: "SpacetimeDB", logo: "providers/spacetimedb.svg" , placeholder: "spacetimedb://localhost:3000/my-database?token=xxx", hint: "Real-time relational DB" },
    ProviderCard { id: "tidb", label: "TiDB", logo: "providers/jdbc/TiDB.svg", placeholder: "mysql://user:password@host:4000/database", hint: "MySQL protocol" },
    ProviderCard { id: "singlestore", label: "SingleStore", logo: "providers/jdbc/SingleStore.svg", placeholder: "mysql://user:password@host:3306/database", hint: "MySQL protocol" },
    ProviderCard { id: "oceanbase", label: "OceanBase", logo: "providers/oceanbase.png", placeholder: "mysql://user:password@host:2881/database", hint: "MySQL mode" },
    ProviderCard { id: "starrocks", label: "StarRocks", logo: "providers/starrocks.png", placeholder: "mysql://user:password@host:9030/database", hint: "MySQL protocol" },
    ProviderCard { id: "doris", label: "Apache Doris", logo: "providers/doris.png", placeholder: "mysql://user:password@host:9030/database", hint: "MySQL protocol" },
    ProviderCard { id: "vitess", label: "Vitess", logo: "providers/vitess.svg", placeholder: "mysql://user:password@host:15306/database", hint: "MySQL protocol" },
    ProviderCard { id: "valkey", label: "Valkey", logo: "providers/valkey.svg", placeholder: "redis://user:password@host:6379/0", hint: "Redis protocol" },
    ProviderCard { id: "keydb", label: "KeyDB", logo: "providers/keydb.svg", placeholder: "redis://user:password@host:6379/0", hint: "Redis protocol" },
    ProviderCard { id: "dragonfly", label: "Dragonfly", logo: "providers/dragonfly.svg", placeholder: "redis://user:password@host:6379/0", hint: "Redis protocol" },
    ProviderCard { id: "ferretdb", label: "FerretDB", logo: "providers/ferretdb.png", placeholder: "mongodb://user:password@host:27017/database", hint: "MongoDB protocol" },
    ProviderCard { id: "citus", label: "Citus", logo: "providers/citus.png", placeholder: "postgresql://user:password@host:5432/database?sslmode=prefer", hint: "PostgreSQL protocol" },
    ProviderCard { id: "greenplum", label: "Greenplum", logo: "providers/greenplum.png", placeholder: "postgresql://user:password@host:5432/database?sslmode=prefer", hint: "PostgreSQL protocol" },
    ProviderCard { id: "alloydb", label: "AlloyDB", logo: "providers/alloydb.svg", placeholder: "postgresql://user:password@host:5432/database?sslmode=require", hint: "PostgreSQL protocol" },
    ProviderCard { id: "aurora-postgres", label: "Aurora PostgreSQL", logo: "providers/aurora.png", placeholder: "postgresql://user:password@host:5432/database?sslmode=require", hint: "PostgreSQL protocol" },
    ProviderCard { id: "edb", label: "EDB Postgres Advanced Server", logo: "providers/jdbc/EDB_EnterpriseDB.svg", placeholder: "postgresql://user:password@host:5444/database?sslmode=prefer", hint: "PostgreSQL protocol" },
    ProviderCard { id: "materialize", label: "Materialize", logo: "providers/materialize.png", placeholder: "postgresql://user:password@host:6875/database?sslmode=require", hint: "PostgreSQL protocol" },
    ProviderCard { id: "risingwave", label: "RisingWave", logo: "providers/risingwave.png", placeholder: "postgresql://user:password@host:4566/database?sslmode=disable", hint: "PostgreSQL protocol" },
    ProviderCard { id: "questdb", label: "QuestDB", logo: "providers/questdb.png", placeholder: "postgresql://user:password@host:8812/database?sslmode=disable", hint: "PostgreSQL protocol" },
    ProviderCard { id: "cratedb", label: "CrateDB", logo: "providers/jdbc/CrateDB.svg", placeholder: "postgresql://user:password@host:5432/database?sslmode=disable", hint: "PostgreSQL protocol" },
    ProviderCard { id: "aurora-mysql", label: "Aurora MySQL", logo: "providers/aurora.png", placeholder: "mysql://user:password@host:3306/database?sslmode=require", hint: "MySQL protocol" },
    ProviderCard { id: "trino", label: "Trino", logo: "providers/jdbc/Trino.svg", placeholder: "trino+https://user@host:8443?catalog=hive&schema=default", hint: "Distributed SQL via HTTP" },
    ProviderCard { id: "presto", label: "PrestoDB", logo: "providers/jdbc/Presto.svg", placeholder: "presto+https://user@host:8443?catalog=hive&schema=default", hint: "Distributed SQL via HTTP" },
    ProviderCard { id: "jdbc", label: "Other Databases…", logo: "providers/jdbc.svg" , placeholder: "jdbc:postgresql://host:5432/database", hint: "Any JDBC-accessible database" },
];

/// `LOGO_MAP` from provider-logo.tsx, used when no provider card matches.
pub fn logo_for(provider: &str) -> &'static str {
    let id = provider.to_ascii_lowercase();
    if let Some(c) = card(&id) {
        return c.logo;
    }
    match id.as_str() {
        "mysql" => "providers/mysql.png",
        "mariadb" => "providers/mariadb.png",
        "mongo" | "mongodb" => "providers/MongoDB.png",
        "redis" => "providers/redis.png",
        "sqlite" | "rqlite" | "valtown" => "providers/sqlite.png",
        "turso" => "providers/Turso.png",
        "d1" | "cloudflare-d1" | "starbase" | "starbasedb" => "providers/cloudflare.svg",
        "clickhouse" => "providers/clickhouse.png",
        "sqlserver" | "mssql" => "providers/sqlserver.png",
        "redshift" => "providers/redshift.png",
        "supabase" | "supabase-mgmt" => "providers/supabase.png",
        "neon" => "providers/neon.png",
        "timescale" => "providers/timescale.png",
        "planetscale" => "providers/planetscale.png",
        "cockroachdb" => "providers/cockroachdb.png",
        "yugabytedb" => "providers/yogabyte.png",
        "federated" => "providers/federated.svg",
        "jdbc" => "providers/jdbc.svg",
        "oracle" => "providers/Oracle.svg",
        _ => "providers/postgres.png",
    }
}

pub fn matching_cards(query: &str) -> Vec<&'static ProviderCard> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || q.contains("://") {
        return PROVIDER_CARDS.iter().collect();
    }
    let mut cards: Vec<_> = PROVIDER_CARDS.iter().filter(|c| {
        c.id.contains(&q) || c.label.to_ascii_lowercase().contains(&q) || c.hint.to_ascii_lowercase().contains(&q)
    }).collect();
    cards.sort_by_key(|c| {
        let label = c.label.to_ascii_lowercase();
        (c.id != q && label != q, !label.starts_with(&q))
    });
    cards
}

pub fn card(provider: &str) -> Option<&'static ProviderCard> {
    PROVIDER_CARDS.iter().find(|c| c.id == provider)
}

pub fn detect(conn: &str, saved_type: Option<&str>) -> Option<String> {
    if let Some(t) = saved_type.filter(|t| !t.is_empty()) {
        return Some(match t {
            "postgres" => "postgresql".into(),
            "sqlserver" => "mssql".into(),
            other => other.into(),
        });
    }
    let n = conn.trim().to_ascii_lowercase();
    if n.is_empty() {
        return None;
    }
    let sw = |p: &str| n.starts_with(p);
    let has = |p: &str| n.contains(p);
    let explicit = has("://");
    let id = if sw("presto://") || sw("presto+http://") || sw("presto+https://") {
        "presto"
    } else if sw("trino://") || sw("trino+http://") || sw("trino+https://") {
        "trino"
    } else if sw("federated://") {
        "federated"
    } else if sw("mongodb://") || sw("mongodb+srv://") {
        "mongodb"
    } else if sw("redis://") || sw("rediss://") {
        "redis"
    } else if sw("duckdb://") || n.ends_with(".duckdb") || n.ends_with(".ddb") {
        "duckdb"
    } else if sw("clickhouse://") || sw("clickhouses://") || sw("clickhouse+http://") || sw("clickhouse+https://") {
        "clickhouse"
    } else if sw("spacetimedb://") || sw("spacetimedbs://") {
        "spacetimedb"
    } else if sw("mysql://") || sw("mysql:/") {
        "mysql"
    } else if sw("mariadb://") || sw("mariadb:/") {
        "mariadb"
    } else if sw("mssql://") || sw("sqlserver://") || sw("sqlserver:/")
        || (has("server=") && (has("database=") || has("initial catalog=")))
    {
        "mssql"
    } else if n == ":memory:" || sw("sqlite:") || sw("file:") || sw("/") || sw("./") || sw("../") || sw("~")
        || is_windows_path(&n)
        || (!explicit && !has("=") && !has("@"))
    {
        "sqlite"
    } else if sw("libsql://") || has(".turso.io") {
        "turso"
    } else if sw("rqlite://") || sw("rqlites://") || sw("rqlite+http://") || sw("rqlite+https://") {
        "rqlite"
    } else if sw("d1://") || sw("cloudflare-d1://") {
        "d1"
    } else if sw("starbase://") || sw("starbases://") || sw("starbasedb://") || sw("starbasedbs://") {
        "starbase"
    } else if sw("valtown://") || sw("val.town://") {
        "valtown"
    } else if has("tsdb.cloud") || has("timescale") {
        "timescale"
    } else if has("supabase.co") {
        "supabase"
    } else if has("neon.tech") {
        "neon"
    } else if has("psdb.cloud") || has("planetscale.com") {
        "planetscale"
    } else if sw("cockroachdb://") || has("cockroachlabs.cloud") || has("cockroachdb.cloud") {
        "cockroachdb"
    } else if sw("yugabytedb://") || has("yugabytecloud.com") || has("yugabyte.com") {
        "yugabytedb"
    } else if sw("redshift://") || has("redshift.amazonaws.com") || has("redshift-serverless.amazonaws.com") {
        "redshift"
    } else if sw("jdbc:") {
        "jdbc"
    } else if sw("oracle://") || sw("oracle:") {
        "oracle"
    } else {
        "postgresql"
    };
    Some(id.into())
}

fn is_windows_path(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

pub fn provider_of(conn: &SavedConnection) -> String {
    detect(&conn.connection_string, Some(&conn.kind)).unwrap_or_else(|| "postgresql".into())
}

/// Display metadata only. Never use a user-supplied JDBC URL as an asset path.
pub fn backup_provider(saved_type: &str, connection_string: &str) -> (String, Option<&'static str>) {
    let kind = detect(connection_string, Some(saved_type)).unwrap_or_else(|| "Database".into()).to_ascii_lowercase();
    let id = match kind.strip_suffix("-mgmt").unwrap_or(&kind) {
        "mongo" => "mongodb",
        "postgres" => "postgresql",
        "sqlserver" => "mssql",
        "libsql" => "turso",
        "cloudflare" | "cloudflare-d1" => "d1",
        "starbasedb" => "starbase",
        other => other,
    };
    if id == "jdbc" {
        let form = crate::fields::parse_jdbc(connection_string);
        let url = if form.url.is_empty() { connection_string } else { &form.url };
        // Several vendors share these URL prefixes and driver classes.
        // A generic URL only tells us the protocol, not the vendor.
        let protocol = url.split(':').nth(1).unwrap_or_default();
        let base = match protocol.to_ascii_lowercase().as_str() {
            "postgresql" => Some("postgresql"),
            "mysql" => Some("mysql"),
            "" if form.driver_class == "org.postgresql.Driver" => Some("postgresql"),
            "" if form.driver_class == "com.mysql.cj.jdbc.Driver" => Some("mysql"),
            _ => None,
        };
        if let Some(base) = base {
            let (label, logo) = backup_provider(base, "");
            return (format!("{label} (JDBC)"), logo);
        }
        let template = crate::fields::detect_driver_template(url).or_else(|| {
            crate::fields::jdbc_templates().iter().find(|t| !form.driver_class.is_empty() && t.driver_class == form.driver_class)
        });
        if let Some(t) = template {
            return (t.name.clone(), t.logo.as_deref().map(|s| s.trim_start_matches('/')));
        }
        return ("JDBC".into(), Some(logo_for("jdbc")));
    }
    match card(id) {
        Some(c) => (c.label.into(), Some(match id {
            "supabase" => "brand/supabase.svg",
            "neon" => "brand/neon.svg",
            "spacetimedb" => "brand/spacetimedb.svg",
            "postgresql" => "providers/postgresql-brand.svg",
            _ => c.logo,
        })),
        None => (id.replace(['-', '_'], " "), None),
    }
}

/// `getConnectionTarget`: the monospace line at the bottom of a card.
pub fn target(conn: &SavedConnection) -> String {
    let raw = conn.connection_string.as_str();
    if raw.trim().is_empty() {
        return "untitled".into();
    }
    match provider_of(conn).as_str() {
        "sqlite" => {
            let t = raw.trim();
            if t == ":memory:" {
                return t.into();
            }
            let stripped = strip_prefix_ci(t, "sqlite:").map(|s| s.trim_start_matches('/'))
                .or_else(|| strip_prefix_ci(t, "file:").map(|s| s.trim_start_matches('/')))
                .unwrap_or(t);
            stripped.split('/').filter(|p| !p.is_empty()).last().unwrap_or("database.db").into()
        }
        "turso" => {
            let http = replace_scheme(raw, "libsql", "http");
            match url::Url::parse(&http) {
                Ok(u) => format!("{}{}", host_port(&u), if u.path() != "/" { u.path() } else { "" }),
                Err(_) => raw.into(),
            }
        }
        _ => {
            let normalized = normalize_pg(raw);
            let http = match normalized.find("://") {
                Some(i) if normalized[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) => {
                    format!("http://{}", &normalized[i + 3..])
                }
                _ => normalized.clone(),
            };
            if http.contains("://") && http.len() > 10 {
                match url::Url::parse(&http) {
                    Ok(u) => {
                        let host = u.host_str().filter(|h| !h.is_empty()).unwrap_or("localhost");
                        let db = u.path().replacen('/', "", 1);
                        format!("{host}/{}", if db.is_empty() { "database" } else { &db })
                    }
                    Err(_) => raw.into(),
                }
            } else {
                raw.into()
            }
        }
    }
}

fn normalize_pg(s: &str) -> String {
    let t = s.trim();
    for scheme in ["postgresql:/", "postgres:/"] {
        if let Some(rest) = strip_prefix_ci(t, scheme) {
            if !rest.starts_with('/') {
                return format!("{}/{}", &t[..scheme.len()], rest);
            }
        }
    }
    t.into()
}

fn host_port(u: &url::Url) -> String {
    match (u.host_str(), u.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.into(),
        _ => String::new(),
    }
}

fn replace_scheme(s: &str, from: &str, to: &str) -> String {
    match strip_prefix_ci(s, &format!("{from}://")) {
        Some(rest) => format!("{to}://{rest}"),
        None => s.into(),
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)).then(|| &s[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(cs: &str, kind: &str) -> SavedConnection {
        SavedConnection {
            id: 1, name: "x".into(), connection_string: cs.into(), kind: kind.into(),
            environment: None, color: None, group: None, is_favorite: false, host: None, port: None,
            database: None, username: None, password: None, auth_token: None, credential_ref: None,
            credential_secret: None, tags: vec![], icon: None, last_active: None,
        }
    }

    #[test]
    fn search_matches_presets_without_filtering_urls() {
        assert_eq!(matching_cards("  PRESTOdb ")[0].id, "presto");
        assert_eq!(matching_cards("redis")[0].id, "redis");
        assert!(matching_cards("redis").iter().any(|c| c.id == "valkey"));
        assert!(matching_cards("unknown-xyz").is_empty());
        assert_eq!(matching_cards("postgres://localhost").len(), PROVIDER_CARDS.len());
    }

    #[test]
    fn backup_provider_uses_registered_metadata() {
        for c in PROVIDER_CARDS {
            let (label, logo) = backup_provider(c.id, "");
            assert_eq!(label, if c.id == "jdbc" { "JDBC" } else { c.label });
            assert!(std::path::Path::new("../../assets").join(logo.unwrap()).is_file());
        }
        assert_eq!(backup_provider("supabase-mgmt", "").0, "Supabase");
        let (driver, mark) = backup_provider("jdbc", "jdbc://?jdbcUrl=jdbc%3Aoracle%3Athin%3A%40%2F%2Fhost");
        assert_eq!(backup_provider("jdbc", "jdbc://?jdbcUrl=jdbc%3Apostgresql%3A%2F%2Fdb").0, "PostgreSQL (JDBC)");
        assert_eq!(backup_provider("jdbc", "jdbc:mysql://db").0, "MySQL (JDBC)");
        assert_eq!(driver, "Oracle");
        assert_eq!(mark, Some("providers/jdbc/Oracle.svg"));
    }

    #[test]
    fn targets_match_the_web_app() {
        assert_eq!(target(&conn("postgresql://u@aws-1-eu-north-1.pooler.supabase.com:6543/postgres", "supabase")), "aws-1-eu-north-1.pooler.supabase.com/postgres");
        assert_eq!(target(&conn("mysql://root@192.168.2.105:3306/appdb", "mysql")), "192.168.2.105/appdb");
        assert_eq!(target(&conn("~/.local/share/opencode/opencode.db", "sqlite")), "opencode.db");
        assert_eq!(target(&conn("supabase://llnwhkty", "supabase-mgmt")), "llnwhkty/database");
        assert_eq!(target(&conn("jdbc://?jdbcUrl=jdbc%3Apostgresql", "jdbc")), "jdbc://?jdbcUrl=jdbc%3Apostgresql");
    }
}
