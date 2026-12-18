//! Fake data generator: fill a table with realistic rows.
//!
//! Values are picked per column from its *name* first (`email`, `first_name`,
//! `phone`, `price`, `status`, …) and its *type* second, so `users.email`
//! gets unique addresses and `orders.total` gets money amounts. Foreign keys
//! are filled from values that already exist in the referenced table, enums
//! from their labels, and identity / serial / generated columns are left to
//! the database. Output is deterministic for a given seed.

use anyhow::{bail, Result};
use rexa_drivers::{ColumnDetail, Dialect, Driver, ForeignKey, TableRef};
use std::collections::HashMap;
use std::sync::Arc;

/// Small deterministic PRNG (xorshift64*): the same seed gives the same rows.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() % ((hi - lo) as u64 + 1)) as i64
    }
    pub fn float(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.float() < p
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next_u64() % items.len() as u64) as usize]
    }
}

const FIRST: &[&str] = &[
    "Ada", "Grace", "Linus", "Margaret", "Alan", "Katherine", "Dennis", "Barbara", "Ken", "Frances", "Tim", "Radia", "Guido", "Hedy", "James", "Sofia",
    "Mateo", "Aisha", "Noah", "Yuki", "Omar", "Elena", "Lucas", "Priya", "Liam", "Chloe", "Diego", "Mia", "Arjun", "Zoe",
];
const LAST: &[&str] = &[
    "Lovelace", "Hopper", "Torvalds", "Hamilton", "Turing", "Johnson", "Ritchie", "Liskov", "Thompson", "Allen", "Berners-Lee", "Perlman", "van Rossum",
    "Lamarr", "Gosling", "Garcia", "Silva", "Khan", "Tanaka", "Haddad", "Rossi", "Martin", "Patel", "Murphy", "Dubois", "Moreno", "Weber", "Sharma", "Kim",
];
const DOMAINS: &[&str] = &["example.com", "example.org", "mail.test", "acme.io", "inbox.dev"];
const CITIES: &[&str] = &["Lisbon", "Austin", "Berlin", "Tokyo", "Toronto", "Nairobi", "São Paulo", "Sydney", "Seoul", "Dublin", "Cairo", "Oslo"];
const COUNTRIES: &[&str] = &["PT", "US", "DE", "JP", "CA", "KE", "BR", "AU", "KR", "IE", "EG", "NO"];
const STREETS: &[&str] = &["Main St", "Oak Ave", "Elm Rd", "Maple Dr", "Cedar Ln", "Pine Ct", "Harbor Way", "Hill St"];
const COMPANIES: &[&str] = &["Acme", "Globex", "Initech", "Umbrella", "Hooli", "Stark Industries", "Wayne Enterprises", "Soylent", "Vandelay", "Wonka"];
const WORDS: &[&str] = &[
    "quick", "data", "cloud", "fast", "simple", "smart", "secure", "modern", "green", "bright", "query", "table", "index", "stream", "pixel", "rocket",
    "garden", "river", "signal", "orbit", "spark", "harbor", "matrix", "vector", "atlas", "nova", "pulse", "echo", "delta", "prism",
];
const STATUSES: &[&str] = &["active", "pending", "inactive", "archived"];
const ORDER_STATUSES: &[&str] = &["pending", "paid", "shipped", "delivered", "cancelled"];
const COLORS: &[&str] = &["red", "green", "blue", "orange", "purple", "teal", "black", "white"];
const CURRENCIES: &[&str] = &["USD", "EUR", "GBP", "JPY", "BRL"];

/// What the generator knows about one column.
#[derive(Debug, Clone, PartialEq)]
pub struct SeedColumn {
    pub name: String,
    /// Lower-cased declared type (`character varying(255)`, `int4`, `enum('a','b')`).
    pub ty: String,
    pub nullable: bool,
    pub unique: bool,
    pub max_len: Option<usize>,
    pub enum_values: Vec<String>,
    /// Referenced `(schema, table, column)` when this column is a foreign key.
    pub fk: Option<(String, String, String)>,
}

