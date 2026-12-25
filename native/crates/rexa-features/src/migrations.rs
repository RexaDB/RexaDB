//! Migration generator: snapshot the schema as a *baseline*, change it however
//! you like (table editor, ERD designer, SQL), then turn the difference into a
//! versioned migration file (plain SQL up/down, Drizzle or Prisma layout).
//!
//! View: `migrations`. Baselines live in
//! `<app data>/migrations/<connection id>/baseline.json`.

use crate::lab_ui;
use anyhow::{Context as _, Result};
use gpui::{div, prelude::*, px, App, AppContext, Context, Entity, Window};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_drivers::{Dialect, Driver, TableRef};
use rexa_ui::widgets::InputState;
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, Select, SelectOption, TextInput, Tw, MONO};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnModel {
    pub name: String,
    pub ty: String,
    pub nullable: bool,
    pub default: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexModel {
    pub name: String,
    /// `CREATE INDEX …` when the engine provides it.
    pub definition: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKeyModel {
    pub name: String,
    pub column: String,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_column: String,
    pub on_delete: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableModel {
    pub schema: String,
    pub name: String,
    pub columns: Vec<ColumnModel>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<IndexModel>,
    pub foreign_keys: Vec<ForeignKeyModel>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaModel {
    /// `schema.table` → table.
    pub tables: BTreeMap<String, TableModel>,
    pub captured_at: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Read tables, columns, keys and indexes of `schema` (views excluded).
pub async fn capture(driver: &Arc<dyn Driver>, schema: &str) -> Result<SchemaModel> {
    let mut model = SchemaModel { captured_at: now_ms(), ..Default::default() };
    let indexes = driver.indexes(Some(schema)).await.unwrap_or_default();
    for t in driver.tables(schema).await? {
        if t.is_view {
            continue;
        }
        let tref = TableRef::new(schema, &t.name);
        let cols = driver.table_structure(&tref).await?;
        let fks = driver.foreign_keys(&tref).await.unwrap_or_default();
        let table = TableModel {
            schema: schema.to_string(),
            name: t.name.clone(),
            primary_key: cols.iter().filter(|c| c.is_primary_key).map(|c| c.column_name.clone()).collect(),
            columns: cols
                .iter()
                .map(|c| ColumnModel {
                    name: c.column_name.clone(),
                    ty: c.display_type().to_string(),
                    nullable: c.is_nullable,
                    // Identity/serial defaults are part of the type, not a user default.
                    default: c.column_default.clone().filter(|d| !d.contains("nextval(") && !c.is_identity),
                })
                .collect(),
            indexes: indexes
                .iter()
                .filter(|i| i.table_name == t.name && !i.is_primary)
                .map(|i| IndexModel { name: i.name.clone(), definition: i.definition.clone(), unique: i.is_unique, columns: i.columns.clone() })
                .collect(),
            foreign_keys: fks
                .iter()
                .map(|f| ForeignKeyModel {
                    name: f.constraint_name.clone().unwrap_or_else(|| format!("{}_{}_fkey", t.name, f.column_name)),
                    column: f.column_name.clone(),
                    ref_schema: f.foreign_table_schema.clone(),
                    ref_table: f.foreign_table_name.clone(),
                    ref_column: f.foreign_column_name.clone(),
                    on_delete: f.on_delete.clone().filter(|d| d != "NO ACTION"),
                })
                .collect(),
        };
        model.tables.insert(format!("{schema}.{}", t.name), table);
    }
    Ok(model)
}

fn tref(d: Dialect, t: &TableModel) -> String {
    if d == Dialect::Sqlite && (t.schema == "main" || t.schema.is_empty()) {
        d.quote_ident(&t.name)
    } else {
        d.table_ref(&t.schema, &t.name)
    }
}

fn col_def(d: Dialect, c: &ColumnModel) -> String {
    let mut s = format!("{} {}", d.quote_ident(&c.name), c.ty);
    if !c.nullable {
        s.push_str(" NOT NULL");
    }
    if let Some(def) = &c.default {
        s.push_str(&format!(" DEFAULT {def}"));
    }
    s
}

fn fk_clause(d: Dialect, f: &ForeignKeyModel, schema: &str) -> String {
    let target = if f.ref_schema.is_empty() || (d == Dialect::Sqlite) { d.quote_ident(&f.ref_table) } else { d.table_ref(if f.ref_schema.is_empty() { schema } else { &f.ref_schema }, &f.ref_table) };
    let mut s = format!("CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {target} ({})", d.quote_ident(&f.name), d.quote_ident(&f.column), d.quote_ident(&f.ref_column));
    if let Some(od) = &f.on_delete {
        s.push_str(&format!(" ON DELETE {od}"));
    }
    s
}

fn create_table(d: Dialect, t: &TableModel) -> String {
    let mut parts: Vec<String> = t.columns.iter().map(|c| format!("  {}", col_def(d, c))).collect();
    if !t.primary_key.is_empty() {
        parts.push(format!("  PRIMARY KEY ({})", t.primary_key.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")));
    }
    for f in &t.foreign_keys {
        parts.push(format!("  {}", fk_clause(d, f, &t.schema)));
    }
    format!("CREATE TABLE {} (\n{}\n);", tref(d, t), parts.join(",\n"))
}

fn create_index(d: Dialect, t: &TableModel, i: &IndexModel) -> String {
    if !i.definition.trim().is_empty() && i.definition.to_ascii_uppercase().starts_with("CREATE") {
        let def = i.definition.trim().trim_end_matches(';');
        return format!("{def};");
    }
    format!(
        "CREATE {}INDEX {} ON {} ({});",
        if i.unique { "UNIQUE " } else { "" },
        d.quote_ident(&i.name),
        tref(d, t),
        i.columns.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")
    )
}

fn drop_index(d: Dialect, t: &TableModel, i: &IndexModel) -> String {
    match d {
        Dialect::MySql => format!("DROP INDEX {} ON {};", d.quote_ident(&i.name), tref(d, t)),
        Dialect::Postgres => format!("DROP INDEX {};", d.table_ref(&t.schema, &i.name)),
        _ => format!("DROP INDEX {};", d.quote_ident(&i.name)),
    }
}

/// Statements that turn `from` into `to`. Order: new tables, column changes,
/// index changes, foreign keys, dropped tables last (so FKs are gone first).
pub fn diff(from: &SchemaModel, to: &SchemaModel, d: Dialect) -> Vec<String> {
    let mut out = Vec::new();
    let mut drops = Vec::new();
    let mut fk_adds = Vec::new();
    for (key, t) in &to.tables {
        let Some(old) = from.tables.get(key) else {
            out.push(create_table(d, t));
            for i in &t.indexes {
                out.push(create_index(d, t, i));
            }
            continue;
        };
        let table = tref(d, t);
        for c in &t.columns {
            match old.columns.iter().find(|o| o.name == c.name) {
                None => out.push(format!("ALTER TABLE {table} ADD COLUMN {};", col_def(d, c))),
                Some(o) if o != c => {
                    let col = d.quote_ident(&c.name);
                    match d {
                        Dialect::MySql => out.push(format!("ALTER TABLE {table} MODIFY COLUMN {};", col_def(d, c))),
                        Dialect::Sqlite => out.push(format!("-- SQLite cannot alter column {} in place ({} → {}); rebuild the table to apply this change.", c.name, col_def(d, o), col_def(d, c))),
                        _ => {
                            if o.ty != c.ty {
                                out.push(format!("ALTER TABLE {table} ALTER COLUMN {col} TYPE {} USING {col}::{};", c.ty, c.ty));
                            }
                            if o.nullable != c.nullable {
                                out.push(format!("ALTER TABLE {table} ALTER COLUMN {col} {} NOT NULL;", if c.nullable { "DROP" } else { "SET" }));
                            }
                            if o.default != c.default {
                                out.push(match &c.default {
                                    Some(def) => format!("ALTER TABLE {table} ALTER COLUMN {col} SET DEFAULT {def};"),
                                    None => format!("ALTER TABLE {table} ALTER COLUMN {col} DROP DEFAULT;"),
                                });
                            }
                        }
                    }
                }
                Some(_) => {}
            }
        }
        for o in &old.columns {
            if !t.columns.iter().any(|c| c.name == o.name) {
                out.push(format!("ALTER TABLE {table} DROP COLUMN {};", d.quote_ident(&o.name)));
            }
        }
        for i in &old.indexes {
            if !t.indexes.iter().any(|n| n.name == i.name && n.columns == i.columns && n.unique == i.unique) {
                out.push(drop_index(d, old, i));
            }
        }
        for i in &t.indexes {
            if !old.indexes.iter().any(|o| o.name == i.name && o.columns == i.columns && o.unique == i.unique) {
                out.push(create_index(d, t, i));
            }
        }
        for f in &old.foreign_keys {
            if !t.foreign_keys.contains(f) && d != Dialect::Sqlite {
                let kw = if d == Dialect::MySql { "FOREIGN KEY" } else { "CONSTRAINT" };
                out.push(format!("ALTER TABLE {table} DROP {kw} {};", d.quote_ident(&f.name)));
            }
        }
        for f in &t.foreign_keys {
            if !old.foreign_keys.contains(f) && d != Dialect::Sqlite {
                fk_adds.push(format!("ALTER TABLE {table} ADD {};", fk_clause(d, f, &t.schema)));
            }
        }
    }
    for (key, t) in &from.tables {
        if !to.tables.contains_key(key) {
            drops.push(format!("DROP TABLE {};", tref(d, t)));
        }
    }
    out.extend(fk_adds);
    out.extend(drops);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationFormat {
    /// `<ts>_<name>.up.sql` + `<ts>_<name>.down.sql`
    Sql,
    /// `NNNN_<name>.sql` with `--> statement-breakpoint` separators.
    Drizzle,
    /// `<ts>_<name>/migration.sql`
    Prisma,
}

impl MigrationFormat {
    pub fn id(self) -> &'static str {
        match self {
            MigrationFormat::Sql => "sql",
            MigrationFormat::Drizzle => "drizzle",
            MigrationFormat::Prisma => "prisma",
        }
    }
    pub fn from_id(s: &str) -> MigrationFormat {
        match s {
            "drizzle" => MigrationFormat::Drizzle,
            "prisma" => MigrationFormat::Prisma,
            _ => MigrationFormat::Sql,
        }
    }
}

pub fn slug(name: &str) -> String {
    let s: String = name.trim().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let s = s.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_");
    if s.is_empty() {
        "migration".into()
    } else {
        s
    }
}

/// Write the migration files; returns every path written.
pub fn write_migration(dir: &Path, format: MigrationFormat, name: &str, up: &[String], down: &[String], timestamp: &str) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir).with_context(|| format!("Could not create {}", dir.display()))?;
    let slug = slug(name);
    let header = |kind: &str| format!("-- {kind}: {name}\n-- Generated by RexaDB on {timestamp}\n\n");
    let mut written = Vec::new();
    match format {
        MigrationFormat::Sql => {
            let base = format!("{timestamp}_{slug}");
            let upp = dir.join(format!("{base}.up.sql"));
            let downp = dir.join(format!("{base}.down.sql"));
            std::fs::write(&upp, format!("{}{}\n", header("Up"), up.join("\n\n")))?;
            std::fs::write(&downp, format!("{}{}\n", header("Down"), down.join("\n\n")))?;
            written.extend([upp, downp]);
        }
        MigrationFormat::Drizzle => {
            let next = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().to_string_lossy().split('_').next().and_then(|n| n.parse::<u32>().ok()))
                .max()
                .map_or(0, |n| n + 1);
            let p = dir.join(format!("{next:04}_{slug}.sql"));
            std::fs::write(&p, up.join("\n--> statement-breakpoint\n"))?;
            written.push(p);
        }
        MigrationFormat::Prisma => {
            let sub = dir.join(format!("{timestamp}_{slug}"));
            std::fs::create_dir_all(&sub)?;
            let p = sub.join("migration.sql");
            std::fs::write(&p, format!("{}{}\n", header("Migration"), up.join("\n\n")))?;
            written.push(p);
        }
    }
    Ok(written)
}

fn baseline_path(root: &Path, connection_id: i64, schema: &str) -> PathBuf {
    let safe: String = schema.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    root.join("migrations").join(connection_id.to_string()).join(format!("baseline-{safe}.json"))
}

pub fn save_baseline_in(root: &Path, connection_id: i64, schema: &str, m: &SchemaModel) -> Result<()> {
    let p = baseline_path(root, connection_id, schema);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(p, serde_json::to_string_pretty(m)?)?;
    Ok(())
}

pub fn load_baseline_in(root: &Path, connection_id: i64, schema: &str) -> Option<SchemaModel> {
    serde_json::from_str(&std::fs::read_to_string(baseline_path(root, connection_id, schema)).ok()?).ok()
}

pub fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d%H%M%S").to_string()
}

// ── view ────────────────────────────────────────────────────────────────────

pub struct MigrationsView {
    session: Arc<Session>,
    schema: String,
    baseline: Option<SchemaModel>,
    pending: Option<std::result::Result<(SchemaModel, Vec<String>, Vec<String>), String>>,
    name: Entity<InputState>,
    dir: Entity<InputState>,
    format: MigrationFormat,
    busy: bool,
    last_written: Vec<PathBuf>,
}

fn default_schema(session: &Session) -> String {
    match session.driver.dialect() {
        Dialect::Sqlite => "main".into(),
        Dialect::MySql => session.connection.database.clone().unwrap_or_default(),
        _ => "public".into(),
    }
}

impl MigrationsView {
    fn new(session: Arc<Session>, params: &serde_json::Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schema = params.get("schema").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| default_schema(&session));
        let baseline = load_baseline_in(&rexa_store::app_data_dir(), session.connection.id, &schema);
        let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("add_orders_status"));
        let dir = cx.new(|cx| InputState::new(window, cx).default_value(home.join("rexadb-migrations").display().to_string()));
        MigrationsView { session, schema, baseline, pending: None, name, dir, format: MigrationFormat::Sql, busy: false, last_written: Vec::new() }
    }

    fn set_baseline(&mut self, cx: &mut Context<Self>) {
        let (driver, schema, conn) = (self.session.driver.clone(), self.schema.clone(), self.session.connection.id);
        self.busy = true;
        cx.notify();
        let task = runtime::spawn(async move { capture(&driver, &schema).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match r.and_then(|m| save_baseline_in(&rexa_store::app_data_dir(), conn, &this.schema, &m).map(|_| m)) {
                    Ok(m) => {
                        rexa_ui::toast::success(format!("Baseline saved ({} tables)", m.tables.len()), cx);
                        this.baseline = Some(m);
                        this.pending = None;
                    }
                    Err(e) => {
                rexa_ui::toast::error(format!("{e:#}"), cx);
            }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn generate(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.baseline.clone() else { return };
        let (driver, schema) = (self.session.driver.clone(), self.schema.clone());
        let d = driver.dialect();
        self.busy = true;
        cx.notify();
        let task = runtime::spawn(async move { capture(&driver, &schema).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.pending = Some(r.map(|now| {
                    let up = diff(&base, &now, d);
                    let down = diff(&now, &base, d);
                    (now, up, down)
                }).map_err(|e| format!("{e:#}")));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let Some(Ok((now, up, down))) = self.pending.clone() else { return };
        if up.is_empty() {
            rexa_ui::toast::info("No schema changes since the baseline.", cx);
            return;
        }
        let name = self.name.read(cx).value().to_string();
        let name = if name.trim().is_empty() { "schema_change".to_string() } else { name };
        let dir = PathBuf::from(self.dir.read(cx).value().to_string());
        match write_migration(&dir, self.format, &name, &up, &down, &timestamp()) {
            Ok(paths) => {
                save_baseline_in(&rexa_store::app_data_dir(), self.session.connection.id, &self.schema, &now).ok();
                self.baseline = Some(now);
                self.pending = None;
                rexa_ui::toast::success(format!("Wrote {}", paths.first().map(|p| p.display().to_string()).unwrap_or_default()), cx);
                self.last_written = paths;
            }
            Err(e) => {
                rexa_ui::toast::error(format!("{e:#}"), cx);
            }
        }
        cx.notify();
    }
}

impl Render for MigrationsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let (outer, mut inner) = lab_ui::page("migrations", "Migrations", "Capture a baseline, change the schema with any tool, then generate a versioned migration from the difference.", cx);
        let weak = cx.entity().downgrade();
        let base_text = match &self.baseline {
            None => "No baseline yet for this schema.".to_string(),
            Some(b) => format!(
                "Baseline: {} tables, captured {}",
                b.tables.len(),
                chrono::DateTime::from_timestamp_millis(b.captured_at).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
            ),
        };
        inner = inner.child(
            lab_ui::card(cx)
                .child(lab_ui::section_title(format!("1 · Baseline for schema “{}”", self.schema), cx))
                .child(lab_ui::note(base_text, cx))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new("mig-baseline").outline().size(ButtonSize::Sm).icon(IconName::Camera).label(if self.baseline.is_some() { "Re-capture baseline" } else { "Capture baseline" }).disabled(self.busy).on_click(cx.listener(|this, _, _, cx| this.set_baseline(cx))))
                        .child(Button::new("mig-generate").size(ButtonSize::Sm).icon(IconName::GitCompare).label(if self.busy { "Working…" } else { "Generate migration" }).disabled(self.busy || self.baseline.is_none()).on_click(cx.listener(|this, _, _, cx| this.generate(cx)))),
                ),
        );
        match &self.pending {
            None => {}
            Some(Err(e)) => inner = inner.child(lab_ui::error_box(e.clone(), cx)),
            Some(Ok((_, up, down))) => {
                let code = |stmts: &[String]| {
                    div()
                        .p_3()
                        .tw_rounded_lg()
                        .bg(with_alpha(t.muted, 0.2))
                        .tw_text_xs()
                        .font_family(MONO)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(stmts.iter().map(|s| div().child(s.clone())))
                        .when(stmts.is_empty(), |d| d.child("-- no changes"))
                };
                let w = weak.clone();
                inner = inner.child(
                    lab_ui::card(cx)
                        .child(lab_ui::section_title(format!("2 · Changes since baseline ({} statements)", up.len()), cx))
                        .child(lab_ui::label("Up", cx))
                        .child(code(up))
                        .child(lab_ui::label("Down", cx))
                        .child(code(down))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_end()
                                .gap_3()
                                .child(div().flex().flex_col().gap_1().child(lab_ui::label("Name", cx)).child(div().w(px(240.)).child(TextInput::new(&self.name).h(30.))))
                                .child(div().flex_1().min_w(px(240.)).flex().flex_col().gap_1().child(lab_ui::label("Folder", cx)).child(TextInput::new(&self.dir).h(30.)))
                                .child(
                                    div().flex().flex_col().gap_1().child(lab_ui::label("Format", cx)).child(
                                        Select::new("mig-format")
                                            .small()
                                            .w(px(200.))
                                            .options([
                                                SelectOption::new("sql", "Plain SQL (up + down)"),
                                                SelectOption::new("drizzle", "Drizzle (NNNN_name.sql)"),
                                                SelectOption::new("prisma", "Prisma (ts_name/migration.sql)"),
                                            ])
                                            .value(Some(self.format.id()))
                                            .on_change(move |v, _, cx| {
                                                w.update(cx, |s, cx| {
                                                    s.format = MigrationFormat::from_id(&v);
                                                    cx.notify();
                                                })
                                                .ok();
                                            }),
                                    ),
                                )
                                .child(Button::new("mig-write").size(ButtonSize::Sm).icon(IconName::Save).label("Write migration").disabled(up.is_empty()).on_click(cx.listener(|this, _, _, cx| this.write(cx)))),
                        )
                        .child(lab_ui::note("Writing a migration also moves the baseline forward, so the next one only contains newer changes.", cx)),
                );
            }
        }
        if !self.last_written.is_empty() {
            inner = inner.child(
                lab_ui::card(cx)
                    .child(lab_ui::section_title("Last written", cx))
                    .children(self.last_written.iter().map(|p| div().tw_text_xs().font_family(MONO).text_color(rexa_ui::ink("emerald-500")).child(p.display().to_string()))),
            );
        }
        outer.child(inner)
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-migrations", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        if view != "migrations" {
            return None;
        }
        let params = params.clone();
        Some(cx.new(|cx| MigrationsView::new(session, &params, window, cx)).into())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(n: &str, ty: &str, nullable: bool) -> ColumnModel {
        ColumnModel { name: n.into(), ty: ty.into(), nullable, default: None }
    }

    fn model() -> SchemaModel {
        let users = TableModel { schema: "public".into(), name: "users".into(), columns: vec![col("id", "integer", false), col("email", "text", false)], primary_key: vec!["id".into()], indexes: vec![], foreign_keys: vec![] };
        SchemaModel { tables: [("public.users".to_string(), users)].into(), captured_at: 0 }
    }

    #[test]
    fn diffs_both_ways() {
        let a = model();
        let mut b = a.clone();
        let u = b.tables.get_mut("public.users").unwrap();
        u.columns.push(col("status", "text", true));
        u.columns[1].nullable = true;
        u.indexes.push(IndexModel { name: "users_status_idx".into(), definition: String::new(), unique: false, columns: vec!["status".into()] });
        b.tables.insert(
            "public.orders".into(),
            TableModel {
                schema: "public".into(),
                name: "orders".into(),
                columns: vec![col("id", "integer", false), col("user_id", "integer", true)],
                primary_key: vec!["id".into()],
                indexes: vec![],
                foreign_keys: vec![ForeignKeyModel { name: "orders_user_fk".into(), column: "user_id".into(), ref_schema: "public".into(), ref_table: "users".into(), ref_column: "id".into(), on_delete: Some("CASCADE".into()) }],
            },
        );
        let up = diff(&a, &b, Dialect::Postgres);
        assert!(up[0].starts_with("CREATE TABLE \"public\".\"orders\""), "{up:?}");
        assert!(up[0].contains("FOREIGN KEY (\"user_id\") REFERENCES \"public\".\"users\" (\"id\") ON DELETE CASCADE"));
        assert!(up.contains(&"ALTER TABLE \"public\".\"users\" ADD COLUMN \"status\" text;".to_string()));
        assert!(up.contains(&"ALTER TABLE \"public\".\"users\" ALTER COLUMN \"email\" DROP NOT NULL;".to_string()));
        assert!(up.contains(&"CREATE INDEX \"users_status_idx\" ON \"public\".\"users\" (\"status\");".to_string()));
        let down = diff(&b, &a, Dialect::Postgres);
        assert!(down.contains(&"ALTER TABLE \"public\".\"users\" DROP COLUMN \"status\";".to_string()));
        assert!(down.contains(&"DROP INDEX \"public\".\"users_status_idx\";".to_string()));
        assert_eq!(down.last().unwrap(), "DROP TABLE \"public\".\"orders\";");
        assert!(diff(&a, &a, Dialect::Postgres).is_empty());
    }

    #[test]
    fn writes_each_format() {
        let tmp = std::env::temp_dir().join(format!("rexa-mig-{}", std::process::id()));
        let up = vec!["CREATE TABLE a (id int);".to_string(), "CREATE INDEX i ON a (id);".to_string()];
        let down = vec!["DROP TABLE a;".to_string()];
        let p = write_migration(&tmp.join("sql"), MigrationFormat::Sql, "Add A!", &up, &down, "20260101000000").unwrap();
        assert!(p[0].ends_with("20260101000000_add_a.up.sql") && p[1].ends_with("20260101000000_add_a.down.sql"));
        assert!(std::fs::read_to_string(&p[1]).unwrap().contains("DROP TABLE a;"));
        let d1 = write_migration(&tmp.join("drizzle"), MigrationFormat::Drizzle, "first", &up, &down, "x").unwrap();
        let d2 = write_migration(&tmp.join("drizzle"), MigrationFormat::Drizzle, "second", &up, &down, "x").unwrap();
        assert!(d1[0].ends_with("0000_first.sql") && d2[0].ends_with("0001_second.sql"));
        assert!(std::fs::read_to_string(&d1[0]).unwrap().contains("--> statement-breakpoint"));
        let pr = write_migration(&tmp.join("prisma"), MigrationFormat::Prisma, "p", &up, &down, "20260101000000").unwrap();
        assert!(pr[0].ends_with("20260101000000_p/migration.sql"));
        save_baseline_in(&tmp, 1, "public", &model()).unwrap();
        assert_eq!(load_baseline_in(&tmp, 1, "public").unwrap(), model());
        let _ = std::fs::remove_dir_all(tmp);
    }
}
