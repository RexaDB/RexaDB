//! Port of lib/db/sql-guards.ts — shared guards for the agent DB tools.

use anyhow::{bail, Result};
use serde_json::{json, Value};

/// `getDbCapabilities`.
pub fn db_capabilities(db_type: &str) -> Value {
    json!({
        "supportsNamespaces": db_type != "redis",
        "supportsStructuredSchema": db_type != "redis",
        "supportsRelatedTables": !["mongodb", "redis", "clickhouse", "trino"].contains(&db_type),
        "supportsReadOnlyQuery": db_type != "redis",
        "supportsSampleRows": db_type != "redis",
        "querySyntax": match db_type { "mongodb" => "mongo-json-or-shell", "redis" => "redis-command", _ => "sql" },
    })
}

pub fn supports_related_tables(db_type: &str) -> bool {
    !["mongodb", "redis", "clickhouse", "trino"].contains(&db_type)
}

fn starts_with_word(s: &str, words: &[&str]) -> bool {
    let lower = s.trim_start().to_ascii_lowercase();
    words.iter().any(|w| {
        lower.starts_with(w) && lower[w.len()..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    })
}

fn contains_word(s: &str, words: &[&str]) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    let tokens = lower.split(|c: char| !(c.is_alphanumeric() || c == '_'));
    for tok in tokens {
        if words.contains(&tok) {
            return Some(tok.to_string());
        }
    }
    None
}

/// `/^(select|with|explain)\b/i`
pub fn is_read_sql(query: &str) -> bool {
    starts_with_word(query, &["select", "with", "explain"])
}

/// `ensureReadOnlySql`.
pub fn ensure_read_only_sql(query: &str) -> Result<()> {
    let normalized = query.trim().trim_end_matches(';');
    if normalized.is_empty() {
        bail!("SQL is required.");
    }
    if !is_read_sql(normalized) {
        bail!("Only read-only SQL is allowed. Use SELECT, WITH, or EXPLAIN.");
    }
    const MUTATING: &[&str] = &[
        "insert", "update", "delete", "merge", "drop", "alter", "create", "truncate", "grant", "revoke", "comment", "vacuum", "analyze",
        "refresh", "reindex", "call", "do", "copy",
        // Not in the original's list: `SELECT … INTO new_table` (Postgres /
        // SQL Server) and `SELECT … INTO OUTFILE` (MySQL) write despite the
        // SELECT prefix.
        "into",
    ];
    if contains_word(normalized, MUTATING).is_some() {
        bail!("Potentially mutating SQL was rejected.");
    }
    Ok(())
}

pub const READ_ONLY_REDIS_COMMANDS: &[&str] =
    &["GET", "MGET", "HGET", "HGETALL", "LRANGE", "SMEMBERS", "ZRANGE", "XRANGE", "TYPE", "TTL", "PTTL", "EXISTS", "KEYS", "SCAN", "PING"];

pub fn is_read_only_redis(command: &str) -> bool {
    let name = command.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
    READ_ONLY_REDIS_COMMANDS.contains(&name.as_str())
}

/// Reject SQL that holds more than one statement. The read-only paths run a
/// single statement inside an engine read-only transaction; a second statement
/// could `COMMIT` that transaction and then write.
pub fn ensure_single_statement(query: &str, dialect: rexa_drivers::Dialect) -> Result<()> {
    if rexa_drivers::split::split_statements(query, dialect).len() > 1 {
        bail!("Only a single read-only statement is allowed.");
    }
    Ok(())
}

/// Mongo operations the read-only paths accept (rexa_drivers' Mongo parser
/// names, lowercased). Everything else (`insertOne`, `deleteMany`,
/// `dropCollection`, `cloneCollection`, …) can write.
const READ_ONLY_MONGO_OPERATIONS: &[&str] = &["find", "findone", "count", "countdocuments", "aggregate", "listdatabases", "listcollections"];