/// Columns the database fills itself (identity, serial/autoincrement, generated)
/// are dropped from the insert.
fn db_fills(c: &ColumnDetail) -> bool {
    let default = c.column_default.as_deref().unwrap_or("").to_ascii_lowercase();
    c.is_identity
        || c.generation_expression.as_deref().is_some_and(|g| !g.trim().is_empty())
        || default.contains("nextval(")
        || c.extra.as_deref().is_some_and(|e| e.to_ascii_lowercase().contains("auto_increment"))
        // SQLite INTEGER PRIMARY KEY is the rowid alias.
        || (c.is_primary_key && c.data_type.eq_ignore_ascii_case("integer") && default.is_empty() && c.full_type.eq_ignore_ascii_case("integer"))
        // Primary keys with a database default (gen_random_uuid(), uuid()) keep it.
        || (c.is_primary_key && !default.is_empty())
}

fn parse_mysql_enum(ty: &str) -> Vec<String> {
    let t = ty.trim();
    let Some(inner) = t.strip_prefix("enum(").or_else(|| t.strip_prefix("set(")).and_then(|r| r.strip_suffix(')')) else { return Vec::new() };
    inner.split(',').map(|v| v.trim().trim_matches('\'').replace("''", "'")).filter(|v| !v.is_empty()).collect()
}

/// Build the generator's column list from the catalog.
pub fn plan_columns(details: &[ColumnDetail], fks: &[ForeignKey], enums: &HashMap<String, Vec<String>>) -> (Vec<SeedColumn>, Vec<String>) {
    let mut cols = Vec::new();
    let mut skipped = Vec::new();
    for c in details {
        if db_fills(c) {
            skipped.push(c.column_name.clone());
            continue;
        }
        let ty = c.display_type().to_ascii_lowercase();
        let mut enum_values = parse_mysql_enum(&ty);
        if enum_values.is_empty() {
            if let Some(v) = c.udt_name.as_ref().and_then(|u| enums.get(u)) {
                enum_values = v.clone();
            }
        }
        let fk = fks.iter().find(|f| f.column_name == c.column_name).map(|f| (f.foreign_table_schema.clone(), f.foreign_table_name.clone(), f.foreign_column_name.clone()));
        cols.push(SeedColumn {
            name: c.column_name.clone(),
            ty,
            nullable: c.is_nullable,
            unique: c.is_unique || c.is_primary_key,
            max_len: c.character_maximum_length.and_then(|l| usize::try_from(l).ok()).filter(|l| *l > 0),
            enum_values,
            fk,
        });
    }
    (cols, skipped)
}

fn words(rng: &mut Rng, n: usize) -> String {
    (0..n).map(|_| *rng.pick(WORDS)).collect::<Vec<_>>().join(" ")
}

fn sentence(rng: &mut Rng) -> String {
    let n = rng.range(6, 14) as usize;
    let mut s = words(rng, n);
    if let Some(f) = s.get_mut(0..1) {
        f.make_ascii_uppercase();
    }
    s.push('.');
    s
}

fn uuid(rng: &mut Rng) -> String {
    let (a, b) = (rng.next_u64(), rng.next_u64());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (a >> 32) as u32,
        (a >> 16) as u16,
        (a & 0xfff) as u16,
        (0x8000 | (b >> 48) as u16 & 0x3fff),
        b & 0xffff_ffff_ffff
    )
}

fn date(rng: &mut Rng) -> chrono::NaiveDate {
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap_or_default();
    today - chrono::Duration::days(rng.range(0, 3 * 365))
}

/// Generated value + whether it must be written as a bare (unquoted) literal.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Num(String),
    Bool(bool),
    Text(String),
}

impl Val {
    pub fn text(&self) -> Option<String> {
        match self {
            Val::Null => None,
            Val::Num(s) | Val::Text(s) => Some(s.clone()),
            Val::Bool(b) => Some(b.to_string()),
        }
    }

    pub fn literal(&self, dialect: Dialect) -> String {
        match self {
            Val::Null => "NULL".into(),
            Val::Num(n) => n.clone(),
            Val::Bool(b) => match dialect {
                Dialect::Postgres | Dialect::Trino | Dialect::DuckDb => if *b { "TRUE" } else { "FALSE" }.into(),
                _ => if *b { "1" } else { "0" }.into(),
            },
            Val::Text(s) => dialect.quote_str(s),
        }
    }
}

