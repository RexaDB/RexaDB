//! Port of `lib/db/postgres-compat/*`: compile Postgres-flavoured SQL to a
//! target dialect. Native SQLite (local + remote) runs every user statement
//! through [`compile_for_sqlite`] so the SQL editor matches the web studio
//! (`compilePostgresQuery(..., "sqlite")`).
//!
//! Pipeline (mirrors `compile.ts`):
//! 1. normalize (`SELECT ALL` → `SELECT *`, strip `;` before set-ops)
//! 2. parse with the PostgreSQL dialect (`sqlparser`)
//! 3. DDL → AST renderers (create/alter/index/drop)
//! 4. DML → string transforms: `::type` casts, `ILIKE`, `$n` → `?`
//!
//! Catalog / transactional statements (`PRAGMA`, `BEGIN`, …) pass through —
//! the web sql-engine never sees them (catalog uses `sqlite-client` directly).

mod ddl;

use crate::Value;
use anyhow::{bail, Context, Result};
use regex::Regex;
use sqlparser::ast::Statement;
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgCompatTarget {
    Postgres,
    Sqlite,
    Mysql,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompiledQuery {
    pub query: String,
    pub params: Vec<Value>,
}

/// Compile for SQLite and return only the rewritten SQL (empty params).
pub fn compile_for_sqlite(sql: &str) -> Result<String> {
    Ok(compile_postgres_query(sql, &[], PgCompatTarget::Sqlite)?.query)
}

/// Port of `compilePostgresQuery`.
pub fn compile_postgres_query(query: &str, params: &[Value], target: PgCompatTarget) -> Result<CompiledQuery> {
    // The text rewrites below are regex based; run them only over SQL code so
    // string literals, quoted identifiers and comments (e.g. a saved grid
    // value `'Costs $5'`) reach the database unchanged.
    let normalized = {
        let masked = MaskedSql::new(query);
        masked.unmask(&normalize_pg_syntax(&masked.code))
    };
    if target == PgCompatTarget::Postgres {
        return Ok(CompiledQuery {
            query: normalized,
            params: params.to_vec(),
        });
    }

    let kind = statement_kind(&normalized);
    if !is_supported_kind(kind) {
        // Pass through PRAGMA / BEGIN / ATTACH / VACUUM / … used by catalog
        // and Driver::transaction. Web sql-engine rejects these; native must not.
        return Ok(CompiledQuery {
            query: normalized,
            params: params.to_vec(),
        });
    }

    let statement = parse_postgres_statement(&normalized)?;

    if is_ddl_statement(&statement) {
        let rendered = ddl::compile_ddl_statement(target, &statement)?;
        return Ok(CompiledQuery {
            query: rendered,
            params: Vec::new(),
        });
    }

    let masked = MaskedSql::new(&normalized);
    let cast_compiled = compile_pg_casts(&masked.code);
    let ilike_compiled = compile_pg_ilike(&cast_compiled);
    assert_supported_returning(&ilike_compiled, target)?;
    let compiled = if target == PgCompatTarget::Sqlite {
        compile_pg_params(&ilike_compiled, params)
    } else {
        // MySQL path: identifiers + upsert (ported lightly for API completeness).
        let mysql = compile_mysql_query(&ilike_compiled)?;
        compile_pg_params(&mysql, params)
    };
    Ok(CompiledQuery {
        query: masked.unmask(&compiled.query),
        params: compiled.params,
    })
}

const MASK_OPEN: char = '\u{E000}';
const MASK_CLOSE: char = '\u{E001}';

/// SQL with the contents of string literals / quoted identifiers and whole
/// comments replaced by private-use placeholders (`\u{E000}<n>\u{E001}`), so
/// regex rewrites can't touch them. Quote characters stay in the code, so
/// patterns like `'[^']*'::type` or `"col" ILIKE` still see a quoted token.
struct MaskedSql {
    code: String,
    parts: Vec<String>,
}

impl MaskedSql {
    fn new(sql: &str) -> Self {
        let mut code = String::with_capacity(sql.len());
        let mut parts = Vec::new();
        let mut push = |code: &mut String, text: &str| {
            code.push(MASK_OPEN);
            code.push_str(&parts.len().to_string());
            code.push(MASK_CLOSE);
            parts.push(text.to_string());
        };
        let mut rest = sql;
        while let Some(c) = rest.chars().next() {
            match c {
                '\'' | '"' | '`' => {
                    // Quoted text; a doubled quote is an escaped quote.
                    let body = &rest[1..];
                    let mut end = None;
                    let mut i = 0;
                    let bytes = body.as_bytes();
                    while i < bytes.len() {
                        if bytes[i] == c as u8 {
                            if bytes.get(i + 1) == Some(&(c as u8)) {
                                i += 2;
                                continue;
                            }
                            end = Some(i);
                            break;
                        }
                        i += 1;
                    }
                    let inner_end = end.unwrap_or(body.len());
                    code.push(c);
                    if inner_end > 0 {
                        push(&mut code, &body[..inner_end]);
                    }
                    match end {
                        Some(e) => {
                            code.push(c);
                            rest = &body[e + 1..];
                        }
                        None => rest = "",
                    }
                }
                '-' if rest.starts_with("--") => {
                    let end = rest.find('\n').unwrap_or(rest.len());
                    push(&mut code, &rest[..end]);
                    rest = &rest[end..];
                }
                '/' if rest.starts_with("/*") => {
                    let end = rest[2..].find("*/").map(|i| i + 4).unwrap_or(rest.len());
                    push(&mut code, &rest[..end]);
                    rest = &rest[end..];
                }
                _ => {
                    code.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        Self { code, parts }
    }

    fn unmask(&self, code: &str) -> String {
        if self.parts.is_empty() {
            return code.to_string();
        }
        let mut out = String::with_capacity(code.len());
        let mut rest = code;
        while let Some(start) = rest.find(MASK_OPEN) {
            out.push_str(&rest[..start]);
            let after = &rest[start + MASK_OPEN.len_utf8()..];
            match after.find(MASK_CLOSE).and_then(|end| Some((end, after[..end].parse::<usize>().ok()?))) {
                Some((end, n)) if n < self.parts.len() => {
                    out.push_str(&self.parts[n]);
                    rest = &after[end + MASK_CLOSE.len_utf8()..];
                }
                _ => {
                    out.push(MASK_OPEN);
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }
}

fn parse_postgres_statement(query: &str) -> Result<Statement> {
    let dialect = PostgreSqlDialect {};
    let mut stmts = Parser::parse_sql(&dialect, query).with_context(|| format!("Failed to parse Postgres SQL: {query}"))?;
    if stmts.is_empty() {
        bail!("Failed to parse Postgres SQL: empty statement");
    }
    if stmts.len() > 1 {
        // Match pgsql-ast-parser parseFirst: first statement only.
        return Ok(stmts.remove(0));
    }
    Ok(stmts.remove(0))
}

fn is_ddl_statement(statement: &Statement) -> bool {
    matches!(
        statement,
        Statement::CreateTable(_)
            | Statement::AlterTable(_)
            | Statement::CreateIndex(_)
            | Statement::CreateSchema { .. }
            | Statement::Drop {
                object_type: sqlparser::ast::ObjectType::Table | sqlparser::ast::ObjectType::Index,
                ..
            }
    )
}

fn statement_kind(query: &str) -> &str {
    let trimmed = query.trim_start();
    let end = trimmed.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(trimmed.len());
    // Keep a static empty for the lifetime; kinds are compared case-insensitively via bytes.
    // We return a slice of the input for the caller to upper-case.
    &trimmed[..end]
}

fn is_supported_kind(kind: &str) -> bool {
    matches!(
        kind.to_ascii_uppercase().as_str(),
        "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "CREATE" | "ALTER" | "DROP" | "WITH"
    )
}

fn normalize_pg_syntax(query: &str) -> String {
    static SELECT_ALL: OnceLock<Regex> = OnceLock::new();
    static SET_OP_SEMI: OnceLock<Regex> = OnceLock::new();
    let select_all = SELECT_ALL.get_or_init(|| Regex::new(r"(?i)SELECT\s+ALL\s+FROM").unwrap());
    let set_op_semi = SET_OP_SEMI.get_or_init(|| Regex::new(r"(?i);\s*(UNION ALL|UNION|INTERSECT|EXCEPT)\b").unwrap());
    let s = select_all.replace_all(query, "SELECT * FROM");
    set_op_semi.replace_all(&s, " $1").into_owned()
}

fn compile_pg_casts(query: &str) -> String {
    // Port of casts.ts PG_CAST_RE.
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"(\$\d+|\?|"[^"]+"|`[^`]+`|'[^']*'|\b[a-zA-Z_][\w.]*\b|\([^()]+\))::([a-zA-Z_][\w]*)"#).unwrap()
    });
    re.replace_all(query, |caps: &regex::Captures| {
        let expr = &caps[1];
        let mapped = map_cast_type(&caps[2]);
        format!("CAST({expr} AS {mapped})")
    })
    .into_owned()
}

fn map_cast_type(raw_type: &str) -> String {
    match raw_type.trim().to_ascii_lowercase().as_str() {
        "int4" | "integer" => "INTEGER".into(),
        "int8" | "bigint" => "BIGINT".into(),
        "float4" | "float8" | "numeric" | "decimal" => "DECIMAL".into(),
        "bool" | "boolean" => "BOOLEAN".into(),
        "jsonb" => "JSON".into(),
        _ => raw_type.to_ascii_uppercase(),
    }
}

fn compile_pg_ilike(query: &str) -> String {
    // Port of ilike.ts PG_ILIKE_RE.
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(\([^()]+\)|"[^"]+"|`[^`]+`|\b[a-zA-Z_][\w.]*\b)\s+(NOT\s+)?ILIKE\s+(\$\d+|\?|'[^']*'|\([^()]+\)|"[^"]+"|`[^`]+`|\b[a-zA-Z_][\w.]*\b)"#,
        )
        .unwrap()
    });
    re.replace_all(query, |caps: &regex::Captures| {
        let left = &caps[1];
        let not_word = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let right = &caps[3];
        let not = if not_word.is_empty() { "" } else { "NOT " };
        format!("LOWER({left}) {not}LIKE LOWER({right})")
    })
    .into_owned()
}

fn compile_pg_params(query: &str, params: &[Value]) -> CompiledQuery {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\$(\d+)").unwrap());
    let mut compiled_params = Vec::new();
    let compiled_query = re
        .replace_all(query, |caps: &regex::Captures| {
            let index: usize = caps[1].parse().unwrap_or(0);
            if index >= 1 {
                compiled_params.push(params.get(index - 1).cloned().unwrap_or(Value::Null));
            } else {
                compiled_params.push(Value::Null);
            }
            "?"
        })
        .into_owned();
    CompiledQuery {
        query: compiled_query,
        params: compiled_params,
    }
}

fn assert_supported_returning(query: &str, target: PgCompatTarget) -> Result<()> {
    if target != PgCompatTarget::Mysql {
        return Ok(());
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)\bRETURNING\b").unwrap());
    if re.is_match(query) {
        bail!("PostgreSQL RETURNING is not supported for MySQL yet.");
    }
    Ok(())
}

fn compile_mysql_query(query: &str) -> Result<String> {
    // Minimal port: double-quote → backtick + ON CONFLICT DO NOTHING → INSERT IGNORE.
    // Full mysql-upsert/identifiers live in the web stack; extend when MySQL
    // sql-engine parity is needed in native.
    let with_upsert = compile_mysql_upsert(query)?;
    Ok(compile_mysql_identifiers(&with_upsert))
}

fn compile_mysql_upsert(query: &str) -> Result<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?is)^(\s*insert\s+into\b)(.*?)(\bon\s+conflict\b.*)$").unwrap());
    if let Some(caps) = re.captures(query) {
        let head = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let mid = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let tail = caps.get(3).map(|m| m.as_str()).unwrap_or("").to_ascii_lowercase();
        if tail.contains("do nothing") {
            // "insert into" → "insert IGNORE into"
            let rewritten_head = Regex::new(r"(?i)^\s*insert\s+into\b")
                .unwrap()
                .replace(head, "insert IGNORE into");
            return Ok(format!("{rewritten_head}{mid}"));
        }
        bail!("PostgreSQL ON CONFLICT forms other than DO NOTHING are not supported for MySQL yet.");
    }
    Ok(query.to_string())
}

fn compile_mysql_identifiers(query: &str) -> String {
    // Replace "ident" with `ident` outside strings — simple scan matching web intent.
    // Char-based so non-ASCII text (and mask placeholders) survive.
    let mut out = String::with_capacity(query.len());
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            out.push('\'');
            while let Some(ch) = chars.next() {
                out.push(ch);
                if ch == '\'' {
                    if chars.peek() == Some(&'\'') {
                        out.push(chars.next().unwrap());
                        continue;
                    }
                    break;
                }
            }
            continue;
        }
        if c == '"' {
            out.push('`');
            while let Some(ch) = chars.next() {
                if ch == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        out.push('"');
                        continue;
                    }
                    out.push('`');
                    break;
                }
                out.push(ch);
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn compiles_sqlite_returning_and_params() {
        let compiled = compile_postgres_query(
            r#"insert into "users" ("name") values ($1) returning "id", "name""#,
            &[text("a")],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"insert into "users" ("name") values (?) returning "id", "name""#
        );
        assert_eq!(compiled.params, vec![text("a")]);
    }

    #[test]
    fn compiles_sqlite_casts_and_ilike() {
        let compiled = compile_postgres_query(
            r#"select "name"::text from "users" where "email" ilike $1"#,
            &[text("%a%")],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"select CAST("name" AS TEXT) from "users" where LOWER("email") LIKE LOWER(?)"#
        );
        assert_eq!(compiled.params, vec![text("%a%")]);
    }

    #[test]
    fn compiles_create_table_for_sqlite() {
        let compiled = compile_postgres_query(
            r#"create table "posts" ("id" serial primary key, "user_id" integer references "users"("id"), "slug" text unique)"#,
            &[],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"CREATE TABLE "posts" ("id" INTEGER PRIMARY KEY AUTOINCREMENT, "user_id" INTEGER REFERENCES "users"("id"), "slug" TEXT UNIQUE)"#
        );
    }

    #[test]
    fn preserves_referential_actions_on_sqlite_create() {
        let compiled = compile_postgres_query(
            "CREATE TABLE c(id INTEGER PRIMARY KEY, p_id INTEGER REFERENCES p(id) ON DELETE CASCADE)",
            &[],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"CREATE TABLE "c" ("id" INTEGER PRIMARY KEY, "p_id" INTEGER REFERENCES "p"("id") ON DELETE CASCADE)"#
        );
    }

    #[test]
    fn compiles_alter_rename_column_for_sqlite() {
        let compiled = compile_postgres_query(
            r#"alter table "users" rename column "full_name" to "name""#,
            &[],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"ALTER TABLE "users" RENAME COLUMN "full_name" TO "name""#
        );
    }

    #[test]
    fn rejects_alter_column_type_for_sqlite() {
        let err = compile_postgres_query(
            r#"alter table "users" alter column "name" type varchar(255)"#,
            &[],
            PgCompatTarget::Sqlite,
        )
        .unwrap_err();
        assert!(err.to_string().contains("ALTER COLUMN TYPE is not safely supported"));
    }

    #[test]
    fn rejects_sqlite_alter_add_constraint() {
        let err = compile_postgres_query(
            r#"alter table "users" add constraint "users_email_unique" unique ("email")"#,
            &[],
            PgCompatTarget::Sqlite,
        )
        .unwrap_err();
        assert!(err.to_string().contains("SQLite does not safely support ALTER TABLE ADD CONSTRAINT"));
    }

    #[test]
    fn leaves_quoted_text_and_comments_alone() {
        let compiled = compile_postgres_query(
            r#"update "t" set "note" = 'Costs $5 a::int x ilike y', "$1 col" = $1 -- keep $2
/* and $3::text */ where "id" = $2"#,
            &[text("a"), Value::Int(7)],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"update "t" set "note" = 'Costs $5 a::int x ilike y', "$1 col" = ? -- keep $2
/* and $3::text */ where "id" = ?"#
        );
        assert_eq!(compiled.params, vec![text("a"), Value::Int(7)]);
    }

    #[test]
    fn rewrites_around_quoted_text() {
        let compiled = compile_postgres_query(
            r#"select 'it''s $1'::text, "a""b" ilike 'x%' from "t" where c = 'select all from'"#,
            &[],
            PgCompatTarget::Sqlite,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            r#"select CAST('it''s $1' AS TEXT), LOWER("a""b") LIKE LOWER('x%') from "t" where c = 'select all from'"#
        );
        assert!(compiled.params.is_empty());
    }

    #[test]
    fn mysql_identifiers_keep_quoted_contents() {
        let compiled = compile_postgres_query(r#"select "a $1" from "t" where x = '$2' and y = $1"#, &[Value::Int(1)], PgCompatTarget::Mysql).unwrap();
        assert_eq!(compiled.query, "select `a $1` from `t` where x = '$2' and y = ?");
    }

    fn sqlite(sql: &str) -> Result<String> {
        compile_for_sqlite(sql)
    }

    #[test]
    fn sqlite_create_table_keeps_if_not_exists_and_column_rules() {
        assert_eq!(
            sqlite(r#"create table if not exists "t" ("id" integer primary key, "qty" integer not null check ("qty" > 0), "total" integer generated always as ("qty" * 2) stored, "name" text collate nocase)"#).unwrap(),
            r#"CREATE TABLE IF NOT EXISTS "t" ("id" INTEGER PRIMARY KEY, "qty" INTEGER NOT NULL CHECK ("qty" > 0), "total" INTEGER GENERATED ALWAYS AS ("qty" * 2) STORED, "name" TEXT COLLATE nocase)"#
        );
        assert_eq!(sqlite("create temp table t (id integer)").unwrap(), r#"CREATE TEMPORARY TABLE "t" ("id" INTEGER)"#);
        assert_eq!(sqlite("create table t (id integer primary key) without rowid").unwrap(), r#"CREATE TABLE "t" ("id" INTEGER PRIMARY KEY) WITHOUT ROWID"#);
        assert_eq!(sqlite("create table t2 as select 1 as x").unwrap(), r#"CREATE TABLE "t2" AS SELECT 1 AS x"#);
    }

    #[test]
    fn sqlite_add_column_keeps_unique_and_references() {
        assert_eq!(
            sqlite(r#"alter table "c" add column "p_id" integer references "p"("id") on delete cascade"#).unwrap(),
            r#"ALTER TABLE "c" ADD COLUMN "p_id" INTEGER REFERENCES "p"("id") ON DELETE CASCADE"#
        );
        assert_eq!(sqlite(r#"alter table "c" add column "code" text unique"#).unwrap(), r#"ALTER TABLE "c" ADD COLUMN "code" TEXT UNIQUE"#);
        assert_eq!(sqlite(r#"alter table "c" add column "n" integer check (n >= 0)"#).unwrap(), r#"ALTER TABLE "c" ADD COLUMN "n" INTEGER CHECK (n >= 0)"#);
    }

    #[test]
    fn sqlite_rejects_unrenderable_column_options() {
        assert!(sqlite("create table t (id integer generated always as identity)").is_err());
    }

    /// The compiled DDL must really run on SQLite with its constraints intact.
    #[test]
    fn sqlite_compiled_ddl_enforces_constraints() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let create = sqlite(r#"create table if not exists "t" ("id" integer primary key, "qty" integer check ("qty" > 0), "code" text unique)"#).unwrap();
        conn.execute_batch(&create).unwrap();
        conn.execute_batch(&create).unwrap(); // IF NOT EXISTS: repeatable
        assert!(conn.execute("insert into t (qty) values (0)", []).is_err());
        conn.execute("insert into t (qty, code) values (1, 'a')", []).unwrap();
        assert!(conn.execute("insert into t (qty, code) values (2, 'a')", []).is_err());
        let update = compile_postgres_query(r#"update "t" set "code" = 'Costs $5' where "id" = $1"#, &[Value::Int(1)], PgCompatTarget::Sqlite).unwrap();
        assert_eq!(update.query, r#"update "t" set "code" = 'Costs $5' where "id" = ?"#);
        conn.execute(&update.query, [1]).unwrap();
        let code: String = conn.query_row("select code from t where id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(code, "Costs $5");
    }

    #[test]
    fn passes_through_pragma() {
        let compiled = compile_postgres_query("PRAGMA database_list", &[], PgCompatTarget::Sqlite).unwrap();
        assert_eq!(compiled.query, "PRAGMA database_list");
    }

    #[test]
    fn postgres_target_is_passthrough() {
        let q = r#"select "name"::text from "users" where "email" ilike $1"#;
        let compiled = compile_postgres_query(q, &[text("%a%")], PgCompatTarget::Postgres).unwrap();
        assert_eq!(compiled.query, q);
        assert_eq!(compiled.params, vec![text("%a%")]);
    }

    #[test]
    fn compiles_mysql_select_ilike() {
        let compiled = compile_postgres_query(
            r#"select "name" from "users" where "email" ilike $1 and id = $2"#,
            &[text("%a%"), Value::Int(7)],
            PgCompatTarget::Mysql,
        )
        .unwrap();
        assert_eq!(
            compiled.query,
            "select `name` from `users` where LOWER(`email`) LIKE LOWER(?) and id = ?"
        );
        assert_eq!(compiled.params, vec![text("%a%"), Value::Int(7)]);
    }
}
