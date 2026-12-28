//! Port of components/studio/database/tables-list.tsx (`TablesList`, the
//! `database-tables` "Tables List" tab) with tables-filter-menu.tsx,
//! select-filter.tsx (Tag filter), table-utils.tsx (`TableContextMenuItems`),
//! lib/studio/table-filter.ts and the studio's table actions it is wired to
//! (open, SQL editor, view schema, copy name / definition, duplicate, export,
//! truncate, delete, tags).
//!
//! Tags are the studio's `tags` / `table_tags` tables in the app DB. They are
//! read and written here directly (the studio sidebar owns its own in-memory
//! copy, refreshed when the studio reloads them).

use super::{fetch, ListBase, ListView};
use crate::common;
use crate::data_table::{Column, DataTable, Row};
use gpui::{div, prelude::*, px, AnyElement, App, AppContext, ClipboardItem, Context, Entity, FontWeight, SharedString, Window};
use rexa_core::{runtime, Session, TabSpec};
use rexa_drivers::{Kind, TableRef};
use rexa_ui::widgets::{Icon, InputState};
use rexa_ui::{empty_canvas, parse_color, tw, with_alpha, ActiveTokens, Align, Badge, BadgeVariant, Button, ButtonSize, Checkbox, Dialog, DropdownMenu, IconName, Menu, MenuItem, Popover, Side, TextInput, Toast, Tooltip, Tw};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const TAG_COLORS: [&str; 7] = ["#38bdf8", "#a78bfa", "#34d399", "#fbbf24", "#fb7185", "#f472b6", "#94a3b8"];

#[derive(Clone, Copy, PartialEq)]
enum TypeFilter {
    All,
    Tables,
    Views,
}

// ---- lib/studio/table-filter.ts ---------------------------------------------------------

fn has_wildcards(p: &str) -> bool {
    let mut chars = p.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
            continue;
        }
        if c == '%' || c == '_' {
            return true;
        }
    }
    false
}

/// `likeToRegExp` evaluated directly: `%` any run, `_` one char, `\` escapes.
fn like_match(pattern: &str, name: &str, case_sensitive: bool) -> bool {
    let norm = |s: &str| if case_sensitive { s.to_string() } else { s.to_lowercase() };
    #[derive(Clone, Copy)]
    enum Tok {
        Any,
        One,
        Ch(char),
    }
    let mut toks = Vec::new();
    let p: Vec<char> = norm(pattern).chars().collect();
    let mut i = 0;
    while i < p.len() {
        match p[i] {
            '\\' if i + 1 < p.len() => {
                toks.push(Tok::Ch(p[i + 1]));
                i += 1;
            }
            '%' => toks.push(Tok::Any),
            '_' => toks.push(Tok::One),
            c => toks.push(Tok::Ch(c)),
        }
        i += 1;
    }
    let s: Vec<char> = norm(name).chars().collect();
    // dp[j] = pattern prefix matches s[..j]
    let mut dp = vec![false; s.len() + 1];
    dp[0] = true;
    for t in &toks {
        let mut next = vec![false; s.len() + 1];
        match t {
            Tok::Any => {
                let mut any = false;
                for j in 0..=s.len() {
                    any |= dp[j];
                    next[j] = any;
                }
            }
            Tok::One => {
                for j in 1..=s.len() {
                    next[j] = dp[j - 1];
                }
            }
            Tok::Ch(c) => {
                for j in 1..=s.len() {
                    next[j] = dp[j - 1] && s[j - 1] == *c;
                }
            }
        }
        dp = next;
    }
    dp[s.len()]
}

fn unescape_like(q: &str) -> String {
    let mut out = String::new();
    let mut chars = q.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&n) = chars.peek() {
                if n == '%' || n == '_' || n == '\\' {
                    out.push(n);
                    chars.next();
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
}

/// `matchesTableName` with mode "auto" (wildcards on) or "substring" (off).
pub fn matches_table_name(name: &str, query: &str, case_sensitive: bool, wildcards: bool) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    if wildcards && has_wildcards(q) {
        return like_match(q, name, case_sensitive);
    }
    let lit = unescape_like(q);
    if case_sensitive {
        name.contains(&lit)
    } else {
        name.to_lowercase().contains(&lit.to_lowercase())
    }
}

// ---- tags (studio `tags` / `table_tags`) --------------------------------------------------

type TagState = (Vec<(String, String)>, HashMap<String, Vec<String>>);

/// Serialize a Mongo command in the JSON form its driver accepts (the actions
/// below used to emit SQL, which a Mongo connection cannot run).
fn mongo_command(command: serde_json::Value) -> String {
    command.to_string()
}

fn load_tags(connection_id: i64) -> TagState {
    rexa_store::tags::load(connection_id)
}

/// Apply only this page's changes against the snapshot it loaded, so edits made
/// in the studio sidebar in between are not overwritten.
fn save_tags(connection_id: i64, before: &TagState, after: &TagState) {
    if let Err(e) = rexa_store::tags::apply(connection_id, before, after) {
        eprintln!("[rexadb] Failed to save tags: {e:#}");
    }
}

// ---- view ------------------------------------------------------------------------------------

struct Loaded {
    tables: Vec<String>,
    views: Vec<String>,
    security: HashMap<String, bool>,
    data_api: bool,
}

