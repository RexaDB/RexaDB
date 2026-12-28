//! Port of components/studio/erd/erd-designer-view.tsx (`ErdDesignerView`),
//! erd-edit-table-sheet.tsx (`ErdEditTableSheet`), erd-edit-relationship-dialog.tsx
//! (`ErdEditRelationshipDialog`), erds-panel.tsx (`ErdsPanel`) and
//! lib/studio/erd-storage.ts.
//!
//! Projects live under the original's key `rexa-db-erd-projects-<connectionId>`
//! (read from the old app's localStorage until first saved, then kept in
//! `app_settings`). The canvas is the schema diagram in editable mode
//! ([`SchemaDiagram::new_design`]).
//!
//! Deviation: the original lists ERD projects in the studio sidebar's ERD panel;
//! the native sidebar (owned by rexa-studio) only has "New ERD", which opens an
//! `erd-designer` tab without a project. That tab shows the ERDs panel itself
//! (New ERD / Import from database / the project list) instead of the original's
//! "Select or create an ERD project from the sidebar." placeholder.

use super::{build_schema_sql, DiagramColumn, DiagramEvent, DiagramTable, Relationship, SchemaDiagram};
use crate::common;
use crate::sheet::StudioSheet;
use gpui::{div, prelude::*, px, svg, AnyElement, AnyView, App, AppContext, ClipboardItem, Context, Entity, SharedString, Window};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_ui::widgets::{Icon, InputState};
use rexa_ui::{with_alpha, ActiveTokens, Align, Button, ButtonSize, Checkbox, Dialog, DropdownMenu, IconName, Label, MenuItem, Select, SelectOption, Side, TextInput, Toast, Tw, MONO};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