fn int_range_for(name: &str, ty: &str) -> (i64, i64) {
    if name.contains("age") {
        (18, 85)
    } else if name.contains("rating") || name.contains("stars") || name.contains("score") {
        (1, 5)
    } else if name.contains("qty") || name.contains("quantity") || name.contains("count") {
        (1, 20)
    } else if name.contains("year") {
        (1990, 2026)
    } else if ty.contains("smallint") || ty.contains("int2") || ty.contains("tinyint") {
        (0, 100)
    } else {
        (1, 10_000)
    }
}

/// One value for `col` in row `i`.
pub fn generate(col: &SeedColumn, i: usize, rng: &mut Rng, fk_pool: &[String]) -> Val {
    let name = col.name.to_ascii_lowercase();
    let ty = col.ty.as_str();
    if let Some(_) = &col.fk {
        if fk_pool.is_empty() {
            return Val::Null;
        }
        if col.nullable && rng.chance(0.05) {
            return Val::Null;
        }
        let v = rng.pick(fk_pool).clone();
        return if v.parse::<f64>().is_ok() && !ty.contains("char") && !ty.contains("text") && !ty.contains("uuid") { Val::Num(v) } else { Val::Text(v) };
    }
    if !col.enum_values.is_empty() {
        return Val::Text(rng.pick(&col.enum_values).clone());
    }
    // Some NULLs in optional, non-unique, non-key columns.
    if col.nullable && !col.unique && rng.chance(0.08) {
        return Val::Null;
    }
    let first = *rng.pick(FIRST);
    let last = *rng.pick(LAST);
    let fit = |s: String| -> Val {
        match col.max_len {
            Some(m) if s.chars().count() > m => Val::Text(s.chars().take(m).collect()),
            _ => Val::Text(s),
        }
    };
    let is_text = ty.contains("char") || ty.contains("text") || ty.contains("string") || ty.is_empty() || ty == "clob" || ty == "name";
    let is_int = ty.contains("int") || ty.contains("serial") || ty == "bigint" || ty == "integer" || ty.starts_with("number(") && !ty.contains(',');
    let is_num = ty.contains("numeric") || ty.contains("decimal") || ty.contains("real") || ty.contains("double") || ty.contains("float") || ty.contains("money") || ty == "number";
    let is_bool = ty.contains("bool") || ty == "bit" || ty == "tinyint(1)";
    let is_uuid = ty.contains("uuid") || ty == "uniqueidentifier";
    let is_json = ty.contains("json");
    let is_ts = ty.contains("timestamp") || ty.contains("datetime");
    let is_date = !is_ts && ty.contains("date");
    let is_time = !is_ts && ty.starts_with("time");

    if is_bool {
        return Val::Bool(rng.chance(0.5));
    }
    if is_uuid {
        return Val::Text(uuid(rng));
    }
    if is_json {
        return Val::Text(format!("{{\"source\":\"seed\",\"tag\":\"{}\",\"n\":{}}}", rng.pick(WORDS), rng.range(1, 100)));
    }
    if is_ts {
        let d = date(rng);
        return Val::Text(format!("{} {:02}:{:02}:{:02}", d.format("%Y-%m-%d"), rng.range(0, 23), rng.range(0, 59), rng.range(0, 59)));
    }
    if is_date {
        return Val::Text(date(rng).format("%Y-%m-%d").to_string());
    }
    if is_time {
        return Val::Text(format!("{:02}:{:02}:00", rng.range(0, 23), rng.range(0, 59)));
    }
    if ty.contains("[]") || ty == "array" {
        return Val::Text("{}".into());
    }
    if ty.contains("bytea") || ty.contains("blob") || ty.contains("binary") {
        return if col.nullable { Val::Null } else { Val::Text(String::new()) };
    }
    if is_int {
        if col.unique {
            return Val::Num((i + 1).to_string());
        }
        let (lo, hi) = int_range_for(&name, ty);
        return Val::Num(rng.range(lo, hi).to_string());
    }
    if is_num {
        let v = if name.contains("lat") {
            rng.float() * 180. - 90.
        } else if name.contains("lng") || name.contains("lon") {
            rng.float() * 360. - 180.
        } else if name.contains("rate") || name.contains("pct") || name.contains("percent") || name.contains("discount") {
            rng.float() * 100.
        } else if name.contains("rating") || name.contains("score") {
            1. + rng.float() * 4.
        } else {
            (rng.range(100, 100_000) as f64) / 100.
        };
        return Val::Num(format!("{v:.2}"));
    }
    if !is_text {
        // Unknown types: let the database cast a short string.
        return if col.nullable { Val::Null } else { fit(format!("{}-{i}", rng.pick(WORDS))) };
    }
    let unique_suffix = |s: String| if col.unique { format!("{s}-{}", i + 1) } else { s };
    let v = if name.contains("email") {
        format!("{}.{}{}@{}", first.to_lowercase(), last.to_lowercase().replace([' ', '-'], ""), i + 1, rng.pick(DOMAINS))
    } else if name == "first_name" || name == "firstname" || name == "given_name" {
        unique_suffix(first.to_string())
    } else if name == "last_name" || name == "lastname" || name == "surname" || name == "family_name" {
        unique_suffix(last.to_string())
    } else if name.contains("username") || name == "login" || name == "handle" {
        format!("{}{}{}", first.to_lowercase(), last.chars().next().unwrap_or('x').to_ascii_lowercase(), i + 1)
    } else if name == "name" || name.contains("full_name") || name == "display_name" || name.contains("customer_name") || name.contains("contact") {
        unique_suffix(format!("{first} {last}"))
    } else if name.contains("company") || name.contains("organization") || name.contains("org_name") {
        unique_suffix(format!("{} {}", rng.pick(COMPANIES), rng.pick(&["Inc", "LLC", "Ltd", "GmbH", "Co"])))
    } else if name.contains("phone") || name.contains("mobile") || name.contains("tel") {
        format!("+1-555-{:03}-{:04}", rng.range(100, 999), (i * 37 + rng.range(0, 36) as usize) % 10_000)
    } else if name.contains("city") {
        rng.pick(CITIES).to_string()
    } else if name.contains("country") {
        rng.pick(COUNTRIES).to_string()
    } else if name.contains("street") || name.contains("address") {
        format!("{} {}", rng.range(1, 9999), rng.pick(STREETS))
    } else if name.contains("zip") || name.contains("postal") || name.contains("postcode") {
        format!("{:05}", rng.range(1000, 99_999))
    } else if name.contains("url") || name.contains("website") || name.contains("link") {
        format!("https://{}.example.com/{}", rng.pick(WORDS), i + 1)
    } else if name.contains("avatar") || name.contains("image") || name.contains("photo") || name.contains("picture") {
        format!("https://picsum.photos/seed/{}/200", i + 1)
    } else if name.contains("color") || name.contains("colour") {
        rng.pick(COLORS).to_string()
    } else if name.contains("currency") {
        rng.pick(CURRENCIES).to_string()
    } else if name == "status" || name.ends_with("_status") || name == "state" {
        if name.contains("order") || name.contains("payment") { rng.pick(ORDER_STATUSES) } else { rng.pick(STATUSES) }.to_string()
    } else if name.contains("ip") && (name == "ip" || name.contains("ip_") || name.ends_with("_ip")) {
        format!("10.{}.{}.{}", rng.range(0, 255), rng.range(0, 255), rng.range(1, 254))
    } else if name.contains("slug") || name.contains("sku") || name.contains("code") {
        format!("{}-{}-{}", rng.pick(WORDS), rng.pick(WORDS), i + 1)
    } else if name.contains("title") || name.contains("subject") || name.contains("headline") || name.contains("product") || name.ends_with("name") {
        unique_suffix({
            let mut w = words(rng, 3);
            if let Some(f) = w.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            w
        })
    } else if name.contains("desc") || name.contains("bio") || name.contains("note") || name.contains("comment") || name.contains("body") || name.contains("content") || name.contains("message") || name.contains("summary") {
        sentence(rng)
    } else if name.contains("password") || name.contains("hash") || name.contains("token") || name.contains("secret") {
        format!("{:016x}{:016x}", rng.next_u64(), rng.next_u64())
    } else {
        unique_suffix(words(rng, 2))
    };
    fit(v)
}