pub struct TablesList {
    base: ListBase,
    tables: Vec<String>,
    views: HashSet<String>,
    security: HashMap<String, bool>,
    data_api: bool,
    tags: Vec<(String, String)>,
    table_tags: HashMap<String, Vec<String>>,
    /// The tag state this page loaded; saves write only the difference.
    tags_snapshot: TagState,
    tag_filter: Vec<String>,
    type_filter: TypeFilter,
    case_sensitive: bool,
    wildcards: bool,
    refreshing: bool,
    new_tag: Entity<InputState>,
    new_tag_color: String,
    tag_manager: Option<rexa_ui::OverlayId>,
}

impl ListView for TablesList {
    fn base(&mut self) -> &mut ListBase {
        &mut self.base
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        self.base.loading = true;
        self.refreshing = true;
        let d = self.base.session.driver.clone();
        let schema = self.base.schema.clone();
        let pg = matches!(common::db_type(&self.base.session), "postgres" | "supabase-mgmt");
        let fut = runtime::spawn(async move {
            let refs: Vec<TableRef> = d.tables(&schema).await?;
            let mut tables = Vec::new();
            let mut views = Vec::new();
            for r in refs {
                if r.is_view {
                    views.push(r.name.clone());
                }
                tables.push(r.name);
            }
            for v in d.views(&schema).await.unwrap_or_default() {
                if !views.contains(&v) {
                    views.push(v);
                }
            }
            let mut security = HashMap::new();
            let mut data_api = false;
            if pg {
                for s in d.table_security(&schema).await.unwrap_or_default() {
                    security.insert(s.table_name, s.rls_enabled);
                }
                data_api = d.extensions().await.unwrap_or_default().iter().any(|e| e.name.eq_ignore_ascii_case("data_api") && e.installed_version.as_deref().is_some_and(|v| !v.is_empty()));
            }
            anyhow::Ok(Loaded { tables, views, security, data_api })
        });
        fetch(cx, fut, |v: &mut Self, l| {
            v.refreshing = false;
            v.tables = l.tables;
            v.views = l.views.into_iter().collect();
            // mergeTablesAndViews
            let mut seen: HashSet<String> = v.tables.iter().cloned().collect();
            for name in v.views.iter() {
                if seen.insert(name.clone()) {
                    v.tables.push(name.clone());
                }
            }
            v.security = l.security;
            v.data_api = l.data_api;
        });
        let (tags, table_tags) = load_tags(self.base.session.connection.id);
        self.tags = tags;
        self.table_tags = table_tags;
        self.tags_snapshot = (self.tags.clone(), self.table_tags.clone());
    }
}

impl TablesList {
    pub fn new(spec: TabSpec, session: Arc<Session>, schema: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mongo = common::db_type(&session) == "mongodb";
        let base = ListBase::new(spec, session, schema, if mongo { "Search collections..." } else { "Search tables..." }, window, cx);
        let new_tag = cx.new(|cx| InputState::new(window, cx).placeholder("New tag name…"));
        let mut this = TablesList {
            base,
            tables: Vec::new(),
            views: HashSet::new(),
            security: HashMap::new(),
            data_api: false,
            tags: Vec::new(),
            table_tags: HashMap::new(),
            tags_snapshot: (Vec::new(), HashMap::new()),
            tag_filter: Vec::new(),
            type_filter: TypeFilter::All,
            case_sensitive: false,
            wildcards: true,
            refreshing: false,
            new_tag,
            new_tag_color: TAG_COLORS[0].into(),
            tag_manager: None,
        };
        this.load(cx);
        this
    }