/// Aggregation stages that write their output to a collection.
fn mongo_text_has_write_stage(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["$out", "$merge"].iter().any(|stage| {
        lower.match_indices(stage).any(|(i, _)| lower[i + stage.len()..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_')))
    })
}

/// Allow-list check for a Mongo query in either form the driver accepts
/// (JSON command or shell syntax): only find / findOne / count / aggregate
/// without `$out`/`$merge`, and the list commands. Fails closed on anything
/// it cannot classify. The original gated this with a keyword regex, which
/// missed `dropCollection` / `cloneCollection` and was skipped entirely by
/// the chat `run_readonly_query` tool.
pub fn ensure_read_only_mongo(query: &str) -> Result<()> {
    const DENIED: &str = "Only read-only Mongo operations are allowed (find, findOne, count, aggregate without $out/$merge).";
    let t = query.trim();
    if t.is_empty() {
        return Ok(()); // listCollections
    }
    let operation = match serde_json::from_str::<Value>(t) {
        Ok(Value::Object(o)) => o.get("operation").and_then(Value::as_str).unwrap_or("find").to_ascii_lowercase(),
        Ok(_) => bail!("Mongo command JSON must be an object."),
        Err(_) => {
            let shell = t.trim_end_matches(';').trim();
            let lower = shell.to_ascii_lowercase();
            let words: Vec<&str> = lower.split_whitespace().collect();
            match words.as_slice() {
                ["show", "db" | "dbs"] => "listdatabases".into(),
                ["show", "collection" | "collections"] | ["use", _] => "listcollections".into(),
                _ => {
                    // `db.<collection>.<method>(`
                    let rest = shell.strip_prefix("db.").ok_or_else(|| anyhow::anyhow!(DENIED))?;
                    let dot = rest.find('.').ok_or_else(|| anyhow::anyhow!(DENIED))?;
                    let after = &rest[dot + 1..];
                    let paren = after.find('(').ok_or_else(|| anyhow::anyhow!(DENIED))?;
                    after[..paren].to_ascii_lowercase()
                }
            }
        }
    };
    if !READ_ONLY_MONGO_OPERATIONS.contains(&operation.as_str()) || (operation == "aggregate" && mongo_text_has_write_stage(t)) {
        bail!(DENIED);
    }
    Ok(())
}

/// The Mongo write gate of db-tools-core.ts `runSql` (now an allow-list).
pub fn looks_like_mongo_write(query: &str) -> bool {
    ensure_read_only_mongo(query).is_err()
}

/// `quoteIdentifier`.
pub fn quote_identifier(db_type: &str, value: &str) -> String {
    match db_type {
        "mysql" | "clickhouse" => format!("`{}`", value.replace('`', "``")),
        "mssql" => format!("[{}]", value.replace(']', "]]")),
        _ => format!("\"{}\"", value.replace('"', "\"\"")),
    }
}

/// `tableRef`.
pub fn table_ref(db_type: &str, schema: &str, table: &str) -> String {
    if schema.is_empty() || db_type == "spacetimedb" {
        return quote_identifier(db_type, table);
    }
    format!("{}.{}", quote_identifier(db_type, schema), quote_identifier(db_type, table))
}

/// `buildSampleQuery`.
pub fn build_sample_query(db_type: &str, schema: &str, table: &str, limit: usize) -> String {
    let r = table_ref(db_type, schema, table);
    match db_type {
        "mssql" => format!("SELECT TOP {limit} * FROM {r};"),
        "oracle" => format!("SELECT * FROM {r} ORDER BY 1 OFFSET 0 ROWS FETCH NEXT {limit} ROWS ONLY;"),
        _ => format!("SELECT * FROM {r} LIMIT {limit};"),
    }
}

/// `isWriteSqlForAudit` (audit-log.ts): anything that isn't a plain read.
pub fn is_write_sql_for_audit(query: &str) -> bool {
    let q = query.trim();
    !q.is_empty() && (!is_read_sql(q) || ensure_read_only_sql(q).is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards() {
        assert!(ensure_read_only_sql("select 1;").is_ok());
        assert!(ensure_read_only_sql("WITH x AS (select 1) select * from x").is_ok());
        assert!(ensure_read_only_sql("delete from t").is_err());
        assert!(ensure_read_only_sql("select * from t; drop table t").is_err());
        assert!(ensure_read_only_sql("selection").is_err());
        assert!(ensure_read_only_sql("select created_at from t").is_ok());
        assert!(is_read_only_redis("get foo"));
        assert!(!is_read_only_redis("SET foo 1"));
        assert_eq!(build_sample_query("mssql", "dbo", "t", 5), "SELECT TOP 5 * FROM [dbo].[t];");
        assert_eq!(build_sample_query("mysql", "", "t", 5), "SELECT * FROM `t` LIMIT 5;");
        assert_eq!(table_ref("postgres", "public", "a\"b"), "\"public\".\"a\"\"b\"");
        assert!(is_write_sql_for_audit("update t set a=1"));
        assert!(!is_write_sql_for_audit("select 1"));
        assert!(looks_like_mongo_write("db.users.insertOne({})"));
        assert_eq!(db_capabilities("redis")["querySyntax"], "redis-command");
    }

    #[test]
    fn select_into_is_rejected() {
        assert!(ensure_read_only_sql("SELECT * INTO customers_copy FROM customers").is_err());
        assert!(ensure_read_only_sql("select * from t into outfile '/tmp/x'").is_err());
        assert!(ensure_read_only_sql("select interval_col from t").is_ok());
    }

    #[test]
    fn single_statement() {
        use rexa_drivers::Dialect;
        assert!(ensure_single_statement("select 1;", Dialect::Postgres).is_ok());
        assert!(ensure_single_statement("select ';'", Dialect::Postgres).is_ok());
        assert!(ensure_single_statement("select 1; commit; select 2", Dialect::Postgres).is_err());
    }

    #[test]
    fn mongo_allow_list() {
        assert!(ensure_read_only_mongo("").is_ok());
        assert!(ensure_read_only_mongo("db.users.find({}).limit(10)").is_ok());
        assert!(ensure_read_only_mongo("db.users.findOne({\"a\": 1})").is_ok());
        assert!(ensure_read_only_mongo("db.users.countDocuments({})").is_ok());
        assert!(ensure_read_only_mongo("show collections").is_ok());
        assert!(ensure_read_only_mongo(r#"{"collection":"users","filter":{}}"#).is_ok());
        assert!(ensure_read_only_mongo(r#"{"collection":"users","operation":"aggregate","pipeline":[{"$match":{}}]}"#).is_ok());
        assert!(ensure_read_only_mongo("db.users.insertOne({})").is_err());
        assert!(ensure_read_only_mongo("db.users.deleteMany({})").is_err());
        assert!(ensure_read_only_mongo(r#"{"collection":"users","operation":"dropCollection"}"#).is_err());
        assert!(ensure_read_only_mongo(r#"{"collection":"users","operation":"cloneCollection","targetCollection":"x"}"#).is_err());
        assert!(ensure_read_only_mongo(r#"{"collection":"u","operation":"aggregate","pipeline":[{"$out":"x"}]}"#).is_err());
        assert!(ensure_read_only_mongo("db.u.aggregate([{$merge: {into: 'x'}}])").is_err());
        assert!(ensure_read_only_mongo("db.u.aggregate([{$match: {}}])").is_ok());
        assert!(ensure_read_only_mongo("[1]").is_err());
        assert!(ensure_read_only_mongo("drop everything").is_err());
        assert!(looks_like_mongo_write(r#"{"collection":"users","operation":"dropCollection"}"#));
    }
}