/// Generate `n` rows (pure; `fk_pools` keyed by column name).
pub fn generate_rows(cols: &[SeedColumn], n: usize, seed: u64, offset: usize, fk_pools: &HashMap<String, Vec<String>>) -> Vec<Vec<Val>> {
    let mut rng = Rng::new(seed ^ (offset as u64).wrapping_mul(0x5851_F42D_4C95_7F2D));
    let empty = Vec::new();
    (0..n).map(|i| cols.iter().map(|c| generate(c, offset + i, &mut rng, fk_pools.get(&c.name).unwrap_or(&empty))).collect()).collect()
}

/// Multi-row INSERTs, `batch` rows per statement.
pub fn build_inserts(dialect: Dialect, table_ref: &str, cols: &[SeedColumn], rows: &[Vec<Val>], batch: usize) -> Vec<String> {
    let names = cols.iter().map(|c| dialect.quote_ident(&c.name)).collect::<Vec<_>>().join(", ");
    rows.chunks(batch.max(1))
        .map(|chunk| {
            let values = chunk.iter().map(|r| format!("({})", r.iter().map(|v| v.literal(dialect)).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(",\n  ");
            if cols.is_empty() {
                // Every column is filled by the database.
                match dialect {
                    Dialect::MySql => format!("INSERT INTO {table_ref} () VALUES {}", chunk.iter().map(|_| "()").collect::<Vec<_>>().join(", ")),
                    _ => chunk.iter().map(|_| format!("INSERT INTO {table_ref} DEFAULT VALUES")).collect::<Vec<_>>().join(";\n"),
                }
            } else {
                format!("INSERT INTO {table_ref} ({names}) VALUES\n  {values}")
            }
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct SeedPlan {
    pub columns: Vec<SeedColumn>,
    /// Columns the database fills (identity, serial, generated, defaulted keys).
    pub skipped: Vec<String>,
    pub fk_pools: HashMap<String, Vec<String>>,
    /// Foreign keys whose referenced table has no rows yet.
    pub empty_parents: Vec<String>,
}

async fn query_texts(driver: &Arc<dyn Driver>, sql: &str, limit: usize) -> Result<Vec<String>> {
    let r = match driver.execute_readonly(sql, limit).await {
        Ok(r) => r,
        Err(_) => driver.execute(sql, limit).await?,
    };
    Ok(r.first_column())
}

/// Read the catalog and sample foreign-key parents.
pub async fn plan(driver: &Arc<dyn Driver>, schema: &str, table: &str) -> Result<SeedPlan> {
    let tref = TableRef::new(schema, table);
    let details = driver.table_structure(&tref).await?;
    if details.is_empty() {
        bail!("Table {table} has no columns (or does not exist).");
    }
    let fks = driver.foreign_keys(&tref).await.unwrap_or_default();
    let enums: HashMap<String, Vec<String>> = driver.enums().await.unwrap_or_default().into_iter().map(|e| (e.name, e.values)).collect();
    let (columns, skipped) = plan_columns(&details, &fks, &enums);
    let dialect = driver.dialect();
    let mut fk_pools = HashMap::new();
    let mut empty_parents = Vec::new();
    for c in &columns {
        let Some((fs, ft, fc)) = &c.fk else { continue };
        let fschema = if fs.is_empty() { schema } else { fs.as_str() };
        let sql = format!("SELECT DISTINCT {} FROM {} WHERE {} IS NOT NULL LIMIT 1000", dialect.quote_ident(fc), dialect.table_ref(fschema, ft), dialect.quote_ident(fc));
        let pool = query_texts(driver, &sql, 1000).await.unwrap_or_default();
        if pool.is_empty() {
            empty_parents.push(format!("{ft}.{fc}"));
        }
        fk_pools.insert(c.name.clone(), pool);
    }
    Ok(SeedPlan { columns, skipped, fk_pools, empty_parents })
}

#[derive(Debug, Clone, Default)]
pub struct SeedReport {
    pub inserted: usize,
    pub statements: usize,
    pub skipped: Vec<String>,
}

/// Insert `n` generated rows. Fails before writing when a required (NOT NULL)
/// foreign key points at an empty table.
pub async fn seed_table(driver: &Arc<dyn Driver>, schema: &str, table: &str, n: usize, seed: u64) -> Result<SeedReport> {
    let p = plan(driver, schema, table).await?;
    for c in &p.columns {
        if c.fk.is_some() && !c.nullable && p.fk_pools.get(&c.name).is_none_or(Vec::is_empty) {
            let (_, ft, _) = c.fk.clone().unwrap_or_default();
            bail!("Column {} references {ft}, which is empty. Seed {ft} first.", c.name);
        }
    }
    // Continue numbering after existing rows so unique values don't collide.
    let dialect = driver.dialect();
    let tref = dialect.table_ref(schema, table);
    let offset = query_texts(driver, &format!("SELECT COUNT(*) FROM {tref}"), 1).await.ok().and_then(|v| v.first().and_then(|s| s.parse::<usize>().ok())).unwrap_or(0);
    let rows = generate_rows(&p.columns, n, seed, offset, &p.fk_pools);
    let batch = if dialect == Dialect::Sqlite { 200 } else { 500 };
    let stmts = build_inserts(dialect, &tref, &p.columns, &rows, batch);
    // One transaction: all rows or none.
    driver.transaction(&stmts).await?;
    Ok(SeedReport { inserted: n, statements: stmts.len(), skipped: p.skipped })
}

/// Preview rows without writing (column names + text values).
pub async fn preview(driver: &Arc<dyn Driver>, schema: &str, table: &str, n: usize, seed: u64) -> Result<(Vec<String>, Vec<Vec<Option<String>>>, SeedPlan)> {
    let p = plan(driver, schema, table).await?;
    let rows = generate_rows(&p.columns, n, seed, 0, &p.fk_pools);
    let names = p.columns.iter().map(|c| c.name.clone()).collect();
    Ok((names, rows.iter().map(|r| r.iter().map(Val::text).collect()).collect(), p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str) -> SeedColumn {
        SeedColumn { name: name.into(), ty: ty.into(), nullable: false, unique: false, max_len: None, enum_values: vec![], fk: None }
    }

    #[test]
    fn deterministic_and_typed() {
        let cols = vec![col("email", "varchar(255)"), col("age", "integer"), col("price", "numeric(10,2)"), col("active", "boolean"), col("created_at", "timestamp")];
        let a = generate_rows(&cols, 20, 7, 0, &HashMap::new());
        let b = generate_rows(&cols, 20, 7, 0, &HashMap::new());
        assert_eq!(a, b);
        for (i, r) in a.iter().enumerate() {
            let Val::Text(e) = &r[0] else { panic!() };
            assert!(e.contains('@') && e.contains(&format!("{}@", i + 1)), "{e}");
            let Val::Num(age) = &r[1] else { panic!() };
            assert!((18..=85).contains(&age.parse::<i64>().unwrap()));
            assert!(matches!(r[2], Val::Num(_)));
            assert!(matches!(r[3], Val::Bool(_)));
            let Val::Text(ts) = &r[4] else { panic!() };
            assert_eq!(ts.len(), 19);
        }
        let emails: std::collections::HashSet<_> = a.iter().map(|r| format!("{:?}", r[0])).collect();
        assert_eq!(emails.len(), 20, "emails are unique");
    }

    #[test]
    fn respects_length_enum_and_fk() {
        let mut short = col("description", "varchar(10)");
        short.max_len = Some(10);
        let mut e = col("mood", "mood");
        e.enum_values = vec!["ok".into(), "sad".into()];
        let mut fk = col("customer_id", "integer");
        fk.fk = Some(("public".into(), "customers".into(), "id".into()));
        let pools: HashMap<String, Vec<String>> = [("customer_id".to_string(), vec!["3".to_string(), "9".to_string()])].into();
        for r in generate_rows(&[short, e, fk], 50, 1, 0, &pools) {
            assert!(r[0].text().unwrap().chars().count() <= 10);
            assert!(["ok", "sad"].contains(&r[1].text().unwrap().as_str()));
            assert!(["3", "9"].contains(&r[2].text().unwrap().as_str()));
        }
    }

    #[test]
    fn mysql_enums_and_literals() {
        assert_eq!(parse_mysql_enum("enum('a','it''s')"), vec!["a", "it's"]);
        assert_eq!(Val::Bool(true).literal(Dialect::MySql), "1");
        assert_eq!(Val::Bool(true).literal(Dialect::Postgres), "TRUE");
        assert_eq!(Val::Text("O'Hara".into()).literal(Dialect::Postgres), "'O''Hara'");
        let sql = build_inserts(Dialect::Postgres, "\"t\"", &[col("a", "int")], &[vec![Val::Num("1".into())], vec![Val::Null]], 500);
        assert_eq!(sql, vec!["INSERT INTO \"t\" (\"a\") VALUES\n  (1),\n  (NULL)"]);
    }
}