    fn db_type(&self) -> &'static str {
        common::db_type(&self.base.session)
    }

    fn noun(&self) -> &'static str {
        match self.db_type() {
            "mongodb" => "Collection",
            "redis" => "Key",
            _ => "Table",
        }
    }

    fn tags_for(&self, table: &str) -> Vec<String> {
        self.table_tags.get(&format!("{}.{}", self.base.schema, table)).cloned().unwrap_or_default()
    }

    fn filtered(&self, cx: &App) -> Vec<String> {
        let q = self.base.query(cx);
        self.tables
            .iter()
            .filter(|t| match self.type_filter {
                TypeFilter::Tables => !self.views.contains(*t),
                TypeFilter::Views => self.views.contains(*t),
                TypeFilter::All => true,
            })
            .filter(|t| matches_table_name(t, &q, self.case_sensitive, self.wildcards))
            .filter(|t| self.tag_filter.is_empty() || self.tags_for(t).iter().any(|g| self.tag_filter.contains(g)))
            .cloned()
            .collect()
    }

    fn reset_page(&mut self, cx: &mut Context<Self>) {
        self.base.table.update(cx, |t, _| t.reset_page());
        cx.notify();
    }

    fn quoted(&self, schema: &str, table: &str) -> String {
        let d = &self.base.session.driver;
        if schema.is_empty() {
            d.quote_ident(table)
        } else {
            format!("{}.{}", d.quote_ident(schema), d.quote_ident(table))
        }
    }

    // ---- actions (studio handlers) -----------------------------------------------------

    fn open_sql_editor(&self, table: &str, schema: &str, cx: &mut App) {
        let qualified = self.quoted(schema, table);
        let (sql, title) = match self.db_type() {
            "mongodb" => (format!("db.{table}.find({{}}).limit(100)"), "New JSON Query"),
            "redis" => ("PING".to_string(), "New Command"),
            // SQL Server and Oracle reject `LIMIT`; use their own row-limit forms.
            _ => {
                let sql = match self.base.session.driver.kind() {
                    Kind::MsSql => format!("SELECT TOP 100 * FROM {qualified}"),
                    Kind::Oracle => format!("SELECT * FROM {qualified} FETCH FIRST 100 ROWS ONLY"),
                    _ => format!("SELECT * FROM {qualified} LIMIT 100"),
                };
                (sql, "New Query")
            }
        };
        rexa_core::open_tab(TabSpec::Query { id: String::new(), title: title.into(), sql }, cx);
    }

    /// `copyTableSchema`.
    fn copy_definition(&self, table: &str, schema: &str, cx: &mut App) {
        let session = self.base.session.clone();
        let r = TableRef { schema: schema.to_string(), name: table.to_string(), is_view: false };
        let qualified = self.quoted(schema, table);
        let task = runtime::spawn(async move {
            let d = &session.driver;
            match d.kind() {
                Kind::Sqlite => {
                    let res = d.execute(&format!("SELECT sql FROM sqlite_master WHERE name = '{}' LIMIT 1", r.name.replace('\'', "''")), 1).await?;
                    Ok(res.rows.first().and_then(|row| row.first()).map(|c| c.display().to_string()).unwrap_or_default() + ";")
                }
                Kind::MySql => {
                    let res = d.execute(&format!("SHOW CREATE TABLE {qualified}"), 1).await?;
                    Ok(res.rows.first().and_then(|row| row.get(1)).map(|c| c.display().to_string()).unwrap_or_default() + ";")
                }
                Kind::Postgres => {
                    let cols = d.columns(&r).await?;
                    let mut lines: Vec<String> = cols.iter().map(|c| format!("  {} {}{}", d.quote_ident(&c.name), c.data_type, if c.nullable { "" } else { " NOT NULL" })).collect();
                    let pk: Vec<String> = cols.iter().filter(|c| c.is_primary_key).map(|c| d.quote_ident(&c.name)).collect();
                    if !pk.is_empty() {
                        lines.push(format!("  PRIMARY KEY ({})", pk.join(", ")));
                    }
                    anyhow::Ok(format!("CREATE TABLE {qualified} (\n{}\n);", lines.join(",\n")))
                }
                other => anyhow::bail!("Copy as CREATE TABLE is not supported for {other} connections yet."),
            }
        });
        cx.spawn(async move |cx| match task.await {
            Ok(sql) => cx.update(|cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(sql));
                Toast::success("Copied table definition").show(cx);
            }),
            Err(e) => cx.update(|cx| {
                Toast::error(format!("{e:#}")).show(cx);
            }),
        })
        .detach();
    }

    /// `duplicateTable`: `<table>_copy` with the data.
    fn duplicate(&self, table: &str, schema: &str, cx: &mut App) {
        let sql = if self.db_type() == "mongodb" {
            mongo_command(serde_json::json!({
                "operation": "cloneCollection",
                "collection": table,
                "targetCollection": format!("{table}_copy"),
            }))
        } else {
            let src = self.quoted(schema, table);
            let dst = self.quoted(schema, &format!("{table}_copy"));
            match self.base.session.driver.kind() {
                Kind::Postgres => format!("CREATE TABLE {dst} (LIKE {src} INCLUDING ALL); INSERT INTO {dst} SELECT * FROM {src};"),
                Kind::MySql => format!("CREATE TABLE {dst} LIKE {src}; INSERT INTO {dst} SELECT * FROM {src};"),
                // SQL Server has no `CREATE TABLE … AS SELECT`.
                Kind::MsSql => format!("SELECT * INTO {dst} FROM {src};"),
                _ => format!("CREATE TABLE {dst} AS SELECT * FROM {src};"),
            }
        };
        crate::actions::run(&self.base.session, sql, format!("Duplicated {table}"), "Failed to duplicate table", cx, |_, _| {});
    }

    fn export(&self, table: &str, schema: &str, format: &str, cx: &mut App) {
        // One tab per export target: `open_tab` only focuses an existing tab id and
        // never replaces its params, so a shared id kept exporting the first table.
        let id = format!("import-export-{schema}-{table}-{format}");
        rexa_core::open_tab(TabSpec::View { view: "import-export".into(), params: serde_json::json!({ "id": id, "name": format!("Export {table}"), "schema": schema, "table": table, "format": format }) }, cx);
    }

    fn truncate(&self, table: &str, schema: &str, cx: &mut App) {
        let mongo = self.db_type() == "mongodb";
        let sql = if mongo {
            mongo_command(serde_json::json!({ "operation": "deleteMany", "collection": table, "filter": {} }))
        } else if self.db_type() == "sqlite" {
            format!("DELETE FROM {}", self.quoted(schema, table))
        } else {
            format!("TRUNCATE TABLE {}", self.quoted(schema, table))
        };
        crate::actions::confirm_run(
            &self.base.session,
            &if mongo { format!("Empty collection \"{table}\"?") } else { format!("Empty table \"{table}\"?") },
            if mongo { "This will delete all documents in the collection. This action cannot be undone." } else { "This will delete all data in the table. This action cannot be undone." }.into(),
            "Delete",
            sql,
            String::new(),
            "Failed to empty table",
            cx,
            |_, _| {},
        );
    }

    fn delete(&self, table: &str, schema: &str, cx: &mut App) {
        let mongo = self.db_type() == "mongodb";
        let sql = if mongo {
            mongo_command(serde_json::json!({ "operation": "dropCollection", "collection": table }))
        } else {
            format!("DROP TABLE {}", self.quoted(schema, table))
        };
        crate::actions::confirm_run(
            &self.base.session,
            &if mongo { format!("Delete collection \"{table}\"?") } else { format!("Delete table \"{table}\"?") },
            format!("Are you sure you want to delete this {}? This action cannot be undone.", if mongo { "collection" } else { "table" }),
            "Delete",
            sql,
            String::new(),
            "Failed to delete table",
            cx,
            |_, _| {},
        );
    }

    fn toggle_tag(&mut self, table: &str, tag: &str, cx: &mut Context<Self>) {
        let key = format!("{}.{}", self.base.schema, table);
        let list = self.table_tags.entry(key.clone()).or_default();
        if let Some(i) = list.iter().position(|t| t == tag) {
            list.remove(i);
        } else {
            list.push(tag.to_string());
        }
        if list.is_empty() {
            self.table_tags.remove(&key);
        }
        self.persist_tags(cx);
    }

    fn persist_tags(&mut self, cx: &mut Context<Self>) {
        let after = (self.tags.clone(), self.table_tags.clone());
        save_tags(self.base.session.connection.id, &self.tags_snapshot, &after);
        self.tags_snapshot = after;
        cx.notify();
    }

    fn add_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_tag.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        if !self.tags.iter().any(|(n, _)| *n == name) {
            self.tags.push((name, self.new_tag_color.clone()));
        }
        self.new_tag.update(cx, |i, cx| i.set_value("", window, cx));
        self.persist_tags(cx);
    }

    fn remove_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        self.tags.retain(|(n, _)| n != name);
        for v in self.table_tags.values_mut() {
            v.retain(|t| t != name);
        }
        self.table_tags.retain(|_, v| !v.is_empty());
        self.tag_filter.retain(|t| t != name);
        self.persist_tags(cx);
    }

    fn rename_tag(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        let new = new.trim();
        if new.is_empty() || new == old {
            return;
        }
        for (n, _) in self.tags.iter_mut() {
            if n == old {
                *n = new.to_string();
            }
        }
        for v in self.table_tags.values_mut() {
            for t in v.iter_mut() {
                if t == old {
                    *t = new.to_string();
                }
            }
        }
        for t in self.tag_filter.iter_mut() {
            if t == old {
                *t = new.to_string();
            }
        }
        self.persist_tags(cx);
    }

    /// `renderMenuItems` (dropdown and row context menu share it).
    fn menu(this: &Entity<Self>, table: &str, m: Menu, cx: &App) -> Menu {
        let v = this.read(cx);
        let schema = v.base.schema.clone();
        let noun = v.noun();
        let db = v.db_type();
        let editor = match db {
            "postgres" | "supabase-mgmt" => "SQL Editor",
            "mongodb" => "Mongo Editor",
            "redis" => "Redis Editor",
            _ => "Editor",
        };
        let mongo = db == "mongodb";
        let can_sql = !mongo && db != "redis";
        let copy_def = match db {
            "mongodb" => "Copy Collection Definition",
            "redis" => "Copy Key Name",
            _ => "Copy SQL Definition",
        };
        let assigned = v.tags_for(table);
        let tags = v.tags.clone();
        let t = table.to_string();
        let act = |f: fn(&TablesList, &str, &str, &mut App)| {
            let (this, t, s) = (this.clone(), t.clone(), schema.clone());
            move |_: &mut Window, cx: &mut App| this.update(cx, |v, cx| f(v, &t, &s, cx))
        };
        let (t1, s1, t2, s2, t3, t4) = (t.clone(), schema.clone(), t.clone(), schema.clone(), t.clone(), t.clone());
        let this_tags = this.clone();
        let export_items = {
            let this = this.clone();
            let (t, s) = (t.clone(), schema.clone());
            move |m: Menu, _: &mut Window, _: &mut App| {
                let mut m = m;
                let fmts: &[&str] = if can_sql { &["csv", "json", "sql"] } else { &["csv", "json"] };
                for f in fmts {
                    let (this, t, s, f2) = (this.clone(), t.clone(), s.clone(), f.to_string());
                    m = m.item(MenuItem::new(f.to_uppercase()).on_select(move |_, cx| this.update(cx, |v, cx| v.export(&t, &s, &f2, cx))));
                }
                m
            }
        };
        m.item(MenuItem::new(format!("Open {noun}")).on_select(move |_, cx| common::open_table(&s1, &t1, cx)))
            .item(MenuItem::new(format!("Open in {editor}")).on_select(act(|v, t, s, cx| v.open_sql_editor(t, s, cx))))
            .item(MenuItem::new("View Schema").on_select(move |_, cx| crate::erd::view_table_schema(&s2, &t2, cx)))
            .item(MenuItem::new(format!("Copy {noun} Name")).on_select(move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(t3.clone()))))
            .separator()
            .sub("Tags", move |mut m, _, cx| {
                let tk = cx.tokens().clone();
                if tags.is_empty() {
                    return m.item(MenuItem::new("No tags defined").disabled(true));
                }
                for (name, color) in &tags {
                    let (this, t, n) = (this_tags.clone(), t4.clone(), name.clone());
                    let on = assigned.contains(name);
                    let dot = div().size_2().rounded(px(10.)).mr_2().bg(parse_color(color).unwrap_or(tk.muted_foreground));
                    let mut item = MenuItem::new(name.clone()).leading(dot).on_select(move |_, cx| this.update(cx, |v, cx| v.toggle_tag(&t, &n, cx)));
                    if on {
                        item = item.shortcut("✓").text_color(tk.foreground);
                    }
                    m = m.item(item);
                }
                m
            })
            .separator()
            .item(MenuItem::new(copy_def).on_select(act(|v, t, s, cx| v.copy_definition(t, s, cx))))
            .item(MenuItem::new(format!("Duplicate {noun}")).on_select(act(|v, t, s, cx| v.duplicate(t, s, cx))))
            .separator()
            .sub("Export Data", export_items)
            .separator()
            .item(MenuItem::new(if mongo { "Empty Collection" } else { "Truncate Table" }).text_color(rexa_ui::ink("amber-500")).on_select(act(|v, t, s, cx| v.truncate(t, s, cx))))
            .item(MenuItem::new(if mongo { "Delete Collection" } else { "Delete Table" }).text_color(tw("red-500")).on_select(act(|v, t, s, cx| v.delete(t, s, cx))))
    }

    fn open_tag_manager(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity();
        let id = rexa_ui::open_dialog(cx, move |_, cx| {
            let v = this.read(cx);
            let t = cx.tokens().clone();
            let (tags, input, color) = (v.tags.clone(), v.new_tag.clone(), v.new_tag_color.clone());
            let counts: HashMap<String, usize> = tags.iter().map(|(n, _)| (n.clone(), v.tables.iter().filter(|tb| v.tags_for(tb).contains(n)).count())).collect();
            let can_add = !input.read(cx).value().trim().is_empty();
            let (a, b) = (this.clone(), this.clone());
            let mut swatches = div().flex().items_center().gap(px(6.));
            for c in TAG_COLORS {
                let on = color == c;
                let this = this.clone();
                swatches = swatches.child(
                    div()
                        .id(SharedString::from(format!("tag-color-{c}")))
                        .size_5()
                        .rounded_full()
                        .border_1()
                        .border_color(if on { t.foreground } else { t.border })
                        .bg(parse_color(c).unwrap_or(t.muted))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.new_tag_color = c.into();
                                cx.notify();
                            })
                        }),
                );
            }
            let mut list = div().flex().flex_col().gap(px(2.)).max_h(px(224.)).overflow_hidden();
            if tags.is_empty() {
                list = list.child(div().px_1().py_2().tw_text_xs().text_color(t.muted_foreground).child("No tags yet. Create one, then right-click a table → Tags to assign it."));
            }
            for (name, c) in &tags {
                let (r, d) = (this.clone(), this.clone());
                let (n1, n2) = (name.clone(), name.clone());
                let icon_btn = |id: String, icon: IconName, hover_fg: gpui::Hsla| {
                    div().id(SharedString::from(id)).flex().size_6().items_center().justify_center().rounded(px(6.)).text_color(t.muted_foreground).cursor_pointer().hover(move |s| s.bg(t.muted).text_color(hover_fg)).child(Icon::new(icon).size(px(14.)))
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.))
                        .px(px(6.))
                        .py(px(6.))
                        .hover(|s| s.bg(with_alpha(t.muted, 0.4)))
                        .child(div().size(px(10.)).flex_shrink_0().rounded_full().bg(parse_color(c).unwrap_or(t.muted)))
                        .child(div().flex_1().min_w_0().truncate().tw_text_xs().child(name.clone()))
                        .child(div().text_size(px(11.)).text_color(t.muted_foreground).child(counts.get(name).copied().unwrap_or(0).to_string()))
                        .child(icon_btn(format!("tag-rn-{name}"), IconName::Pencil, t.foreground).on_click(move |_, window, cx| r.update(cx, |v, cx| v.open_rename_tag(n1.clone(), window, cx))))
                        .child(icon_btn(format!("tag-rm-{name}"), IconName::X, t.destructive).on_click(move |_, _, cx| d.update(cx, |v, cx| v.remove_tag(&n2, cx)))),
                );
            }
            Dialog::new()
                .title("Tags")
                .max_w(384.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().flex_1().tw_text_xs().child(TextInput::new(&input).h(32.)))
                                .child(Button::new("tag-add").size(ButtonSize::Sm).icon(IconName::Plus).label("Add").disabled(!can_add).on_click(move |_, window, cx| a.update(cx, |v, cx| v.add_tag(window, cx)))),
                        )
                        .child(swatches)
                        .child(list),
                )
                .footer(div().flex().justify_end().child(Button::new("tag-done").ghost().size(ButtonSize::Sm).label("Done").on_click(move |_, _, cx| {
                    rexa_ui::close_top(cx);
                    b.update(cx, |v, _| v.tag_manager = None);
                })))
        });
        self.tag_manager = Some(id);
    }

    fn open_rename_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
        let this = cx.entity();
        rexa_ui::open_dialog(cx, move |_, cx| {
            let (inp, this, old) = (input.clone(), this.clone(), name.clone());
            let ok = !input.read(cx).value().trim().is_empty();
            Dialog::new()
                .title("Rename tag")
                .max_w(384.)
                .child(div().tw_text_xs().child(TextInput::new(&input).h(32.)))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("tag-rn-cancel").ghost().size(ButtonSize::Sm).label("Cancel").on_click(|_, _, cx| rexa_ui::close_top(cx)))
                        .child(Button::new("tag-rn-ok").size(ButtonSize::Sm).label("Rename").disabled(!ok).on_click(move |_, _, cx| {
                            let draft = inp.read(cx).value().to_string();
                            rexa_ui::close_top(cx);
                            this.update(cx, |v, cx| v.rename_tag(&old, &draft, cx));
                        })),
                )
        });
    }

    /// TablesFilterMenu (the popover behind the search box's filter icon).
    fn filter_menu(this: &Entity<Self>, cx: &App) -> AnyElement {
        let v = this.read(cx);
        let t = cx.tokens().clone();
        let tables_count = v.tables.iter().filter(|x| !v.views.contains(*x)).count();
        let views_count = v.tables.iter().filter(|x| v.views.contains(*x)).count();
        let caption = |s: &'static str| div().px_2().pb_1().text_size(px(11.)).font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(rexa_ui::tracked_text::tracked(s.to_uppercase(), 0.025));
        let mut types = div().flex().flex_col().gap(px(2.));
        for (f, label, count) in [(TypeFilter::All, "Tables + views", tables_count + views_count), (TypeFilter::Tables, "Tables only", tables_count), (TypeFilter::Views, "Views only", views_count)] {
            let active = v.type_filter == f;
            let this = this.clone();
            types = types.child(
                div()
                    .id(SharedString::from(format!("tf-{label}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.))
                    .px_2()
                    .py(px(6.))
                    .tw_text_xs()
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.muted).text_color(t.foreground))
                    .when(!active, |d| d.text_color(t.muted_foreground).hover(|s| s.bg(with_alpha(t.muted, 0.5)).text_color(t.foreground)))
                    .child(div().flex().size_4().items_center().justify_center().when(active, |d| d.child(Icon::new(IconName::Check).size(px(14.)))))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(div().flex_shrink_0().text_size(px(11.)).text_color(t.muted_foreground).child(count.to_string()))
                    .on_click(move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            v.type_filter = f;
                            v.reset_page(cx);
                        })
                    }),
            );
        }
        let opt = |id: &'static str, checked: bool, label: AnyElement, set: fn(&mut TablesList, bool)| {
            let this = this.clone();
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(6.))
                .px_2()
                .py(px(6.))
                .tw_text_xs()
                .text_color(t.foreground)
                .hover(|s| s.bg(with_alpha(t.muted, 0.5)))
                .child(Checkbox::new(id).checked(checked).on_change(move |c, _, cx| {
                    this.update(cx, |v, cx| {
                        set(v, c);
                        v.reset_page(cx);
                    })
                }))
                .child(div().flex_1().min_w_0().child(label))
        };
        let refreshing = v.refreshing;
        let r = this.clone();
        div()
            .w(px(256.))
            .p(px(6.))
            .child(div().pt_1().child(caption("Show")))
            .child(types)
            .child(div().my(px(6.)).border_t_1().border_color(t.border))
            .child(caption("Search options"))
            .child(opt("tf-case", v.case_sensitive, div().child("Case sensitive").into_any_element(), |v, c| v.case_sensitive = c))
            .child(opt(
                "tf-wild",
                v.wildcards,
                div().child("Wildcards").child(div().text_size(px(11.)).text_color(t.muted_foreground).child("% any text, _ one character")).into_any_element(),
                |v, c| v.wildcards = c,
            ))
            .child(div().my(px(6.)).border_t_1().border_color(t.border))
            .child(
                Button::new("tf-refresh")
                    .ghost()
                    .size(ButtonSize::Default)
                    .w_full()
                    .disabled(refreshing)
                    .child(div().flex().w_full().items_center().gap_2().tw_text_xs().child(Icon::new(IconName::RefreshCw).size(px(14.))).child(if refreshing { "Refreshing…" } else { "Refresh tables & views" }))
                    .on_click(move |_, _, cx| r.update(cx, |v, cx| v.load(cx))),
            )
            .into_any_element()
    }

    /// select-filter.tsx (`label="Tag"`, `showSearch`).
    fn tag_filter_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let active = !self.tag_filter.is_empty();
        let label = if active { format!("Tag: {}", self.tag_filter.join(", ")) } else { "Tag".to_string() };
        let this = cx.entity();
        DropdownMenu::new("tables-tag-filter")
            .align(Align::Start)
            .trigger(
                Button::new("tables-tag-filter-t")
                    .outline()
                    .size(ButtonSize::Sm)
                    .child(div().min_w(px(60.)).flex().items_center().justify_between().gap_2().when(active, |d| d.text_color(t.foreground)).child(div().truncate().max_w(px(160.)).child(label)).child(Icon::new(IconName::ChevronDown).size(px(14.)).opacity(0.5))),
            )
            .menu(move |mut m, _, cx| {
                let v = this.read(cx);
                let tk = cx.tokens().clone();
                for (name, color) in v.tags.clone() {
                    let on = v.tag_filter.contains(&name);
                    let this = this.clone();
                    let n = name.clone();
                    m = m.item(
                        MenuItem::checkbox(name.clone(), on)
                            .leading(div().size_2().rounded_full().mr_1().bg(parse_color(&color).unwrap_or(tk.muted_foreground)))
                            .keep_open()
                            .on_select(move |_, cx| {
                                this.update(cx, |v, cx| {
                                    if let Some(i) = v.tag_filter.iter().position(|x| *x == n) {
                                        v.tag_filter.remove(i);
                                    } else {
                                        v.tag_filter.push(n.clone());
                                        v.tag_filter.sort();
                                    }
                                    v.reset_page(cx);
                                })
                            }),
                    );
                }
                if !v.tag_filter.is_empty() {
                    let this = this.clone();
                    m = m.separator().item(MenuItem::new("Clear all").on_select(move |_, cx| {
                        this.update(cx, |v, cx| {
                            v.tag_filter.clear();
                            v.reset_page(cx);
                        })
                    }));
                }
                m.w(200.)
            })
            .into_any_element()
    }
}