// ---- lib/studio/erd-storage.ts ---------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErdRef {
    pub schema: String,
    pub table: String,
    pub column: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub is_nullable: bool,
    #[serde(default)]
    pub references: Option<ErdRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErdTable {
    pub schema: String,
    pub name: String,
    #[serde(default)]
    pub columns: Vec<ErdColumn>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pos {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErdProject {
    pub id: String,
    pub name: String,
    pub schema_name: String,
    #[serde(default)]
    pub db_type: String,
    #[serde(default)]
    pub tables: BTreeMap<String, ErdTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positions: Option<HashMap<String, Pos>>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

fn storage_key(connection_id: i64) -> String {
    format!("rexa-db-erd-projects-{connection_id}")
}

/// Key used by the earlier native ERD editor (`erd_project.rs`). Records there
/// stored `tables` as an array and may still have open `erd-project` tabs.
const LEGACY_STORAGE_PREFIX: &str = "rexadb.erd.projects.v1.";

fn legacy_storage_key(connection_id: i64) -> String {
    format!("{LEGACY_STORAGE_PREFIX}{connection_id}")
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyErdProject {
    id: String,
    name: String,
    schema_name: String,
    #[serde(default)]
    db_type: String,
    #[serde(default)]
    tables: Vec<DiagramTable>,
    #[serde(default)]
    positions: HashMap<String, (f32, f32)>,
}

impl LegacyErdProject {
    fn into_project(self) -> ErdProject {
        let stamp = now_iso();
        let tables = self
            .tables
            .into_iter()
            .map(|table| (table_key(&table.schema, &table.name), from_diagram(&table)))
            .collect();
        let positions = (!self.positions.is_empty()).then(|| {
            self.positions
                .into_iter()
                .map(|(key, (x, y))| (key, Pos { x, y }))
                .collect()
        });
        ErdProject {
            id: self.id,
            name: self.name,
            schema_name: self.schema_name,
            db_type: self.db_type,
            tables,
            positions,
            created_at: stamp.clone(),
            updated_at: stamp,
        }
    }
}

fn legacy_projects(raw: &str) -> Vec<ErdProject> {
    serde_json::from_str::<Vec<LegacyErdProject>>(raw)
        .unwrap_or_default()
        .into_iter()
        .map(LegacyErdProject::into_project)
        .collect()
}

fn read_raw_setting(key: &str) -> Option<String> {
    rexa_store::Store::open()
        .ok()
        .and_then(|s| s.setting(key).ok().flatten())
        .or_else(|| rexa_store::WebStore::open()?.get(key).ok().flatten())
}

fn legacy_migration_key(connection_id: i64) -> String {
    format!("rexa-db-erd-projects-legacy-migrated-{connection_id}")
}

fn read_all(connection_id: i64) -> Vec<ErdProject> {
    let key = storage_key(connection_id);
    let mut projects: Vec<ErdProject> = read_raw_setting(&key)
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default();
    if read_raw_setting(&legacy_migration_key(connection_id)).as_deref() == Some("1") {
        return projects;
    }
    let Some(raw) = read_raw_setting(&legacy_storage_key(connection_id)) else {
        if let Ok(store) = rexa_store::Store::open() {
            let _ = store.set_setting(&legacy_migration_key(connection_id), "1");
        }
        return projects;
    };
    let mut changed = false;
    for project in legacy_projects(&raw) {
        if projects.iter().any(|existing| existing.id == project.id) {
            continue;
        }
        projects.push(project);
        changed = true;
    }
    if let Ok(store) = rexa_store::Store::open() {
        let save_projects = !changed || store.set_setting(&key, &serde_json::to_string(&projects).unwrap_or_default()).is_ok();
        // Only mark migration complete after the migrated projects are
        // durably saved; otherwise a crash/failure would hide legacy designs.
        if save_projects {
            let _ = store.set_setting(&legacy_migration_key(connection_id), "1");
        }
    } else if changed {
        write_all(connection_id, &projects);
        if read_raw_setting(&key).is_some() {
            if let Ok(store) = rexa_store::Store::open() {
                let _ = store.set_setting(&legacy_migration_key(connection_id), "1");
            }
        }
    }
    projects
}

fn write_all(connection_id: i64, projects: &[ErdProject]) {
    if let Ok(store) = rexa_store::Store::open() {
        let _ = store.set_setting(&storage_key(connection_id), &serde_json::to_string(projects).unwrap_or_default());
    }
}

fn now_iso() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let (secs, ms) = (d.as_secs() as i64, d.subsec_millis());
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil_from_days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{dd:02}T{:02}:{:02}:{:02}.{ms:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn base36(mut n: u128) -> String {
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(digits[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// `erd_${Date.now().toString(36)}_${random6}`.
fn uid() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let mixed = (d.as_nanos().wrapping_mul(6_364_136_223_846_793_005) >> 17) % 2_176_782_336;
    format!("erd_{}_{:0>6}", base36(d.as_millis()), base36(mixed))
}

pub fn table_key(schema: &str, name: &str) -> String {
    format!("{schema}.{name}")
}

pub fn list_projects(connection_id: i64) -> Vec<ErdProject> {
    let mut all = read_all(connection_id);
    all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    all
}

fn get_project(connection_id: i64, id: &str) -> Option<ErdProject> {
    read_all(connection_id).into_iter().find(|p| p.id == id)
}

fn save_project(connection_id: i64, project: &ErdProject) -> ErdProject {
    let mut next = project.clone();
    next.updated_at = now_iso();
    let mut all = read_all(connection_id);
    match all.iter().position(|p| p.id == next.id) {
        Some(i) => all[i] = next.clone(),
        None => all.insert(0, next.clone()),
    }
    write_all(connection_id, &all);
    next
}

fn delete_project(connection_id: i64, id: &str) {
    let all: Vec<ErdProject> = read_all(connection_id).into_iter().filter(|p| p.id != id).collect();
    write_all(connection_id, &all);
}

fn create_project(connection_id: i64, name: &str, schema: &str, db_type: &str, tables: BTreeMap<String, ErdTable>, positions: Option<HashMap<String, Pos>>) -> ErdProject {
    let stamp = now_iso();
    let p = ErdProject {
        id: uid(),
        name: if name.trim().is_empty() { "New ERD".into() } else { name.trim().into() },
        schema_name: if schema.trim().is_empty() { "public".into() } else { schema.trim().into() },
        db_type: db_type.into(),
        tables,
        positions,
        created_at: stamp.clone(),
        updated_at: stamp,
    };
    save_project(connection_id, &p)
}

/// `markErdFeature` (progress checklist flags).
pub fn mark_feature(id: &str) {
    let Ok(store) = rexa_store::Store::open() else { return };
    let key = "rexa-db-erd-progress-flags";
    let mut flags: serde_json::Map<String, serde_json::Value> = store
        .setting(key)
        .ok()
        .flatten()
        .or_else(|| rexa_store::WebStore::open()?.get(key).ok().flatten())
        .and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default();
    flags.insert(id.into(), true.into());
    let _ = store.set_setting(key, &serde_json::Value::Object(flags).to_string());
}

fn to_diagram(t: &ErdTable) -> DiagramTable {
    DiagramTable {
        schema: t.schema.clone(),
        name: t.name.clone(),
        columns: t
            .columns
            .iter()
            .map(|c| DiagramColumn {
                name: c.name.clone(),
                r#type: c.ty.clone(),
                is_primary: c.is_primary,
                is_nullable: c.is_nullable,
                references: c.references.as_ref().map(|r| (r.schema.clone(), r.table.clone(), r.column.clone())),
            })
            .collect(),
    }
}

fn from_diagram(t: &DiagramTable) -> ErdTable {
    ErdTable {
        schema: t.schema.clone(),
        name: t.name.clone(),
        columns: t
            .columns
            .iter()
            .map(|c| ErdColumn {
                name: c.name.clone(),
                ty: c.r#type.clone(),
                is_primary: c.is_primary,
                is_nullable: c.is_nullable,
                references: c.references.as_ref().map(|(s, t, col)| ErdRef { schema: s.clone(), table: t.clone(), column: col.clone() }),
            })
            .collect(),
    }
}

fn open_project_tab(p: &ErdProject, cx: &mut App) {
    rexa_core::open_tab(TabSpec::View { view: "erd-designer".into(), params: serde_json::json!({ "id": format!("erd-{}", p.id), "name": p.name, "erdId": p.id }) }, cx);
}

fn downloads_path(file: &str) -> std::path::PathBuf {
    let dir = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Downloads")).unwrap_or_else(std::env::temp_dir);
    let mut path = dir.join(file);
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    path
}

// ---- ErdEditTableSheet ---------------------------------------------------------------------

struct ColRow {
    name: Entity<InputState>,
    ty: String,
    primary: bool,
    nullable: bool,
    references: Option<ErdRef>,
}

struct TableSheet {
    initial: Option<ErdTable>,
    name: Entity<InputState>,
    cols: Vec<ColRow>,
    error: Option<String>,
}

fn type_options(db_type: &str) -> &'static [&'static str] {
    match db_type {
        "sqlite" => crate::column_types::SQLITE,
        "mysql" => crate::column_types::MYSQL,
        "mssql" => crate::column_types::MSSQL,
        "clickhouse" => crate::column_types::CLICKHOUSE,
        "spacetimedb" => crate::column_types::SPACETIMEDB,
        _ => crate::column_types::POSTGRES,
    }
}

type ColEdit = Box<dyn Fn(&mut ColRow)>;

// ---- ErdDesignerView --------------------------------------------------------------------------

pub struct ErdDesignerView {
    connection_id: i64,
    db_type: String,
    session: Arc<Session>,
    erd_id: Option<String>,
    project: Option<ErdProject>,
    diagram: Option<Entity<SchemaDiagram>>,
    sheet: Option<TableSheet>,
    /// ErdsPanel's `projects`.
    projects: Vec<ErdProject>,
    _subs: Vec<gpui::Subscription>,
}

impl ErdDesignerView {
    pub fn new(session: Arc<Session>, erd_id: Option<String>, cx: &mut Context<Self>) -> Self {
        let connection_id = session.connection.id;
        let db_type = common::db_type(&session).to_string();
        let mut this = ErdDesignerView { connection_id, db_type, session, erd_id: erd_id.clone(), project: None, diagram: None, sheet: None, projects: Vec::new(), _subs: Vec::new() };
        match erd_id {
            Some(id) => {
                if let Some(p) = get_project(connection_id, &id) {
                    mark_feature("overview");
                    let db = if p.db_type.is_empty() { this.db_type.clone() } else { p.db_type.clone() };
                    let diagram = cx.new(|_| SchemaDiagram::new_design(db, p.schema_name.clone()));
                    this._subs.push(cx.subscribe(&diagram, |v: &mut Self, _, e: &DiagramEvent, cx| v.on_diagram(e.clone(), cx)));
                    this.diagram = Some(diagram);
                    this.project = Some(p);
                    this.push_to_diagram(cx);
                }
            }
            None => {
                this.projects = list_projects(connection_id);
                this._subs.push(cx.subscribe(&rexa_core::studio_bus(cx), |v: &mut Self, _, event, cx| {
                    if matches!(event, rexa_core::StudioEvent::DiagramsChanged { connection_id } if *connection_id == v.connection_id) {
                        v.refresh_projects(cx);
                    }
                }));
            }
        }
        this
    }

    fn push_to_diagram(&mut self, cx: &mut Context<Self>) {
        let (Some(p), Some(d)) = (&self.project, &self.diagram) else { return };
        let tables: Vec<DiagramTable> = p.tables.values().map(to_diagram).collect();
        let positions: HashMap<String, (f32, f32)> = p.positions.clone().unwrap_or_default().into_iter().map(|(k, v)| (k, (v.x, v.y))).collect();
        d.update(cx, |d, cx| d.set_design_data(tables, positions, cx));
    }

    /// `commitProject`: persist immediately, then re-render the diagram.
    fn commit(&mut self, next: ErdProject, toast_save: bool, cx: &mut Context<Self>) {
        let saved = save_project(self.connection_id, &next);
        mark_feature("save");
        self.project = Some(saved);
        self.push_to_diagram(cx);
        if toast_save {
            Toast::success("ERD saved locally").show(cx);
        }
        cx.notify();
    }

    fn on_diagram(&mut self, e: DiagramEvent, cx: &mut Context<Self>) {
        let Some(current) = self.project.clone() else { return };
        match e {
            DiagramEvent::PositionsChanged(map) => {
                mark_feature("rearrange");
                let mut next = current;
                next.positions = Some(map.into_iter().map(|(k, (x, y))| (k, Pos { x, y })).collect());
                self.commit(next, false, cx);
            }
            DiagramEvent::RelationshipAdded(rel) => {
                // applyDesignRelationship → handleSchemaDataChange
                let had = current.tables.values().any(|t| t.columns.iter().any(|c| c.references.is_some()));
                let mut next = current.clone();
                for t in next.tables.values_mut() {
                    if t.name != rel.source_table {
                        continue;
                    }
                    for c in t.columns.iter_mut() {
                        if c.name == rel.source_column {
                            c.references = Some(ErdRef { schema: current.schema_name.clone(), table: rel.target_table.clone(), column: rel.target_column.clone() });
                        }
                    }
                }
                mark_feature("add-relationships");
                if had {
                    mark_feature("edit-relationships");
                }
                self.commit(next, false, cx);
            }
            DiagramEvent::AddTable => self.open_sheet(None, cx),
            DiagramEvent::EditTable(name) => self.open_sheet(Some(name), cx),
            DiagramEvent::DeleteTable(name) => {
                let mut next = current;
                next.tables.retain(|_, t| t.name != name);
                for t in next.tables.values_mut() {
                    for c in t.columns.iter_mut() {
                        if c.references.as_ref().is_some_and(|r| r.table == name) {
                            c.references = None;
                        }
                    }
                }
                let mut positions = next.positions.take().unwrap_or_default();
                positions.remove(&name);
                next.positions = Some(positions);
                self.commit(next, false, cx);
                Toast::success("Table deleted").show(cx);
            }
            DiagramEvent::EditRelationship(rel) => self.open_relationship(rel, cx),
            DiagramEvent::Save => self.commit(current, true, cx),
            DiagramEvent::ExportSql => self.export_sql(cx),
        }
    }

    /// `handleExportSql`: clipboard + `<name>.sql` in Downloads.
    fn export_sql(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let tables: Vec<DiagramTable> = p.tables.values().map(to_diagram).collect();
        if tables.is_empty() {
            Toast::error("Add at least one table before exporting SQL").show(cx);
            return;
        }
        let db = if p.db_type.is_empty() { self.db_type.clone() } else { p.db_type.clone() };
        let sql = build_schema_sql(&tables, &p.schema_name, &db);
        if sql.trim().is_empty() {
            Toast::error("Nothing to export").show(cx);
            return;
        }
        let mut slug = String::new();
        for ch in p.name.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' || ch == '-' {
                slug.push(ch);
            } else if !slug.ends_with('-') {
                slug.push('-');
            }
        }
        let slug = slug.trim_matches('-').to_lowercase();
        let file = format!("{}.sql", if slug.is_empty() { "erd".to_string() } else { slug });
        cx.write_to_clipboard(ClipboardItem::new_string(sql.clone()));
        mark_feature("export-sql");
        if std::fs::write(downloads_path(&file), sql).is_ok() {
            Toast::success("SQL copied and downloaded").show(cx);
        } else {
            Toast::success("SQL copied to clipboard").show(cx);
        }
    }

    fn table_list(&self) -> Vec<ErdTable> {
        self.project.as_ref().map(|p| p.tables.values().cloned().collect()).unwrap_or_default()
    }

    fn open_sheet(&mut self, editing: Option<String>, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let initial = editing.and_then(|n| p.tables.values().find(|t| t.name == n).cloned());
        let opts = type_options(&p.db_type);
        let default_type = opts.first().copied().unwrap_or("TEXT");
        let Some(window) = cx.active_window() else { return };
        let mut built: Option<TableSheet> = None;
        let _ = window.update(cx, |_, window, cx| {
            let name = cx.new(|cx| InputState::new(window, cx).placeholder("users").default_value(initial.as_ref().map(|t| t.name.clone()).unwrap_or_default()));
            let mk = |c: &ErdColumn, window: &mut Window, cx: &mut App| ColRow {
                name: cx.new(|cx| InputState::new(window, cx).placeholder("column").default_value(c.name.clone())),
                ty: c.ty.clone(),
                primary: c.is_primary,
                nullable: c.is_nullable,
                references: c.references.clone(),
            };
            let cols = match &initial {
                Some(t) => t.columns.iter().map(|c| mk(c, window, cx)).collect(),
                None => {
                    let ty = if opts.contains(&"UUID") { "UUID" } else if opts.contains(&"INTEGER") { "INTEGER" } else { default_type };
                    vec![mk(&ErdColumn { name: "id".into(), ty: ty.into(), is_primary: true, is_nullable: false, references: None }, window, cx)]
                }
            };
            built = Some(TableSheet { initial: initial.clone(), name, cols, error: None });
        });
        self.sheet = built;
        cx.notify();
    }

    fn sheet_dirty(&self, cx: &App) -> bool {
        let Some(s) = &self.sheet else { return false };
        let name = s.name.read(cx).value().to_string();
        match &s.initial {
            None => !name.trim().is_empty() || s.cols.iter().any(|c| c.name.read(cx).value().trim() != "id"),
            Some(i) => {
                name != i.name
                    || s.cols.len() != i.columns.len()
                    || s.cols.iter().zip(i.columns.iter()).any(|(c, p)| {
                        c.name.read(cx).value() != p.name.as_str() || c.ty != p.ty || c.primary != p.is_primary || c.nullable != p.is_nullable || c.references.as_ref().map(|r| (&r.table, &r.column)) != p.references.as_ref().map(|r| (&r.table, &r.column))
                    })
            }
        }
    }

    fn close_sheet(&mut self, cx: &mut Context<Self>) {
        let dirty = self.sheet_dirty(cx);
        let this = cx.entity();
        crate::fk_sheet::close_with_confirm(dirty, cx, move |cx| {
            this.update(cx, |v, cx| {
                v.sheet = None;
                cx.notify();
            })
        });
    }

    /// `handleSubmit` + `handleSubmitTable`.
    fn submit_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.project.clone() else { return };
        let Some(s) = self.sheet.as_mut() else { return };
        let trimmed = s.name.read(cx).value().trim().to_string();
        let editing = s.initial.as_ref().map(|t| t.name.clone());
        let names: Vec<String> = s.cols.iter().map(|c| c.name.read(cx).value().trim().to_string()).collect();
        let existing: Vec<String> = current.tables.values().map(|t| t.name.clone()).collect();
        let initial_lc = editing.clone().unwrap_or_default().to_lowercase();
        let mut lc: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
        lc.sort();
        lc.dedup();
        let error = if trimmed.is_empty() {
            Some("Table name is required")
        } else if existing.iter().any(|n| n.to_lowercase() == trimmed.to_lowercase() && n.to_lowercase() != initial_lc) {
            Some("A table with this name already exists")
        } else if s.cols.is_empty() {
            Some("Add at least one column")
        } else if names.iter().any(|n| n.is_empty()) {
            Some("Every column needs a name")
        } else if s.cols.iter().any(|c| c.ty.trim().is_empty()) {
            Some("Every column needs a type")
        } else if lc.len() != names.len() {
            Some("Column names must be unique")
        } else {
            None
        };
        if let Some(e) = error {
            s.error = Some(e.into());
            cx.notify();
            return;
        }
        let mut table = ErdTable {
            schema: current.schema_name.clone(),
            name: trimmed,
            columns: s
                .cols
                .iter()
                .zip(names.iter())
                .map(|(c, n)| ErdColumn { name: n.clone(), ty: c.ty.trim().into(), is_primary: c.primary, is_nullable: if c.primary { false } else { c.nullable }, references: c.references.clone() })
                .collect(),
        };
        // Column renames must follow the references that point at them,
        // otherwise the relationship disappears and export SQL is broken.
        let column_renames: Vec<(String, String)> = s
            .initial
            .as_ref()
            .map(|initial| {
                initial
                    .columns
                    .iter()
                    .zip(table.columns.iter())
                    .filter(|(old, new)| old.name != new.name)
                    .map(|(old, new)| (old.name.clone(), new.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let old_table_schema = s.initial.as_ref().map(|t| t.schema.clone()).unwrap_or_else(|| current.schema_name.clone());
        self.sheet = None;
        let mut next = current.clone();
        if let Some(old) = editing.as_ref().filter(|o| **o != table.name) {
            next.tables.retain(|_, t| t.name != *old);
            for t in next.tables.values_mut() {
                for c in t.columns.iter_mut() {
                    if let Some(r) = c.references.as_mut().filter(|r| r.table == *old) {
                        r.table = table.name.clone();
                    }
                }
            }
            if let Some(p) = next.positions.as_mut() {
                if let Some(pos) = p.remove(old) {
                    p.insert(table.name.clone(), pos);
                }
            }
        }
        if let Some(old) = editing.as_ref().filter(|o| **o != table.name) {
            let new_name = table.name.clone();
            for c in table.columns.iter_mut() {
                if let Some(r) = c.references.as_mut().filter(|r| r.table == *old) {
                    r.table = new_name.clone();
                }
            }
        }
        if !column_renames.is_empty() {
            // Update incoming references before saving so renaming a referenced
            // column does not leave other tables pointing at the old name.
            let edited_key = table_key(&current.schema_name, &table.name);
            for t in next.tables.values_mut() {
                for c in t.columns.iter_mut() {
                    if let Some(r) = c.references.as_mut().filter(|r| r.schema == old_table_schema && r.table == table.name) {
                        if let Some((_, renamed)) = column_renames.iter().find(|(old, _)| *old == r.column) {
                            r.column = renamed.clone();
                        }
                    }
                }
            }
            if let Some(edited) = next.tables.get_mut(&edited_key) {
                for c in edited.columns.iter_mut() {
                    if let Some(r) = c.references.as_mut().filter(|r| r.schema == old_table_schema && r.table == table.name) {
                        if let Some((_, renamed)) = column_renames.iter().find(|(old, _)| *old == r.column) {
                            r.column = renamed.clone();
                        }
                    }
                }
            }
        }
        let has_cols = !table.columns.is_empty();
        let has_refs = table.columns.iter().any(|c| c.references.is_some());
        next.tables.insert(table_key(&current.schema_name, &table.name), table);
        self.commit(next, false, cx);
        mark_feature("add-tables");
        if has_cols {
            mark_feature("define-columns");
        }
        if has_refs {
            mark_feature("add-relationships");
        }
        Toast::success(if editing.is_some() { "Table updated" } else { "Table added" }).show(cx);
    }

    fn render_sheet(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = cx.tokens().clone();
        let s = self.sheet.as_ref()?;
        let this = cx.entity();
        let schema = self.project.as_ref().map(|p| p.schema_name.clone()).unwrap_or_default();
        let opts = type_options(self.project.as_ref().map_or("", |p| p.db_type.as_str()));
        let default_type = opts.first().copied().unwrap_or("TEXT").to_string();
        let current_name = s.initial.as_ref().map(|i| i.name.clone()).unwrap_or_else(|| s.name.read(cx).value().to_string());
        let fk_targets: Vec<ErdTable> = self.table_list().into_iter().filter(|t| t.name.to_lowercase() != current_name.to_lowercase()).collect();
        fn upd(this: &Entity<ErdDesignerView>, i: usize, f: ColEdit, cx: &mut App) {
            this.update(cx, |v, cx| {
                if let Some(c) = v.sheet.as_mut().and_then(|s| s.cols.get_mut(i)) {
                    f(c);
                }
                cx.notify();
            })
        }
        let mut cols = div().flex().flex_col().gap_2();
        for (i, c) in s.cols.iter().enumerate() {
            let mut types: Vec<String> = vec![c.ty.clone()];
            for o in opts {
                if !types.iter().any(|x| x == o) {
                    types.push(o.to_string());
                }
            }
            types.retain(|x| !x.is_empty());
            let (t1, t2, t3, t4, t5, t6, t7) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
            let first_target = fk_targets.first().map(|ft| (ft.name.clone(), ft.columns.iter().find(|c| c.is_primary).or(ft.columns.first()).map(|c| c.name.clone()).unwrap_or_default()));
            let targets_for_select = fk_targets.clone();
            let (schema1, schema2) = (schema.clone(), schema.clone());
            let target_cols: Vec<String> = c.references.as_ref().and_then(|r| fk_targets.iter().find(|t| t.name == r.table)).map(|t| t.columns.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
            let primary = c.primary;
            let check = |id: String, label: &'static str, cb: Checkbox| div().flex().items_center().gap(px(6.)).child(cb.into_any_element()).child(label).id(SharedString::from(id));
            let mut card = div()
                .tw_rounded_lg()
                .border_1()
                .border_color(t.border)
                .bg(with_alpha(t.muted, 0.2))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().child(TextInput::new(&c.name).h(32.)))
                        .child(
                            div().w(px(152.)).flex_shrink_0().font_family(MONO).child(
                                Select::new(SharedString::from(format!("erd-col-type-{i}")))
                                    .search_threshold(0)
                                    .w_full()
                                    .options(types.iter().map(|x| SelectOption::new(x.clone(), x.clone())))
                                    .value(Some(c.ty.clone()))
                                    .placeholder("type")
                                    .on_change(move |v, _, cx| upd(&t1, i, Box::new(move |c| c.ty = v.to_string()), cx)),
                            ),
                        )
                        .child(Button::new(SharedString::from(format!("erd-col-del-{i}"))).ghost().size(ButtonSize::Icon).child(svg().path("ui/erd-trash-2.svg").size(px(14.)).text_color(t.muted_foreground)).on_click(move |_, _, cx| {
                            t2.update(cx, |v, cx| {
                                if let Some(s) = v.sheet.as_mut() {
                                    if i < s.cols.len() {
                                        s.cols.remove(i);
                                    }
                                }
                                cx.notify();
                            })
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .tw_text_xs()
                        .text_color(t.muted_foreground)
                        .child(check(
                            format!("erd-pkw-{i}"),
                            "Primary",
                            Checkbox::new(SharedString::from(format!("erd-pk-{i}"))).checked(c.primary).on_change(move |v, _, cx| {
                                upd(
                                    &t3,
                                    i,
                                    Box::new(move |c| {
                                        c.primary = v;
                                        if v {
                                            c.nullable = false;
                                        }
                                    }),
                                    cx,
                                )
                            }),
                        ))
                        .child(check(format!("erd-nullw-{i}"), "Nullable", Checkbox::new(SharedString::from(format!("erd-null-{i}"))).checked(c.nullable).disabled(primary).on_change(move |v, _, cx| upd(&t4, i, Box::new(move |c| c.nullable = v), cx))))
                        .child(check(
                            format!("erd-fkw-{i}"),
                            "Foreign key",
                            Checkbox::new(SharedString::from(format!("erd-fk-{i}"))).checked(c.references.is_some()).disabled(fk_targets.is_empty()).on_change(move |v, _, cx| {
                                let ft = first_target.clone();
                                let schema = schema1.clone();
                                upd(&t5, i, Box::new(move |c| c.references = if v { ft.clone().map(|(table, column)| ErdRef { schema: schema.clone(), table, column }) } else { None }), cx)
                            }),
                        )),
                );
            if let Some(r) = &c.references {
                let label = |s: &'static str| div().text_size(px(11.)).text_color(t.muted_foreground).child(s);
                card = card.child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap_2()
                        .child(div().flex().flex_col().gap_1().child(label("References table")).child(
                            Select::new(SharedString::from(format!("erd-ref-t-{i}")))
                                .w_full()
                                .options(fk_targets.iter().map(|x| SelectOption::new(x.name.clone(), x.name.clone())))
                                .value(Some(r.table.clone()))
                                .placeholder("Table")
                                .on_change(move |v, _, cx| {
                                    let target = targets_for_select.iter().find(|t| t.name == v.as_ref()).cloned();
                                    let col = target.and_then(|t| t.columns.iter().find(|c| c.is_primary).or(t.columns.first()).map(|c| c.name.clone())).unwrap_or_default();
                                    let schema = schema2.clone();
                                    upd(&t6, i, Box::new(move |c| c.references = Some(ErdRef { schema: schema.clone(), table: v.to_string(), column: col.clone() })), cx)
                                }),
                        ))
                        .child(div().flex().flex_col().gap_1().child(label("References column")).child(
                            Select::new(SharedString::from(format!("erd-ref-c-{i}")))
                                .w_full()
                                .options(target_cols.iter().map(|x| SelectOption::new(x.clone(), x.clone())))
                                .value(Some(r.column.clone()))
                                .placeholder("Column")
                                .on_change(move |v, _, cx| {
                                    upd(
                                        &t7,
                                        i,
                                        Box::new(move |c| {
                                            if let Some(r) = c.references.as_mut() {
                                                r.column = v.to_string();
                                            }
                                        }),
                                        cx,
                                    )
                                }),
                        )),
                );
            }
            cols = cols.child(card);
        }
        let (a, b, c2, d) = (this.clone(), this.clone(), this.clone(), this.clone());
        let editing = s.initial.is_some();
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().flex().flex_col().gap(px(6.)).child(Label::new("Table name")).child(TextInput::new(&s.name).h(36.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div().flex().items_center().justify_between().child(Label::new("Columns")).child(
                            Button::new("erd-add-col").ghost().size(ButtonSize::Sm).icon(IconName::Plus).label("Add column").on_click(move |_, window, cx| {
                                let ty = default_type.clone();
                                let name = cx.new(|cx| InputState::new(window, cx).placeholder("column"));
                                a.update(cx, |v, cx| {
                                    if let Some(s) = v.sheet.as_mut() {
                                        s.cols.push(ColRow { name, ty, primary: false, nullable: true, references: None });
                                    }
                                    cx.notify();
                                })
                            }),
                        ),
                    )
                    .child(cols),
            )
            .children(s.error.clone().map(|e| div().tw_text_xs().text_color(t.destructive).child(e)));
        let sheet = StudioSheet::new("erd-table-sheet")
            .title(if editing { "Edit table" } else { "Add table" })
            .contained(move |_, cx| b.update(cx, |v, cx| v.close_sheet(cx)))
            .child(body)
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("erd-sheet-cancel").ghost().size(ButtonSize::Sm).label("Cancel").on_click(move |_, _, cx| c2.update(cx, |v, cx| v.close_sheet(cx))))
                    .child(Button::new("erd-sheet-submit").size(ButtonSize::Sm).label(if editing { "Save table" } else { "Create table" }).on_click(move |_, _, cx| d.update(cx, |v, cx| v.submit_sheet(cx)))),
            );
        Some(sheet.into_any_element())
    }

    // ---- ErdEditRelationshipDialog ----------------------------------------------------------

    fn open_relationship(&mut self, initial: Relationship, cx: &mut Context<Self>) {
        let state = cx.new(|_| initial.clone());
        let tables = self.table_list();
        let this = cx.entity();
        rexa_ui::open_dialog(cx, move |_, cx| {
            let r = state.read(cx).clone();
            let src_cols: Vec<String> = tables.iter().find(|t| t.name == r.source_table).map(|t| t.columns.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
            let dst_cols: Vec<String> = tables.iter().find(|t| t.name == r.target_table).map(|t| t.columns.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
            let tk = cx.tokens().clone();
            let field = |label: &'static str, select: Select| div().flex().flex_col().gap(px(6.)).child(div().tw_text_xs().text_color(tk.muted_foreground).child(label)).child(select);
            let set = |f: fn(&mut Relationship, String)| {
                let st = state.clone();
                move |v: SharedString, _: &mut Window, cx: &mut App| {
                    st.update(cx, |r, cx| {
                        f(r, v.to_string());
                        cx.notify();
                    })
                }
            };
            let names: Vec<String> = tables.iter().map(|t| t.name.clone()).collect();
            let ready = !r.source_table.is_empty() && !r.source_column.is_empty() && !r.target_table.is_empty() && !r.target_column.is_empty();
            let (del, save) = (this.clone(), this.clone());
            let (orig, cur) = (initial.clone(), r.clone());
            let opt = |v: &str| (!v.is_empty()).then(|| v.to_string());
            Dialog::new()
                .title("Edit relationship")
                .max_w(448.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .py_1()
                        .child(field(
                            "From table",
                            Select::new("erd-rel-st").w_full().placeholder("Table").options(names.iter().map(|n| SelectOption::new(n.clone(), n.clone()))).value(opt(&r.source_table)).on_change(set(|r, v| {
                                r.source_table = v;
                                r.source_column.clear();
                            })),
                        ))
                        .child(field("From column", Select::new("erd-rel-sc").w_full().placeholder("Column").options(src_cols.iter().map(|n| SelectOption::new(n.clone(), n.clone()))).value(opt(&r.source_column)).on_change(set(|r, v| r.source_column = v))))
                        .child(field(
                            "To table",
                            Select::new("erd-rel-tt").w_full().placeholder("Table").options(names.iter().filter(|n| **n != r.source_table).map(|n| SelectOption::new(n.clone(), n.clone()))).value(opt(&r.target_table)).on_change(set(|r, v| {
                                r.target_table = v;
                                r.target_column.clear();
                            })),
                        ))
                        .child(field("To column", Select::new("erd-rel-tc").w_full().placeholder("Column").options(dst_cols.iter().map(|n| SelectOption::new(n.clone(), n.clone()))).value(opt(&r.target_column)).on_change(set(|r, v| r.target_column = v)))),
                )
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("erd-rel-del").destructive().size(ButtonSize::Sm).label("Delete").on_click(move |_, _, cx| {
                            let o = orig.clone();
                            rexa_ui::close_top(cx);
                            del.update(cx, |v, cx| v.update_relationship(&o, None, cx));
                        }))
                        .child(Button::new("erd-rel-save").size(ButtonSize::Sm).label("Save").disabled(!ready).on_click({
                            let orig = initial.clone();
                            move |_, _, cx| {
                                let (o, c) = (orig.clone(), cur.clone());
                                rexa_ui::close_top(cx);
                                save.update(cx, |v, cx| v.update_relationship(&o, Some(c), cx));
                            }
                        })),
                )
        });
    }

    /// `handleSaveRelationship` (Some) / `handleDeleteRelationship` (None): the
    /// previous source column loses its reference, the new one gains it.
    fn update_relationship(&mut self, previous: &Relationship, next_rel: Option<Relationship>, cx: &mut Context<Self>) {
        let Some(current) = self.project.clone() else { return };
        let mut next = current.clone();
        for t in next.tables.values_mut() {
            let tname = t.name.clone();
            for c in t.columns.iter_mut() {
                if tname == previous.source_table && c.name == previous.source_column {
                    c.references = None;
                }
                if let Some(rel) = &next_rel {
                    if tname == rel.source_table && c.name == rel.source_column {
                        c.references = Some(ErdRef { schema: current.schema_name.clone(), table: rel.target_table.clone(), column: rel.target_column.clone() });
                    }
                }
            }
        }
        self.commit(next, false, cx);
        mark_feature("edit-relationships");
        Toast::success(if next_rel.is_some() { "Relationship updated" } else { "Relationship deleted" }).show(cx);
    }

    // ---- ErdsPanel ----------------------------------------------------------------------------

    fn refresh_projects(&mut self, cx: &mut Context<Self>) {
        self.projects = list_projects(self.connection_id);
        cx.notify();
    }

    fn handle_new(&mut self, cx: &mut Context<Self>) {
        let schema = common::default_schema(&self.session);
        let p = create_project(self.connection_id, "New ERD", &schema, &self.db_type, BTreeMap::new(), None);
        mark_feature("create");
        self.refresh_projects(cx);
        open_project_tab(&p, cx);
        Toast::success("ERD project created").show(cx);
    }

    fn handle_import(&mut self, cx: &mut Context<Self>) {
        let schema = common::default_schema(&self.session);
        let d = self.session.driver.clone();
        let s = schema.clone();
        let fut = runtime::spawn(async move { d.all_tables_with_columns(Some(&s)).await });
        let (connection_id, db_type) = (self.connection_id, self.db_type.clone());
        cx.spawn(async move |this, cx| {
            let rows = fut.await.unwrap_or_default();
            this.update(cx, |v, cx| {
                let mut tables = BTreeMap::new();
                for t in super::tables_from_columns(&rows) {
                    if t.schema.eq_ignore_ascii_case(&schema) {
                        tables.insert(table_key(&t.schema, &t.name), from_diagram(&t));
                    }
                }
                let n = tables.len();
                let p = create_project(connection_id, &format!("{schema} ERD"), &schema, &db_type, tables, None);
                mark_feature("create");
                mark_feature("import-db");
                if n > 0 {
                    mark_feature("add-tables");
                    mark_feature("define-columns");
                }
                v.refresh_projects(cx);
                open_project_tab(&p, cx);
                Toast::success(if n > 0 { format!("Imported {n} tables") } else { "Created empty ERD (no tables in current schema)".into() }).show(cx);
            })
            .ok();
        })
        .detach();
    }

    fn handle_rename(&mut self, p: ErdProject, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(p.name.clone()));
        let this = cx.entity();
        rexa_ui::open_dialog(cx, move |_, _| {
            let (inp, this, p) = (input.clone(), this.clone(), p.clone());
            Dialog::new()
                .title("Rename ERD")
                .max_w(384.)
                .child(TextInput::new(&input).h(36.))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("erd-rn-cancel").ghost().size(ButtonSize::Sm).label("Cancel").on_click(|_, _, cx| rexa_ui::close_top(cx)))
                        .child(Button::new("erd-rn-ok").size(ButtonSize::Sm).label("Rename").on_click(move |_, _, cx| {
                            let draft = inp.read(cx).value().trim().to_string();
                            let name = if draft.is_empty() { p.name.clone() } else { draft };
                            rexa_ui::close_top(cx);
                            this.update(cx, |v, cx| {
                                if let Some(mut e) = get_project(v.connection_id, &p.id) {
                                    e.name = name.clone();
                                    save_project(v.connection_id, &e);
                                    rexa_core::emit_studio(rexa_core::StudioEvent::RenameTab { tab: TabSpec::View { view: "erd-designer".into(), params: serde_json::json!({ "id": format!("erd-{}", e.id) }) }, title: name }, cx);
                                    v.refresh_projects(cx);
                                    Toast::success("ERD renamed").show(cx);
                                }
                            });
                        })),
                )
        });
    }

    fn handle_delete(&mut self, p: ErdProject, cx: &mut Context<Self>) {
        let ok = rexa_ui::confirm(rexa_ui::ConfirmOptions::destructive("Delete ERD").description(format!("Delete \"{}\"? This cannot be undone.", p.name)).confirm_text("Delete"), cx);
        cx.spawn(async move |this, cx| {
            if ok.await {
                this.update(cx, |v, cx| {
                    delete_project(v.connection_id, &p.id);
                    rexa_core::emit_studio(rexa_core::StudioEvent::CloseTab(TabSpec::View { view: "erd-designer".into(), params: serde_json::json!({ "id": format!("erd-{}", p.id) }) }), cx);
                    v.refresh_projects(cx);
                    Toast::success("ERD deleted").show(cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn handle_duplicate(&mut self, p: ErdProject, cx: &mut Context<Self>) {
        create_project(self.connection_id, &format!("{} (copy)", p.name), &p.schema_name, &p.db_type, p.tables.clone(), p.positions.clone());
        self.refresh_projects(cx);
        Toast::success("ERD duplicated").show(cx);
    }

    fn handle_export(&mut self, p: ErdProject, cx: &mut Context<Self>) {
        let name: String = p.name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' { c } else { '_' }).collect();
        let json = serde_json::to_string_pretty(&p).unwrap_or_default();
        match std::fs::write(downloads_path(&format!("{name}.erd.json")), json) {
            Ok(()) => {
                Toast::success("ERD exported").show(cx);
            }
            Err(e) => {
                Toast::error(format!("{e}")).show(cx);
            }
        }
    }

    fn render_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        if self.projects.is_empty() {
            return rexa_ui::empty_canvas::welcome(&t, rexa_ui::empty_canvas::Preview::Diagram,
                "Map your database", "Generate a schema with AI, start from scratch, or import your existing tables.",
                Some(div().flex().gap_2()
                    .child(Button::new("erd-new").outline().icon(IconName::Plus).label("New diagram").on_click(cx.listener(|v, _, _, cx| v.handle_new(cx))))
                    .child(Button::new("erd-import").ghost().label("Import from database").on_click(cx.listener(|v, _, _, cx| v.handle_import(cx))))
                    .into_any_element()))
                .bg(t.studio_bg)
                .into_any_element();
        }
        // ROW: flex h-8 items-center gap-2 rounded-lg px-1 text-sm text-muted-foreground hover:bg-white/5 hover:text-foreground
        let row = move |id: SharedString| div().id(id).flex().h_8().w_full().items_center().gap_2().tw_rounded_lg().px_1().tw_text_sm().text_color(t.muted_foreground).cursor_pointer().hover(move |s| s.bg(rexa_ui::veil(0.05)).text_color(t.foreground));
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .pt_1()
            .w(px(288.))
            .child(row("erd-new".into()).child(Icon::new(IconName::Plus).size_4()).child("New ERD").on_click(cx.listener(|v, _, _, cx| v.handle_new(cx))))
            .child(row("erd-import".into()).child(Icon::new(IconName::Download).size_4().rotate(gpui::percentage(0.5))).child("Import from database").on_click(cx.listener(|v, _, _, cx| v.handle_import(cx))));
        for p in self.projects.clone() {
            let group = SharedString::from(format!("erd-item-{}", p.id));
            let menu_id = format!("erd-pmenu-{}", p.id);
            let open = rexa_ui::dropdown_open(&menu_id, cx);
            let this = cx.entity();
            let (p1, p2) = (p.clone(), p.clone());
            list = list.child(
                row(SharedString::from(format!("erd-p-{}", p.id)))
                    .group(group.clone())
                    .when(open, |d| d.bg(rexa_ui::veil(0.05)).text_color(t.foreground))
                    .child(
                        div()
                            .id(SharedString::from(format!("erd-po-{}", p.id)))
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(IconName::GitFork).size_4().flex_shrink_0())
                            .child(div().truncate().child(p.name.clone()))
                            .on_click(move |_, _, cx| open_project_tab(&p1, cx)),
                    )
                    .child(
                        DropdownMenu::new(SharedString::from(menu_id.clone()))
                            .side(Side::Right)
                            .align(Align::Start)
                            .trigger(
                                div()
                                    .size_6()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .text_color(t.muted_foreground)
                                    .when(!open, |d| d.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.)))
                                    .hover(move |s| s.bg(rexa_ui::veil(0.1)).text_color(t.foreground))
                                    .child(Icon::new(IconName::Ellipsis).size(px(14.))),
                            )
                            .menu(move |m, _, cx| {
                                let tk = cx.tokens().clone();
                                let (a, b, c, d) = (this.clone(), this.clone(), this.clone(), this.clone());
                                let (pa, pb, pc, pd) = (p2.clone(), p2.clone(), p2.clone(), p2.clone());
                                m.min_w(160.)
                                    .bg(tk.var_or("--shell-history-bg", tk.popover))
                                    .label(p2.name.clone())
                                    .separator()
                                    .item(MenuItem::new("Rename").icon(IconName::Pencil).icon_size(14.).on_select(move |w, cx| a.update(cx, |v, cx| v.handle_rename(pa.clone(), w, cx))))
                                    .item(MenuItem::new("Duplicate").icon(IconName::Copy).icon_size(14.).on_select(move |_, cx| b.update(cx, |v, cx| v.handle_duplicate(pb.clone(), cx))))
                                    .item(MenuItem::new("Export JSON").icon(IconName::Download).icon_size(14.).on_select(move |_, cx| c.update(cx, |v, cx| v.handle_export(pc.clone(), cx))))
                                    .separator()
                                    .item(MenuItem::new("Delete").leading(svg().path("ui/erd-trash-2.svg").size(px(14.)).text_color(tk.destructive)).destructive().on_select(move |_, cx| d.update(cx, |v, cx| v.handle_delete(pd.clone(), cx))))
                            }),
                    ),
            );
        }
        div().size_full().flex().justify_center().pt_8().bg(t.studio_bg).text_color(t.foreground).child(list).into_any_element()
    }
}

impl Render for ErdDesignerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        if self.erd_id.is_none() {
            return self.render_panel(cx);
        }
        let Some(diagram) = self.diagram.clone() else {
            return div().size_full().flex().items_center().justify_center().bg(t.studio_bg).tw_text_sm().text_color(t.muted_foreground).child("ERD project not found. It may have been deleted.").into_any_element();
        };
        let open = self.render_sheet(cx).is_some();
        rexa_ui::sheet_dock::sync(cx, open, 420., |this, _, cx| this.render_sheet(cx));
        div().size_full().relative().flex().flex_col().min_h_0().child(div().flex_1().min_h_0().child(diagram)).into_any_element()
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-erd-designer", |spec, session, _window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        // `erd-project` is the tab id used by the earlier native editor.
        if view != "erd-designer" && view != "erd-project" {
            return None;
        }
        // `erd-<id>` (optionally `::pane::…`), `erd-project-<id>`, or the
        // tab's `erdId` / legacy `projectId`.
        let erd_id = params
            .get("erdId")
            .or_else(|| params.get("projectId"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                params.get("id").and_then(|v| v.as_str()).and_then(|id| {
                    let id = id.split("::pane::").next().unwrap_or(id);
                    id.strip_prefix("erd-project-")
                        .or_else(|| id.strip_prefix("erd-"))
                        .filter(|s| !s.is_empty() && *s != "designer" && *s != "project")
                        .map(str::to_string)
                })
            });
        Some(Into::<AnyView>::into(cx.new(|cx| ErdDesignerView::new(session, erd_id, cx))))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_projects_migrate() {
        let raw = r#"[{"id":"erd-1","name":"Old","schemaName":"public","dbType":"postgres","tables":[{"schema":"public","name":"users","columns":[{"name":"id","type":"int","isPrimary":true,"isNullable":false,"references":null},{"name":"parent_id","type":"int","isPrimary":false,"isNullable":true,"references":["public","users","id"]}]}],"positions":{"users":[1.0,2.0]}}]"#;
        let projects = legacy_projects(raw);
        assert_eq!(projects.len(), 1);
        let project = &projects[0];
        assert_eq!(project.id, "erd-1");
        assert_eq!(project.tables["public.users"].columns[1].references.as_ref().unwrap().table, "users");
        assert_eq!(project.positions.as_ref().unwrap()["users"], Pos { x: 1., y: 2. });
    }

    #[test]
    fn project_json_matches_original_shape() {
        let raw = r#"[{"id":"erd_x_1","name":"N","schemaName":"public","dbType":"postgres","tables":{"public.users":{"schema":"public","name":"users","columns":[{"name":"id","type":"UUID","isPrimary":true,"isNullable":false,"references":null}]}},"positions":{"users":{"x":1,"y":2}},"createdAt":"a","updatedAt":"b"}]"#;
        let v: Vec<ErdProject> = serde_json::from_str(raw).unwrap();
        assert_eq!(v[0].tables["public.users"].columns[0].ty, "UUID");
        assert_eq!(v[0].positions.as_ref().unwrap()["users"], Pos { x: 1., y: 2. });
        let back = serde_json::to_string(&v).unwrap();
        assert!(back.contains("\"schemaName\":\"public\"") && back.contains("\"isPrimary\":true"));
        let iso = now_iso();
        assert!(iso.ends_with('Z') && iso.len() == 24, "{iso}");
        assert!(uid().starts_with("erd_"));
    }
}