impl Render for TablesList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.base.loading && self.tables.is_empty() && !self.base.loaded_once {
            return common::list_skeleton("tables-sk", &[128., 96., 112.], cx);
        }
        let t = cx.tokens().clone();
        let mongo = self.db_type() == "mongodb";
        let noun = self.noun();
        let schema = self.base.schema.clone();
        let search = self.base.query(cx);
        let filtered = self.filtered(cx);
        let this = cx.entity();
        let filters_active = self.type_filter != TypeFilter::All || self.case_sensitive || !self.wildcards;
        let create = {
            let schema = schema.clone();
            move |_: &mut Window, cx: &mut App| crate::prefill::open_create("table", Some(&schema), cx)
        };

        let body = if filtered.is_empty() {
            let filtering = !search.trim().is_empty() || !self.tag_filter.is_empty() || self.type_filter != TypeFilter::All;
            let panel = if self.base.error.is_some() {
                empty_canvas::table_list(
                    &t, "Couldn’t load the list", "Check your connection and try again.",
                    Button::new("tables-retry").icon(IconName::RefreshCw).label("Retry")
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    None,
                )
            } else if filtering {
                empty_canvas::table_list(
                    &t, "No matches", "Try a different search or clear your filters.",
                    Button::new("tables-empty-clear").label("Clear search and filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.base.search.update(cx, |input, cx| input.set_value("", window, cx));
                            this.tag_filter.clear();
                            this.type_filter = TypeFilter::All;
                            this.case_sensitive = false;
                            this.wildcards = true;
                            this.reset_page(cx);
                        })),
                    None,
                )
            } else {
                let (title, hint, prompt) = match self.db_type() {
                    "mongodb" => ("No collections yet", "Create a collection to store your first documents.", "Help me design a collection for "),
                    "redis" => ("No keys yet", "Create a key to store your first value.", "Help me design a Redis key for "),
                    _ => ("No tables yet", "Define your columns or ask AI to suggest them.", "Help me design a table for "),
                };
                let c = create.clone();
                empty_canvas::table_list(
                    &t, title, hint,
                    Button::new("tables-empty-create").icon(IconName::Plus).label(format!("Create {noun}"))
                        .on_click(move |_, window, cx| c(window, cx)),
                    Some(empty_canvas::ask_ai(prompt).outline()),
                )
            };
            panel.into_any_element()
        } else {
            let colors: HashMap<String, String> = self.tags.iter().cloned().collect();
            let rows: Vec<Row> = filtered
                .iter()
                .map(|table| {
                    let assigned = self.tags_for(table);
                    let is_view = self.views.contains(table);
                    let rls_off = self.security.get(table) == Some(&false);
                    let (s1, t1, t2) = (schema.clone(), table.clone(), table.clone());
                    let (this1, this2) = (this.clone(), this.clone());
                    let tags_cell = if assigned.is_empty() {
                        div().tw_text_xs().text_color(with_alpha(t.muted_foreground, 0.4)).child("–").into_any_element()
                    } else {
                        let mut d = div().flex().items_center().gap(px(6.)).overflow_hidden();
                        for name in &assigned {
                            let c = colors.get(name).and_then(|c| parse_color(c)).unwrap_or(tw("slate-400"));
                            // <Badge variant="outline"> with a leading colour dot (`size-1.5 rounded-full`).
                            let (border, bg, fg) = if t.dark { (rexa_ui::white(0.12), rexa_ui::white(0.04), tw("neutral-300")) } else { (t.border, with_alpha(t.muted, 0.4), t.muted_foreground) };
                            d = d.child(
                                div()
                                    .flex_shrink_0()
                                    .h_6()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(border)
                                    .bg(bg)
                                    .px_3()
                                    .tw_text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(c))
                                    .child(name.clone()),
                            );
                        }
                        d.into_any_element()
                    };
                    Row::new(format!("{schema}.{table}"))
                        .sort("table", table.clone())
                        .sort("tags", assigned.join(", "))
                        .sort("type", if is_view { "View" } else { "Base Table" }.to_string())
                        .on_click(move |_, cx| common::open_table(&s1, &t1, cx))
                        .context_menu(move |m, _, cx| TablesList::menu(&this1, &t2, m, cx))
                        .cell(div().truncate().font_weight(FontWeight::MEDIUM).child(table.clone()))
                        .cell(tags_cell)
                        .cell(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().text_color(t.muted_foreground).child(if is_view { "View" } else { "Base Table" }))
                                .when(self.data_api, |d| d.child(Badge::new("API").variant(BadgeVariant::Info)))
                                .when(rls_off, |d| d.child(Badge::new("RLS off").variant(BadgeVariant::Destructive))),
                        )
                        .cell({
                            let tb = table.clone();
                            div().flex().items_center().justify_end().on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(
                                DropdownMenu::new(SharedString::from(format!("tables-menu-{schema}.{table}")))
                                    .align(Align::End)
                                    .trigger(Button::new(SharedString::from(format!("tables-mt-{table}"))).ghost().size(ButtonSize::IconSm).child(Icon::new(IconName::EllipsisVertical).size(px(14.)).text_color(t.muted_foreground)))
                                    .menu(move |m, _, cx| TablesList::menu(&this2, &tb, m.w(224.), cx)),
                            )
                        })
                })
                .collect();
            div()
                .pb_8()
                .child(
                    DataTable::new("tables-table", &self.base.table)
                        .columns([
                            Column::new("table", if mongo { "Collection" } else { "Table" }).fr(1.4).sortable(),
                            Column::new("tags", "Tags").fr(1.2),
                            Column::new("type", "Type").fr(1.).sortable(),
                            Column::new("actions", "").px(48.).right(),
                        ])
                        .rows(rows)
                        .paginate(10, if mongo { "collections" } else { "tables" })
                        .empty(common::no_results(&search, cx)),
                )
                .into_any_element()
        };

        let this2 = cx.entity();
        let this3 = cx.entity();
        let schemas: Vec<String> = {
            let mut seen = HashSet::new();
            self.base.schemas.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && seen.insert(s.clone())).collect()
        };
        let filter_icon = Popover::new("tables-filter")
            .align(Align::Start)
            .trigger(
                div()
                    .relative()
                    .cursor_pointer()
                    .text_color(if filters_active { t.primary } else { with_alpha(t.muted_foreground, 0.4) })
                    .hover(move |s| s.text_color(if filters_active { t.primary } else { t.foreground }))
                    .child(Icon::new(IconName::Funnel).size(px(14.)))
                    .when(filters_active, |d| d.child(div().absolute().top(px(-2.)).right(px(-2.)).size(px(6.)).rounded_full().bg(t.primary))),
            )
            .content(move |_, _, cx| TablesList::filter_menu(&this3, cx));
        let search_box = div()
            .w(px(240.))
            .tw_text_xs()
            .child(if mongo { TextInput::new(&self.base.search).h(28.) } else { TextInput::new(&self.base.search).h(28.).suffix(filter_icon) });
        let refreshing = self.refreshing;
        let r = cx.entity();
        let tm = cx.entity();
        common::page(cx)
            .child(common::list_header(if mongo { "Collections" } else { "Tables" }, format!("Browse and manage {} in the \"{schema}\" schema", if mongo { "collections" } else { "tables" }), cx))
            .child(
                common::toolbar()
                    .child(
                        common::filters()
                            .child(common::schema_dropdown("tables-schema", &schemas, &schema, false, move |s, _, cx| this2.update(cx, |v, cx| ListBase::set_schema(v, s, cx)), cx))
                            .child(search_box)
                            .when(!self.tags.is_empty(), |d| d.child(self.tag_filter_el(cx))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Tooltip::new("Refresh tables and views").side(Side::Bottom).child(
                                Button::new("tables-refresh").outline().size(ButtonSize::IconSm).disabled(refreshing).child(Icon::new(IconName::RefreshCw).size(px(14.))).on_click(move |_, _, cx| r.update(cx, |v, cx| v.load(cx))),
                            ))
                            .child(Tooltip::new("Manage tags").side(Side::Bottom).child(Button::new("tables-tags").outline().size(ButtonSize::IconSm).child(Icon::new(IconName::Tag).size(px(14.))).on_click(move |_, _, cx| tm.update(cx, |v, cx| v.open_tag_manager(cx)))))
                            .child(common::create_button("tables-create", format!("Create {noun}"), create)),
                    ),
            )
            .child(div().id("tables-scroll").px_8().flex_1().min_h_0().overflow_y_scroll().child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_name_filter_like_original() {
        assert!(matches_table_name("orders", "ord", false, true));
        assert!(matches_table_name("ORDERS", "ord", false, true));
        assert!(!matches_table_name("ORDERS", "ord", true, true));
        assert!(matches_table_name("proj_orders", "proj%", false, true));
        assert!(!matches_table_name("xproj_orders", "proj%", false, true));
        assert!(matches_table_name("proj_orders", "PROJ\\_", false, true));
        assert!(matches_table_name("a1c", "a_c", false, true));
        assert!(!matches_table_name("abbc", "a_c", false, true));
        // Wildcards off: literal substring.
        assert!(!matches_table_name("abc", "a%", false, false));
        assert!(matches_table_name("a%b", "a%", false, false));
    }
}
