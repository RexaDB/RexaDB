//! Port of components/studio/database/schema-diagram.tsx (`SchemaDiagram`):
//! the read-only live "Schema Diagram" (`database-schema` / `TabSpec::Erd`) and,
//! with `mode="editable"`, the canvas of the ERD designer ([`designer`]).
//!
//! The original is a React Flow (`@xyflow/react` 12) surface. Its behaviour is
//! reproduced here with React Flow's defaults and the props the original passes:
//! - wheel / two-finger scroll zooms around the pointer (`zoomOnScroll`, d3-zoom's
//!   `k · 2^(-deltaY · 0.002)`; scrolling up zooms in), trackpad pinch zooms,
//!   dragging the pane pans, double-click zooms in ×2 (250ms), zoom 0.2–2;
//! - `fitView` on open (padding 0.1) then `fitView({ duration: 400, padding: 0.2 })`
//!   after each layout of new data; Controls (zoom in/out ×1.2, fit view);
//! - node dragging by the header (`dragHandle: ".drag-handle"`), node / edge
//!   selection (selected node raised to the top, selected edge outlines both
//!   tables, tints the two columns and shows the relation badge);
//! - drag-to-connect from the row handles (`connectionRadius 48`, loose mode),
//!   which opens the add-FK sheet (Postgres) or adds a design relationship.
//!
//! The surface is painted by [`canvas`] (one element per frame instead of a
//! tree of hundreds of nodes) so panning and zooming stay smooth. Layout is a
//! faithful port of dagre ([`dagre`]), so tables land where the original puts them.

pub mod canvas;
pub mod dagre;
pub mod designer;
pub mod layout;

use crate::common;
use canvas::{EdgeRef, Frame, Hit, Part, Side, TextCache, Viewport, MAX_ZOOM, MIN_ZOOM};
use gpui::{
    div, point, prelude::*, px, svg, AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Entity, EventEmitter, FontWeight, Global,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window,
};
use layout::{LayoutNode, NODE_WIDTH};
use rexa_core::{runtime, studio_bus, Session, StudioEvent, TabSpec};
use rexa_drivers::SchemaColumn;
use rexa_ui::widgets::Icon;
use rexa_ui::{tw, with_alpha, ActiveTokens, Align, Button, ButtonSize, ButtonVariant, DropdownMenu, IconName, MenuItem, Spinner, Toast, Tw, MONO};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramColumn {
    pub name: String,
    pub r#type: String,
    pub is_primary: bool,
    pub is_nullable: bool,
    /// (schema, table, column)
    pub references: Option<(String, String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTable {
    pub schema: String,
    pub name: String,
    pub columns: Vec<DiagramColumn>,
}

/// Group `all_tables_with_columns` rows into tables (the studio's `schemaData`).
pub fn tables_from_columns(rows: &[SchemaColumn]) -> Vec<DiagramTable> {
    let mut out: Vec<DiagramTable> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    for r in rows {
        let col = DiagramColumn {
            name: r.column_name.clone(),
            r#type: r.data_type.clone(),
            is_primary: r.is_primary,
            is_nullable: r.is_nullable,
            references: match (&r.referenced_table_name, &r.referenced_column_name) {
                (Some(t), Some(c)) => Some((r.referenced_table_schema.clone().unwrap_or_else(|| r.table_schema.clone()), t.clone(), c.clone())),
                _ => None,
            },
        };
        let key = (r.table_schema.clone(), r.table_name.clone());
        match index.get(&key) {
            Some(&i) => {
                let t = &mut out[i];
                if !t.columns.iter().any(|c| c.name == col.name) {
                    t.columns.push(col)
                }
            }
            None => {
                index.insert(key, out.len());
                out.push(DiagramTable { schema: r.table_schema.clone(), name: r.table_name.clone(), columns: vec![col] });
            }
        }
    }
    out
}

/// `a.localeCompare(b)` (ICU root collation, approximated): punctuation <
/// digits < letters, case-insensitive first, lowercase first on ties.
pub fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(u8, char)> {
        s.chars()
            .map(|c| {
                let class = if c.is_alphabetic() { 2 } else if c.is_numeric() { 1 } else { 0 };
                (class, c.to_lowercase().next().unwrap_or(c))
            })
            .collect()
    };
    key(a).cmp(&key(b)).then_with(|| {
        let tie = |s: &str| s.chars().map(|c| c.is_uppercase()).collect::<Vec<_>>();
        tie(a).cmp(&tie(b))
    })
}

fn quote(v: &str, db: &str) -> String {
    match db {
        "mysql" | "clickhouse" => format!("`{v}`"),
        "mssql" => format!("[{v}]"),
        _ => format!("\"{}\"", v.replace('"', "\"\"")),
    }
}

fn quote_table(schema: &str, table: &str, db: &str) -> String {
    if db == "sqlite" {
        quote(table, db)
    } else {
        format!("{}.{}", quote(schema, db), quote(table, db))
    }
}

/// `buildTableSql`.
pub fn build_table_sql(t: &DiagramTable, schema: &str, db: &str) -> String {
    let mut lines: Vec<String> = t
        .columns
        .iter()
        .map(|c| {
            let mut l = format!("  {} {}", quote(&c.name, db), c.r#type);
            if !c.is_nullable {
                l.push_str(" NOT NULL");
            }
            if let Some((s, tb, col)) = &c.references {
                l.push_str(&format!(" REFERENCES {} ({})", quote_table(s, tb, db), quote(col, db)));
            }
            l
        })
        .collect();
    let pks: Vec<String> = t.columns.iter().filter(|c| c.is_primary).map(|c| quote(&c.name, db)).collect();
    if !pks.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    format!("CREATE TABLE {} (\n{}\n);", quote_table(schema, &t.name, db), lines.join(",\n"))
}

/// `buildSchemaSql` (referenced tables first).
pub fn build_schema_sql(tables: &[DiagramTable], schema: &str, db: &str) -> String {
    let by: HashMap<&str, &DiagramTable> = tables.iter().map(|t| (t.name.as_str(), t)).collect();
    let mut visited = std::collections::HashSet::new();
    let mut visiting = std::collections::HashSet::new();
    let mut ordered: Vec<&DiagramTable> = Vec::new();
    fn visit<'a>(n: &'a str, by: &HashMap<&'a str, &'a DiagramTable>, schema: &str, visited: &mut std::collections::HashSet<&'a str>, visiting: &mut std::collections::HashSet<&'a str>, out: &mut Vec<&'a DiagramTable>) {
        if visited.contains(n) || visiting.contains(n) {
            return;
        }
        let Some(t) = by.get(n) else { return };
        visiting.insert(n);
        for c in &t.columns {
            if let Some((s, tb, _)) = &c.references {
                if s.eq_ignore_ascii_case(schema) {
                    if let Some(k) = by.keys().find(|k| **k == tb.as_str()) {
                        visit(k, by, schema, visited, visiting, out);
                    }
                }
            }
        }
        visiting.remove(n);
        visited.insert(n);
        out.push(t);
    }
    for t in tables {
        visit(&t.name, &by, schema, &mut visited, &mut visiting, &mut ordered);
    }
    ordered.iter().map(|t| build_table_sql(t, schema, db)).collect::<Vec<_>>().join("\n\n")
}

/// `SchemaDiagramRelationship`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Relationship {
    pub source_table: String,
    pub source_column: String,
    pub target_table: String,
    pub target_column: String,
}

/// Callbacks of the editable diagram (ERD designer props).
#[derive(Clone, Debug)]
pub enum DiagramEvent {
    PositionsChanged(HashMap<String, (f32, f32)>),
    /// `onSchemaDataChange` after a drag-to-connect (`applyDesignRelationship`).
    RelationshipAdded(Relationship),
    AddTable,
    EditTable(String),
    DeleteTable(String),
    EditRelationship(Relationship),
    Save,
    ExportSql,
}

/// `studio.schemaHighlightedTable` (set by "View Schema" in the tables list).
#[derive(Default)]
pub struct SchemaHighlight {
    pub table: Option<String>,
    pub generation: u64,
}
impl Global for SchemaHighlight {}

/// `viewTableSchema`: highlight `table` and open the schema diagram.
pub fn view_table_schema(schema: &str, table: &str, cx: &mut App) {
    let g = cx.default_global::<SchemaHighlight>();
    g.table = Some(table.to_string());
    g.generation += 1;
    rexa_core::open_tab(TabSpec::Erd { schema: schema.to_string() }, cx);
}

#[derive(Clone, Copy, PartialEq)]
enum LayoutMode {
    Auto,
    Grid,
}

enum Drag {
    Pan { start: Point<Pixels>, view0: Viewport, moved: bool },
    Node { idx: usize, start: Point<Pixels>, pos0: (f32, f32), moved: bool },
    Edge { idx: usize, start: Point<Pixels> },
    /// React Flow connection drag from a column handle (`onConnectStart`).
    Connect { table: usize, column: usize, side: Side, to: Point<f32>, snap: Option<(usize, usize, Side)> },
}

struct Anim {
    from: Viewport,
    to: Viewport,
    start: Instant,
    duration: f32,
}

pub struct SchemaDiagram {
    editable: bool,
    session: Option<Arc<Session>>,
    db_type: String,
    schema: String,
    schemas: Vec<String>,
    tables: Rc<Vec<DiagramTable>>,
    edges: Rc<Vec<EdgeRef>>,
    positions: Rc<Vec<(f32, f32)>>,
    /// Designer positions (`positions` prop): win over the layout.
    saved_positions: HashMap<String, (f32, f32)>,
    selected_node: Option<usize>,
    selected_edge: Option<usize>,
    hover: Hit,
    loading: bool,
    layout_mode: LayoutMode,
    view: Viewport,
    has_view: bool,
    anim: Option<Anim>,
    /// fitView queued until the canvas has a size: (node, padding, duration ms).
    pending_fit: Option<(Option<usize>, f32, f32)>,
    drag: Option<Drag>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    data_hash: String,
    copied: bool,
    downloading: bool,
    highlight_generation: u64,
    fk_sheet: Option<crate::fk_sheet::AddFkSheet>,
    text: Rc<RefCell<TextCache>>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<DiagramEvent> for SchemaDiagram {}

impl crate::fk_sheet::FkSheetHost for SchemaDiagram {
    fn fk_sheet(&mut self) -> &mut Option<crate::fk_sheet::AddFkSheet> {
        &mut self.fk_sheet
    }
    fn session(&self) -> Arc<Session> {
        self.session.clone().expect("live diagram")
    }
    fn on_fk_created(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }
}

impl SchemaDiagram {
    fn blank(editable: bool, db_type: String, schema: String) -> Self {
        SchemaDiagram {
            editable,
            session: None,
            db_type,
            schema,
            schemas: Vec::new(),
            tables: Rc::default(),
            edges: Rc::default(),
            positions: Rc::default(),
            saved_positions: HashMap::new(),
            selected_node: None,
            selected_edge: None,
            hover: Hit::Pane,
            loading: false,
            layout_mode: LayoutMode::Auto,
            view: Viewport { x: 0., y: 0., zoom: 1. },
            has_view: false,
            anim: None,
            pending_fit: None,
            drag: None,
            bounds: Rc::default(),
            data_hash: String::new(),
            copied: false,
            downloading: false,
            highlight_generation: 0,
            fk_sheet: None,
            text: Rc::default(),
            _subs: Vec::new(),
        }
    }

    /// The live diagram of the connected database.
    pub fn new_live(spec: TabSpec, session: Arc<Session>, schema: Option<String>, cx: &mut Context<Self>) -> Self {
        let my = spec.clone();
        let schema = schema.filter(|s| !s.is_empty()).unwrap_or_else(|| common::default_schema(&session));
        let mut this = Self::blank(false, common::db_type(&session).to_string(), schema);
        this.session = Some(session.clone());
        this.loading = true;
        this._subs = vec![
            cx.subscribe(&studio_bus(cx), move |v: &mut Self, _, e: &StudioEvent, cx| match e {
                StudioEvent::SchemaChanged => v.load(cx),
                StudioEvent::TabCommand { tab, command } if *tab == my && command == "REFRESH_CURRENT_TAB" => v.load(cx),
                _ => {}
            }),
            cx.observe_global::<SchemaHighlight>(|v: &mut Self, cx| v.apply_highlight(cx)),
        ];
        let fut = common::load_schemas(&session);
        cx.spawn(async move |this, cx| {
            if let Ok(s) = fut.await {
                this.update(cx, |v, cx| {
                    v.schemas = s;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        this.load(cx);
        this
    }

    /// The ERD designer canvas (`mode="editable"`).
    pub fn new_design(db_type: String, schema: String) -> Self {
        Self::blank(true, db_type, schema)
    }

    /// New `schemaData` / `positions` props for the designer.
    pub fn set_design_data(&mut self, tables: Vec<DiagramTable>, positions: HashMap<String, (f32, f32)>, cx: &mut Context<Self>) {
        self.saved_positions = positions;
        self.apply_tables(tables);
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else { return };
        self.loading = true;
        cx.notify();
        let d = session.driver.clone();
        let s = self.schema.clone();
        let fut = runtime::spawn(async move { d.all_tables_with_columns(Some(&s)).await });
        cx.spawn(async move |this, cx| {
            let r = fut.await;
            this.update(cx, |v, cx| {
                v.loading = false;
                match r {
                    Ok(rows) => {
                        let schema = v.schema.clone();
                        let tables = tables_from_columns(&rows).into_iter().filter(|t| t.schema.eq_ignore_ascii_case(&schema)).collect();
                        v.apply_tables(tables);
                        v.apply_highlight(cx);
                    }
                    Err(e) => {
                        Toast::error(format!("{e:#}")).show(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The layout effect: sort, build edges, lay out, keep saved positions and
    /// queue `fitView({ duration: 400, padding: 0.2 })` when the data changed.
    fn apply_tables(&mut self, mut tables: Vec<DiagramTable>) {
        tables.sort_by(|a, b| locale_cmp(&a.name, &b.name));
        let hash = tables.iter().map(|t| format!("{}:{}", t.name, t.columns.len())).collect::<Vec<_>>().join("|");
        let changed = hash != self.data_hash;
        self.data_hash = hash;
        let idx: HashMap<&str, usize> = tables.iter().enumerate().map(|(i, t)| (t.name.as_str(), i)).collect();
        let mut edges = Vec::new();
        for (si, t) in tables.iter().enumerate() {
            for (ci, c) in t.columns.iter().enumerate() {
                let Some((s, tb, tc)) = &c.references else { continue };
                if *s != self.schema {
                    continue;
                }
                let Some(&ti) = idx.get(tb.as_str()) else { continue };
                // A missing target handle renders no edge (React Flow error 008).
                let Some(tci) = tables[ti].columns.iter().position(|x| x.name == *tc) else { continue };
                edges.push(EdgeRef { source: si, source_col: ci, target: ti, target_col: tci });
            }
        }
        let sel_name = self.selected_node.and_then(|i| self.tables.get(i)).map(|t| t.name.clone());
        self.tables = Rc::new(tables);
        self.edges = Rc::new(edges);
        self.selected_node = sel_name.and_then(|n| self.tables.iter().position(|t| t.name == n));
        self.selected_edge = None;
        self.hover = Hit::Pane;
        self.relayout();
        if changed {
            self.pending_fit = Some((None, 0.2, 400.));
        }
    }

    fn layout_input(&self) -> (Vec<LayoutNode>, Vec<(String, String)>) {
        let nodes = self.tables.iter().map(|t| LayoutNode { id: t.name.clone(), height: layout::estimate_height(t.columns.len()) }).collect();
        let edges = self
            .tables
            .iter()
            .flat_map(|t| {
                t.columns.iter().filter_map(|c| {
                    let (s, tb, _) = c.references.as_ref()?;
                    (*s == self.schema && self.tables.iter().any(|x| x.name == *tb)).then(|| (t.name.clone(), tb.clone()))
                })
            })
            .collect();
        (nodes, edges)
    }

    fn relayout(&mut self) {
        let (nodes, edges) = self.layout_input();
        let pos = match self.layout_mode {
            LayoutMode::Auto => layout::dagre(&nodes, &edges),
            LayoutMode::Grid => layout::grid(&nodes, &edges),
        };
        self.positions = Rc::new(
            self.tables
                .iter()
                .map(|t| self.saved_positions.get(&t.name).copied().or_else(|| pos.get(&t.name).copied()).unwrap_or((0., 0.)))
                .collect(),
        );
    }

    /// `applyAutoLayout`: dagre ignoring saved positions, then fitView.
    fn apply_auto_layout(&mut self, cx: &mut Context<Self>) {
        self.layout_mode = LayoutMode::Auto;
        let (nodes, edges) = self.layout_input();
        let pos = layout::dagre(&nodes, &edges);
        self.positions = Rc::new(self.tables.iter().map(|t| pos.get(&t.name).copied().unwrap_or((0., 0.))).collect());
        if self.editable {
            cx.emit(DiagramEvent::PositionsChanged(self.position_map()));
        }
        self.pending_fit = Some((None, 0.2, 400.));
        cx.notify();
    }

    /// Like `applyAutoLayout`, but with the grid layout: ignore saved positions,
    /// persist the result and fit the view.
    fn apply_grid_layout(&mut self, cx: &mut Context<Self>) {
        self.layout_mode = LayoutMode::Grid;
        let (nodes, edges) = self.layout_input();
        let pos = layout::grid(&nodes, &edges);
        self.positions = Rc::new(self.tables.iter().map(|t| pos.get(&t.name).copied().unwrap_or((0., 0.))).collect());
        if self.editable {
            cx.emit(DiagramEvent::PositionsChanged(self.position_map()));
        }
        self.pending_fit = Some((None, 0.2, 400.));
        cx.notify();
    }

    fn position_map(&self) -> HashMap<String, (f32, f32)> {
        self.tables.iter().zip(self.positions.iter()).map(|(t, p)| (t.name.clone(), *p)).collect()
    }

    fn apply_highlight(&mut self, cx: &mut Context<Self>) {
        let Some(h) = cx.try_global::<SchemaHighlight>() else { return };
        if h.generation == self.highlight_generation {
            return;
        }
        let Some(name) = h.table.clone() else { return };
        if let Some(i) = self.tables.iter().position(|t| t.name == name) {
            self.highlight_generation = h.generation;
            self.pending_fit = Some((Some(i), 0.5, 800.));
            cx.notify();
        }
    }

    // ---- viewport ------------------------------------------------------------------

    fn size(&self) -> (f32, f32) {
        let b = self.bounds.get();
        (f32::from(b.size.width), f32::from(b.size.height))
    }

    /// `getViewportForBounds` for all nodes (or one).
    fn fit_viewport(&self, only: Option<usize>, padding: f32) -> Option<Viewport> {
        let (w, h) = self.size();
        if w <= 0. || h <= 0. || self.tables.is_empty() {
            return None;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (i, t) in self.tables.iter().enumerate() {
            if only.is_some_and(|o| o != i) {
                continue;
            }
            let (x, y) = self.positions[i];
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + NODE_WIDTH);
            y1 = y1.max(y + canvas::node_height(t.columns.len()));
        }
        let (bw, bh) = ((x1 - x0).max(1.), (y1 - y0).max(1.));
        let pad = |v: f32| ((v - v / (1. + padding)) * 0.5).floor();
        let (pxx, pyy) = (pad(w), pad(h));
        let zoom = ((w - 2. * pxx) / bw).min((h - 2. * pyy) / bh).clamp(MIN_ZOOM, MAX_ZOOM);
        let x = w / 2. - (x0 + bw / 2.) * zoom;
        let y = h / 2. - (y0 + bh / 2.) * zoom;
        // Asymmetric-padding correction of getViewportForBounds.
        let left = (x + x0 * zoom).floor();
        let top = (y + y0 * zoom).floor();
        let right = (w - (x + x1 * zoom)).floor();
        let bottom = (h - (y + y1 * zoom)).floor();
        let off = |a: f32, p: f32| (a - p).min(0.);
        Some(Viewport { x: x - off(left, pxx) + off(right, pxx), y: y - off(top, pyy) + off(bottom, pyy), zoom })
    }

    fn animate_to(&mut self, to: Viewport, duration: f32) {
        self.has_view = true;
        if duration <= 0. {
            self.view = to;
            self.anim = None;
        } else {
            self.anim = Some(Anim { from: self.view, to, start: Instant::now(), duration });
        }
    }

    fn zoom_at(&mut self, factor: f32, at: Point<f32>) {
        self.anim = None;
        let z2 = (self.view.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let r = z2 / self.view.zoom;
        self.view = Viewport { x: at.x - (at.x - self.view.x) * r, y: at.y - (at.y - self.view.y) * r, zoom: z2 };
    }

    fn zoom_center(&mut self, factor: f32) {
        let (w, h) = self.size();
        self.zoom_at(factor, point(w / 2., h / 2.));
    }

    fn local(&self, p: Point<Pixels>) -> Point<f32> {
        let o = self.bounds.get().origin;
        point(f32::from(p.x - o.x), f32::from(p.y - o.y))
    }

    /// `allowConnect`: editable, or Postgres / Supabase management.
    fn allow_connect(&self) -> bool {
        self.editable || matches!(self.db_type.as_str(), "postgres" | "supabase-mgmt")
    }

    fn paint_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.tables.len()).filter(|i| Some(*i) != self.selected_node).collect();
        if let Some(s) = self.selected_node.filter(|s| *s < self.tables.len()) {
            order.push(s);
        }
        order
    }

    fn colors(&self, cx: &App) -> canvas::Colors {
        let t = cx.tokens();
        canvas::Colors {
            foreground: t.foreground,
            muted_foreground: t.muted_foreground,
            muted: t.muted,
            card: t.card,
            border: t.border,
            primary: t.primary,
            background: t.background,
            // color-mix(in srgb, var(--primary) 40% | 60%, transparent)
            edge: with_alpha(t.primary, if t.dark { 0.4 } else { 0.6 }),
            // globals.css `.react-flow__handle { border: 2px solid #3b82f6 }`
            handle_border: tw("blue-500"),
            dark: t.dark,
        }
    }

    fn frame_with(&self, colors: canvas::Colors) -> Frame {
        let cursor = match (&self.drag, self.hover) {
            (Some(Drag::Pan { .. } | Drag::Node { .. }), _) => CursorStyle::ClosedHand,
            (Some(Drag::Connect { .. }), _) => CursorStyle::Arrow,
            (_, Hit::Node(_, Part::Header)) => CursorStyle::OpenHand,
            (_, Hit::Node(_, Part::Handle(..))) if self.allow_connect() => CursorStyle::OpenHand,
            (_, Hit::Node(..)) => CursorStyle::Arrow,
            (_, Hit::Edge(_)) => CursorStyle::PointingHand,
            (_, Hit::Pane) => CursorStyle::OpenHand,
        };
        let connecting = match &self.drag {
            Some(Drag::Connect { table, column, side, to, snap }) => {
                let from = canvas::handle_point(self.positions[*table], *column, *side);
                match snap {
                    Some((ti, ci, s)) => Some((from, *side, canvas::handle_point(self.positions[*ti], *ci, *s), *s)),
                    None => Some((from, *side, *to, if *side == Side::Left { Side::Right } else { Side::Left })),
                }
            }
            _ => None,
        };
        Frame {
            tables: self.tables.clone(),
            positions: self.positions.clone(),
            edges: self.edges.clone(),
            order: Rc::new(self.paint_order()),
            view: self.view,
            hover: self.hover,
            selected_edge: self.selected_edge,
            connecting,
            colors,
            cursor,
            text: self.text.clone(),
        }
    }

    fn frame(&self, cx: &App) -> Frame {
        self.frame_with(self.colors(cx))
    }

    /// Geometry-only frame (hit tests).
    fn geometry(&self) -> Frame {
        let k = gpui::black();
        self.frame_with(canvas::Colors { foreground: k, muted_foreground: k, muted: k, card: k, border: k, primary: k, background: k, edge: k, handle_border: k, dark: true })
    }

    // ---- actions ---------------------------------------------------------------------

    fn copy_sql(&mut self, cx: &mut Context<Self>) {
        if self.editable {
            cx.emit(DiagramEvent::ExportSql);
            return;
        }
        if matches!(self.db_type.as_str(), "mongodb" | "redis" | "spacetimedb") {
            Toast::info("Copy as SQL is available for relational schemas only").show(cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(build_schema_sql(&self.tables, &self.schema, &self.db_type)));
        self.copied = true;
        Toast::success("Schema SQL copied").show(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |v, cx| {
                v.copied = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_schema(&mut self, s: String, cx: &mut Context<Self>) {
        if s != self.schema {
            self.schema = s;
            self.tables = Rc::default();
            self.positions = Rc::default();
            self.edges = Rc::default();
            self.data_hash.clear();
            self.load(cx);
        }
    }

    fn download(&mut self, format: &'static str, cx: &mut Context<Self>) {
        let (w, h) = self.size();
        let frame = self.frame(cx);
        let bg = cx.tokens().studio_bg;
        let svg = export_svg(&frame, w, h, bg);
        let name = format!("schema-{}.{format}", self.schema);
        self.downloading = true;
        cx.notify();
        let task = runtime::spawn(async move {
            let dir = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Downloads")).unwrap_or_else(std::env::temp_dir);
            let mut path = dir.join(&name);
            let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
            let mut n = 1;
            while path.exists() {
                path = dir.join(format!("{stem} ({n}).{ext}"));
                n += 1;
            }
            let bytes = if format == "png" { diagram_png(&svg)? } else { svg.into_bytes() };
            std::fs::write(&path, bytes)?;
            anyhow::Ok(())
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |v, cx| {
                v.downloading = false;
                match r {
                    Ok(()) => {
                        Toast::success(format!("Successfully downloaded as {}", format.to_uppercase())).show(cx);
                    }
                    Err(e) => {
                        Toast::error(format!("{e:#}")).show(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `onConnect` / `onConnectEnd`.
    fn finish_connect(&mut self, from: (usize, usize, Side), target: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tt, tc)) = target else { return };
        if tt == from.0 {
            return;
        }
        // A drag that starts on a target (left) handle connects the other way round.
        let (src, dst) = if from.2 == Side::Left { ((tt, tc), (from.0, from.1)) } else { ((from.0, from.1), (tt, tc)) };
        let rel = Relationship {
            source_table: self.tables[src.0].name.clone(),
            source_column: self.tables[src.0].columns[src.1].name.clone(),
            target_table: self.tables[dst.0].name.clone(),
            target_column: self.tables[dst.0].columns[dst.1].name.clone(),
        };
        if self.editable {
            cx.emit(DiagramEvent::RelationshipAdded(rel));
            Toast::success("Relationship added").show(cx);
            return;
        }
        if !matches!(self.db_type.as_str(), "postgres" | "supabase-mgmt") {
            Toast::info("Relationship creation is available for Postgres only").show(cx);
            return;
        }
        let data = crate::fk_sheet::FkData {
            source_schema: self.schema.clone(),
            source_table: rel.source_table,
            source_column: rel.source_column,
            target_schema: self.schema.clone(),
            target_table: rel.target_table,
            target_column: rel.target_column,
        };
        self.fk_sheet = Some(crate::fk_sheet::AddFkSheet::new(data, window, cx));
        cx.notify();
    }

    fn relationship(&self, e: &EdgeRef) -> Relationship {
        Relationship {
            source_table: self.tables[e.source].name.clone(),
            source_column: self.tables[e.source].columns[e.source_col].name.clone(),
            target_table: self.tables[e.target].name.clone(),
            target_column: self.tables[e.target].columns[e.target_col].name.clone(),
        }
    }

    // ---- input ------------------------------------------------------------------------

    fn on_down(&mut self, e: &MouseDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.fk_sheet.is_some() {
            crate::fk_sheet::interact_outside(self, cx);
        }
        let local = self.local(e.position);
        let p = self.view.to_flow(local);
        match self.geometry().hit(p, self.allow_connect()) {
            Hit::Node(_, Part::Menu) => {}
            Hit::Node(i, Part::Handle(r, side)) if self.allow_connect() => {
                self.drag = Some(Drag::Connect { table: i, column: r, side, to: p, snap: None });
            }
            Hit::Node(i, part) => {
                self.selected_node = Some(i);
                self.selected_edge = None;
                if part == Part::Header {
                    self.drag = Some(Drag::Node { idx: i, start: e.position, pos0: self.positions[i], moved: false });
                }
            }
            Hit::Edge(i) => self.drag = Some(Drag::Edge { idx: i, start: e.position }),
            Hit::Pane => {
                if e.click_count == 2 {
                    // d3-zoom dblclick: scale ×2 around the pointer over 250ms.
                    let z2 = (self.view.zoom * 2.).clamp(MIN_ZOOM, MAX_ZOOM);
                    let r = z2 / self.view.zoom;
                    let to = Viewport { x: local.x - (local.x - self.view.x) * r, y: local.y - (local.y - self.view.y) * r, zoom: z2 };
                    self.animate_to(to, 250.);
                } else {
                    self.anim = None;
                    self.drag = Some(Drag::Pan { start: e.position, view0: self.view, moved: false });
                }
            }
        }
        cx.notify();
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let pressed = e.pressed_button == Some(MouseButton::Left);
        if !pressed && self.drag.is_some() {
            self.drag = None;
            cx.notify();
        }
        let flow = self.view.to_flow(self.local(e.position));
        let geometry = matches!(self.drag, Some(Drag::Connect { .. }) | None).then(|| self.geometry());
        match self.drag.as_mut() {
            Some(Drag::Pan { start, view0, moved }) => {
                let (dx, dy) = (f32::from(e.position.x - start.x), f32::from(e.position.y - start.y));
                *moved |= dx != 0. || dy != 0.;
                self.view = Viewport { x: view0.x + dx, y: view0.y + dy, zoom: view0.zoom };
                cx.notify();
            }
            Some(Drag::Node { idx, start, pos0, moved }) => {
                let (dx, dy) = (f32::from(e.position.x - start.x), f32::from(e.position.y - start.y));
                // nodeDragThreshold: 1
                if !*moved && dx.abs().max(dy.abs()) < 1. {
                    return;
                }
                *moved = true;
                let (i, p) = (*idx, (pos0.0 + dx / self.view.zoom, pos0.1 + dy / self.view.zoom));
                Rc::make_mut(&mut self.positions)[i] = p;
                cx.notify();
            }
            Some(Drag::Edge { .. }) => {}
            Some(Drag::Connect { table, to, snap, .. }) => {
                *to = flow;
                *snap = geometry.and_then(|g| g.closest_handle(flow, *table)).map(|(t, c, s, _)| (t, c, s));
                cx.notify();
            }
            None => {
                let hit = geometry.map_or(Hit::Pane, |g| g.hit(flow, self.allow_connect()));
                if hit != self.hover {
                    self.hover = hit;
                    cx.notify();
                }
            }
        }
    }

    fn on_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Pan { moved, .. }) => {
                if !moved {
                    // onPaneClick: clear the selection.
                    self.selected_node = None;
                    self.selected_edge = None;
                }
            }
            Some(Drag::Node { moved, .. }) => {
                if moved && self.editable {
                    cx.emit(DiagramEvent::PositionsChanged(self.position_map()));
                }
            }
            Some(Drag::Edge { idx, start }) => {
                let d = e.position - start;
                if f32::from(d.x).abs() + f32::from(d.y).abs() < 4. {
                    self.selected_edge = Some(idx);
                    self.selected_node = None;
                    if self.editable {
                        let rel = self.relationship(&self.edges[idx]);
                        cx.emit(DiagramEvent::EditRelationship(rel));
                    }
                }
            }
            Some(Drag::Connect { table, column, side, to, snap }) => {
                let target = match snap {
                    Some((t, c, _)) => Some((t, c)),
                    // onConnectEnd: the `[data-table][data-col]` row under the pointer.
                    None => match self.geometry().hit(to, true) {
                        Hit::Node(t, Part::Row(r) | Part::Handle(r, _)) => Some((t, r)),
                        _ => None,
                    },
                };
                self.finish_connect((table, column, side), target, window, cx);
            }
            None => {}
        }
        cx.notify();
    }

    // ---- elements ------------------------------------------------------------------------

    /// The ⋮ `DropdownMenuTrigger` over a card (the icon itself is painted by the canvas).
    fn node_menu(&self, i: usize, geometry: &Frame, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &self.tables[i];
        let b = canvas::menu_button(self.positions[i]);
        let z = self.view.zoom;
        let s = self.view.to_screen(b.origin);
        let (w, h) = self.size();
        if s.x > w || s.y > h || s.x + 16. * z < 0. || s.y + 16. * z < 0. {
            return None;
        }
        // Only reachable when not covered by another card.
        if geometry.hit(point(b.origin.x + 8., b.origin.y + 8.), false) != Hit::Node(i, Part::Menu) {
            return None;
        }
        let name = t.name.clone();
        let this = cx.entity();
        let editable = self.editable;
        let sql = build_table_sql(t, &self.schema, &self.db_type);
        let schema = self.schema.clone();
        let menu = DropdownMenu::new(SharedString::from(format!("erd-menu-{name}")))
            .align(Align::End)
            .trigger(div().size(px(16. * z)))
            .menu(move |m, _, cx| {
                let destructive = cx.tokens().destructive;
                let (n, sql, schema, this) = (name.clone(), sql.clone(), schema.clone(), this.clone());
                let m = m.w(160.);
                let focus = {
                    let this = this.clone();
                    move |_: &mut Window, cx: &mut App| {
                        this.update(cx, |v, cx| {
                            v.pending_fit = Some((Some(i), 0.5, 800.));
                            cx.notify();
                        })
                    }
                };
                if editable {
                    let (a, b) = (n.clone(), n.clone());
                    let (t1, t2) = (this.clone(), this.clone());
                    m.item(MenuItem::new("Edit table").icon(IconName::PencilLine).icon_size(12.).on_select(move |_, cx| t1.update(cx, |_, cx| cx.emit(DiagramEvent::EditTable(a.clone())))))
                        .item(MenuItem::new("Copy SQL").icon(IconName::Copy).icon_size(12.).on_select(move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(sql.clone()));
                            Toast::success("Table SQL copied").show(cx);
                        }))
                        .item(MenuItem::new("Focus in diagram").icon(IconName::GitFork).icon_size(12.).on_select(focus))
                        .item(MenuItem::new("Delete table").leading(svg().path("ui/erd-trash-2.svg").size(px(12.)).text_color(destructive)).destructive().on_select(move |_, cx| t2.update(cx, |_, cx| cx.emit(DiagramEvent::DeleteTable(b.clone())))))
                } else {
                    let (a, c) = (n.clone(), n.clone());
                    m.item(MenuItem::new("Copy name").icon(IconName::Copy).icon_size(12.).on_select(move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(a.clone()));
                        Toast::success("Table name copied").show(cx);
                    }))
                    .item(MenuItem::new("Copy SQL").icon(IconName::PencilLine).icon_size(12.).on_select(move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(sql.clone()));
                        Toast::success("Table SQL copied").show(cx);
                    }))
                    .item(MenuItem::new("Table editor").icon(IconName::Rows3).icon_size(12.).on_select(move |_, cx| common::open_table(&schema, &c, cx)))
                    .item(MenuItem::new("Focus in schema").icon(IconName::GitFork).icon_size(12.).on_select(focus))
                }
            });
        Some(div().absolute().left(px(s.x)).top(px(s.y)).child(menu).into_any_element())
    }

    fn controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        // @xyflow/react style.css control variables (colorMode light / dark).
        let (bg, hover_bg, border, fg): (gpui::Hsla, gpui::Hsla, gpui::Hsla, gpui::Hsla) = if t.dark {
            (gpui::rgb(0x2b2b2b).into(), gpui::rgb(0x3e3e3e).into(), gpui::rgb(0x5b5b5b).into(), gpui::rgb(0xf8f8f8).into())
        } else {
            (gpui::rgb(0xfefefe).into(), gpui::rgb(0xf4f4f4).into(), gpui::rgb(0xeeeeee).into(), t.foreground)
        };
        let z = self.view.zoom;
        let btn = |id: &'static str, icon: &'static str, w: f32, h: f32, last: bool, disabled: bool| {
            div()
                .id(id)
                .size(px(26.))
                .p(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .when(!last, |d| d.border_b_1().border_color(border))
                .when(!disabled, |d| d.hover(move |s| s.bg(hover_bg)).cursor_pointer())
                .child(svg().path(icon).w(px(w)).h(px(h)).text_color(if disabled { with_alpha(fg, 0.4) } else { fg }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        div()
            .absolute()
            .top(px(15.))
            .left(px(15.))
            .flex()
            .flex_col()
            .bg(t.card)
            .shadow(vec![gpui::BoxShadow { color: gpui::hsla(0., 0., 0., 0.08), offset: point(px(0.), px(0.)), blur_radius: px(2.), spread_radius: px(1.), inset: false }])
            .child(btn("erd-zin", "ui/erd-ctl-plus.svg", 12., 12., false, z >= MAX_ZOOM).on_click(cx.listener(|v, _, _, cx| {
                v.zoom_center(1.2);
                cx.notify();
            })))
            .child(btn("erd-zout", "ui/erd-ctl-minus.svg", 12., 1.875, false, z <= MIN_ZOOM).on_click(cx.listener(|v, _, _, cx| {
                v.zoom_center(1. / 1.2);
                cx.notify();
            })))
            .child(btn("erd-fit", "ui/erd-ctl-fit.svg", 12., 11.25, true, false).on_click(cx.listener(|v, _, _, cx| {
                if let Some(to) = v.fit_viewport(None, 0.1) {
                    v.animate_to(to, 0.);
                }
                cx.notify();
            })))
            .into_any_element()
    }

    fn legend(&self, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let item = |icon: &'static str, text: &'static str| {
            div()
                .flex()
                .items_center()
                .tw_text_xs()
                .font_family(MONO)
                .gap_1()
                .text_color(t.muted_foreground)
                .child(svg().path(icon).size(px(15.)).flex_shrink_0().text_color(t.muted_foreground))
                .child(text)
        };
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .border_t_1()
            .border_color(t.border)
            .flex()
            .justify_center()
            .px_1()
            .py_2()
            .bg(t.card)
            .shadow(rexa_ui::popup::shadow_md())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(item("ui/erd-key-15.svg", "Primary key"))
                    .child(item("ui/erd-hash-15.svg", "Identity"))
                    .child(item("ui/erd-fingerprint-15.svg", "Unique"))
                    .child(item("ui/erd-diamond-15.svg", "Nullable"))
                    .child(item("ui/erd-diamond-fill-15.svg", "Non-Nullable")),
            )
            .into_any_element()
    }

    fn panel(&self, extras: Option<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        // `variant="outline" size="sm" className="h-8 … text-xs gap-2 shadow-sm"`, `w-3 h-3` icons.
        let tool = |id: &'static str, icon: IconName, label: SharedString| Button::new(id).outline().size(ButtonSize::Default).child(Icon::new(icon).size_3()).child(div().tw_text_xs().child(label));
        let editable = self.editable;
        let mut row = div().flex().items_center().gap_2();
        if editable {
            row = row.child(tool("erd-add", IconName::PencilLine, "Add table".into()).on_click(cx.listener(|_, _, _, cx| cx.emit(DiagramEvent::AddTable))));
        }
        if !editable && !self.schemas.is_empty() {
            let schemas = self.schemas.clone();
            let cur = self.schema.clone();
            let this = cx.entity();
            row = row.child(
                DropdownMenu::new("erd-schema")
                    .align(Align::End)
                    .trigger(
                        Button::new("erd-schema-t")
                            .outline()
                            .size(ButtonSize::Default)
                            .child(div().min_w(px(120. - 26.)).flex().items_center().justify_between().gap_2().tw_text_xs().child(div().truncate().child(cur.clone())).child(Icon::new(IconName::EllipsisVertical).size_3().opacity(0.5))),
                    )
                    .menu(move |mut m, _, cx| {
                        let tk = cx.tokens().clone();
                        m = m.w(192.).max_h(320.);
                        for s in &schemas {
                            let (this, s2) = (this.clone(), s.clone());
                            let on = *s == cur;
                            m = m.item(MenuItem::new(s.clone()).leading(div().size(px(6.)).rounded(px(10.)).bg(if on { tk.primary } else { gpui::transparent_black() })).on_select(move |_, cx| {
                                let s = s2.clone();
                                this.update(cx, |v, cx| v.set_schema(s, cx));
                            }));
                        }
                        m
                    }),
            );
        }
        row = row.child(
            tool("erd-copy", if self.copied { IconName::Check } else { IconName::Copy }, if editable { "Export SQL".into() } else { "Copy SQL".into() })
                .on_click(cx.listener(|v, _, _, cx| v.copy_sql(cx))),
        );
        if editable {
            row = row.child(tool("erd-save", IconName::Check, "Save".into()).on_click(cx.listener(|_, _, _, cx| cx.emit(DiagramEvent::Save))));
        }
        let this = cx.entity();
        let downloading = self.downloading;
        row = row.child(
            DropdownMenu::new("erd-download")
                .align(Align::End)
                .trigger(
                    Button::new("erd-dl")
                        .outline()
                        .size(ButtonSize::Default)
                        .disabled(downloading)
                        .child(if downloading { Spinner::new(12.).into_any_element() } else { Icon::new(IconName::Download).size_3().into_any_element() })
                        .child(div().tw_text_xs().child(if downloading { "Exporting..." } else { "Download" })),
                )
                .menu(move |m, _, _| {
                    let (a, b) = (this.clone(), this.clone());
                    m.w(160.)
                        .item(MenuItem::new("Download as PNG").on_select(move |_, cx| a.update(cx, |v, cx| v.download("png", cx))))
                        .item(MenuItem::new("Download as SVG").on_select(move |_, cx| b.update(cx, |v, cx| v.download("svg", cx))))
                }),
        );
        let mode = self.layout_mode;
        let seg = |id: &'static str, label: &'static str, on: bool| {
            Button::new(id).variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost }).size(ButtonSize::Sm).child(div().font_weight(FontWeight::MEDIUM).text_color(if on { t.foreground } else { t.muted_foreground }).child(label))
        };
        row = row.child(
            div()
                .flex()
                .items_center()
                .bg(t.background)
                .border_1()
                .border_color(t.border)
                .tw_rounded_lg()
                .p(px(2.))
                .shadow(rexa_ui::popup::shadow_sm())
                .child(seg("erd-auto", "Auto", mode == LayoutMode::Auto).on_click(cx.listener(|v, _, _, cx| v.apply_auto_layout(cx))))
                .child(seg("erd-grid", "Grid", mode == LayoutMode::Grid).on_click(cx.listener(|v, _, _, cx| v.apply_grid_layout(cx)))),
        );
        if !editable {
            row = row.child(tool("erd-refresh", IconName::RefreshCw, "Refresh".into()).on_click(cx.listener(|v, _, _, cx| v.load(cx))));
        }
        row = row.children(extras);
        div().absolute().top(px(15.)).right(px(15.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(row).into_any_element()
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let mongo = self.db_type == "mongodb";
        let editable = self.editable;
        let title = if editable { "Start your ERD" } else if mongo { "No Collections Found" } else { "No Tables Found" };
        let body: AnyElement = if editable {
            div().child("Add tables visually, define columns and relationships, then export SQL when you are ready.").into_any_element()
        } else {
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .child(if mongo { "There are no collections in the\u{a0}" } else { "There are no tables in the\u{a0}" })
                .child(div().bg(t.muted).px_1().rounded(px(4.)).font_family(MONO).child(self.schema.clone()))
                .child(if mongo { "\u{a0}database to visualize." } else { "\u{a0}schema to visualize." })
                .into_any_element()
        };
        let button = if editable {
            Button::new("erd-empty-add").outline().icon(IconName::PencilLine).label("Add table").on_click(cx.listener(|_, _, _, cx| cx.emit(DiagramEvent::AddTable)))
        } else {
            Button::new("erd-refresh-empty").outline().icon(IconName::RefreshCw).label("Refresh Schema").on_click(cx.listener(|v, _, _, cx| v.load(cx)))
        };
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .child(
                // radial-gradient(circle, currentColor 1px, transparent 1px) 24px 24px, opacity 0.03
                gpui::canvas(
                    |_, _, _| {},
                    move |b, _, window, cx| {
                        let c = with_alpha(cx.tokens().foreground, 0.03);
                        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                        let mut y = 12.;
                        while y < h {
                            let mut x = 12.;
                            while x < w {
                                window.paint_quad(gpui::fill(Bounds::new(point(b.origin.x + px(x - 1.), b.origin.y + px(y - 1.)), gpui::size(px(2.), px(2.))), c).corner_radii(px(1.)));
                                x += 24.;
                            }
                            y += 24.;
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .max_w(px(448.))
                    .px_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .child(div().size_16().mb_6().rounded(px(16.)).bg(with_alpha(t.primary, 0.1)).border_1().border_color(with_alpha(t.primary, 0.2)).flex().items_center().justify_center().child(Icon::new(IconName::GitFork).size_8().text_color(t.primary)))
                    .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().mt_4().tw_text_sm().text_color(t.muted_foreground).child(body))
                    .child(div().mt_4().pt_4().child(button)),
            )
            .child(common::width_tracker(self.bounds.clone()))
            .into_any_element()
    }

    /// The diagram body; `extras` is `toolbarExtras`.
    pub fn render_with(&mut self, extras: Option<AnyElement>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        // fitView once the canvas has a size: React Flow's `fitView` prop first
        // (padding 0.1, instant), then the animated fit.
        if let Some((only, padding, duration)) = self.pending_fit {
            if self.size().0 > 0. && !self.tables.is_empty() {
                self.pending_fit = None;
                if !self.has_view {
                    if let Some(v) = self.fit_viewport(None, 0.1) {
                        self.view = v;
                    }
                }
                if let Some(to) = self.fit_viewport(only, padding) {
                    self.animate_to(to, duration);
                }
            } else {
                window.request_animation_frame();
            }
        }
        if let Some(a) = &self.anim {
            let p = (a.start.elapsed().as_secs_f32() * 1000. / a.duration).min(1.);
            let e = ease_cubic_in_out(p);
            let lerp = |x: f32, y: f32| x + (y - x) * e;
            self.view = Viewport { x: lerp(a.from.x, a.to.x), y: lerp(a.from.y, a.to.y), zoom: lerp(a.from.zoom, a.to.zoom) };
            if p >= 1. {
                self.anim = None;
            } else {
                window.request_animation_frame();
            }
        }

        if self.loading && self.tables.is_empty() {
            return div().size_full().relative().flex().items_center().justify_center().bg(t.studio_bg).child(Spinner::new(20.)).child(common::width_tracker(self.bounds.clone())).into_any_element();
        }
        if self.tables.is_empty() {
            return self.empty_state(cx);
        }

        let frame = self.frame(cx);
        let geometry = self.geometry();
        let menus: Vec<AnyElement> = self.paint_order().into_iter().filter_map(|i| self.node_menu(i, &geometry, cx)).collect();
        div()
            .id("erd-root")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .child(common::width_tracker(self.bounds.clone()))
            .child(canvas::element(frame))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .on_scroll(cx.listener(|v, e: &gpui::ScrollEvent, _, cx| {
                // d3-zoom wheelDelta: -deltaY · 0.002 (pixels); WebKit's deltaY is
                // the negated AppKit scrollingDeltaY, 40px per wheel line.
                let dy = match e.delta {
                    gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
                    gpui::ScrollDelta::Lines(l) => l.y * 40.,
                };
                if dy != 0. {
                    let at = v.local(e.position);
                    v.zoom_at(2f32.powf(dy * 0.002), at);
                    cx.notify();
                }
            }))
            .on_pinch(cx.listener(|v, e: &gpui::PinchEvent, _, cx| {
                let at = v.local(e.position);
                v.zoom_at(1. + e.delta, at);
                cx.notify();
            }))
            .children(menus)
            .child(self.controls(cx))
            .child(self.legend(cx))
            .child(self.panel(extras, cx))
            .map(|d| {
                let open = self.session.is_some() && self.fk_sheet.is_some();
                rexa_ui::sheet_dock::sync(cx, open, 448., |this, _, cx| crate::fk_sheet::render(this, cx));
                d
            })
            .into_any_element()
    }
}

fn ease_cubic_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4. * t * t * t
    } else {
        1. - (-2. * t + 2.).powi(3) / 2.
    }
}

impl Render for SchemaDiagram {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_with(None, window, cx)
    }
}

pub fn build(spec: &TabSpec, schema: Option<String>, session: Arc<Session>, cx: &mut App) -> gpui::AnyView {
    let spec = spec.clone();
    let e: Entity<SchemaDiagram> = cx.new(|cx| SchemaDiagram::new_live(spec, session, schema, cx));
    e.into()
}

// ---- export (Download as PNG / SVG: the current viewport, like html-to-image) -----------

fn hex(c: gpui::Hsla) -> String {
    let r: gpui::Rgba = c.into();
    format!("#{:02x}{:02x}{:02x}", (r.r * 255.).round() as u8, (r.g * 255.).round() as u8, (r.b * 255.).round() as u8)
}

fn svg_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn export_svg(f: &Frame, w: f32, h: f32, bg: gpui::Hsla) -> String {
    let c = &f.colors;
    let v = f.view;
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\"><rect width=\"100%\" height=\"100%\" fill=\"{}\"/><g transform=\"translate({:.2} {:.2}) scale({:.4})\" font-family=\"Inter, -apple-system, sans-serif\">",
        hex(bg),
        v.x,
        v.y,
        v.zoom
    );
    for e in f.edges.iter() {
        let (pts, _) = f.edge_points(e);
        let d = pts.iter().enumerate().map(|(i, p)| format!("{}{:.2} {:.2}", if i == 0 { "M" } else { "L" }, p.x, p.y)).collect::<Vec<_>>().join(" ");
        out.push_str(&format!("<path d=\"{d}\" fill=\"none\" stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"1.5\"/>", hex(c.edge), c.edge.a));
    }
    for &i in f.order.iter() {
        let t = &f.tables[i];
        let (x, y) = f.positions[i];
        let nh = canvas::node_height(t.columns.len());
        out.push_str(&format!("<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{NODE_WIDTH}\" height=\"{nh:.2}\" rx=\"4\" fill=\"{}\" stroke=\"{}\" stroke-width=\"0.5\"/>", hex(c.card), hex(c.border)));
        out.push_str(&format!("<path d=\"M{:.2} {:.2} h{} v21 h-{} Z\" fill=\"{}\"/>", x + 0.5, y + 0.5, NODE_WIDTH - 1., NODE_WIDTH - 1., hex(c.muted)));
        out.push_str(&format!("<text x=\"{:.2}\" y=\"{:.2}\" fill=\"{}\" fill-opacity=\"0.9\" font-size=\"8.8\" dominant-baseline=\"middle\">{}</text>", x + 24.5, y + 11., hex(c.foreground), svg_escape(&t.name)));
        for (ci, col) in t.columns.iter().enumerate() {
            let top = y + canvas::row_top(ci);
            out.push_str(&format!("<rect x=\"{:.2}\" y=\"{top:.2}\" width=\"{}\" height=\"0.5\" fill=\"{}\" fill-opacity=\"0.6\"/>", x + 0.5, NODE_WIDTH - 1., hex(c.border)));
            out.push_str(&format!("<text x=\"{:.2}\" y=\"{:.2}\" fill=\"{}\" fill-opacity=\"0.8\" font-size=\"8\" dominant-baseline=\"middle\">{}</text>", x + 28.5, top + 10.5, hex(c.foreground), svg_escape(&col.name)));
            out.push_str(&format!("<text x=\"{:.2}\" y=\"{:.2}\" fill=\"{}\" fill-opacity=\"0.6\" font-size=\"6.4\" font-family=\"Menlo, monospace\" text-anchor=\"end\" dominant-baseline=\"middle\">{}</text>", x + NODE_WIDTH - 8.5, top + 10.5, hex(c.muted_foreground), svg_escape(&col.r#type)));
        }
    }
    out.push_str("</g></svg>");
    out
}

fn diagram_png(svg: &str) -> anyhow::Result<Vec<u8>> {
    let mut options = resvg::usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = resvg::usvg::Tree::from_str(svg, &options)?;
    let size = tree.size();
    let (w, h) = (size.width().ceil().max(1.), size.height().ceil().max(1.));
    // pixelRatio: 2
    let (width, height) = ((w * 2.).ceil() as u32, (h * 2.).ceil() as u32);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).ok_or_else(|| anyhow::anyhow!("Failed to export current view"))?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(2., 2.), &mut pixmap.as_mut());
    Ok(pixmap.encode_png()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sql_orders_referenced_first() {
        let col = |n: &str, r: Option<&str>| DiagramColumn { name: n.into(), r#type: "integer".into(), is_primary: n == "id", is_nullable: false, references: r.map(|t| ("public".into(), t.into(), "id".into())) };
        let tables = vec![
            DiagramTable { schema: "public".into(), name: "orders".into(), columns: vec![col("id", None), col("user_id", Some("users"))] },
            DiagramTable { schema: "public".into(), name: "users".into(), columns: vec![col("id", None)] },
        ];
        let sql = build_schema_sql(&tables, "public", "postgres");
        assert!(sql.find("\"users\" (").unwrap() < sql.find("\"orders\" (").unwrap());
        assert!(sql.contains("REFERENCES \"public\".\"users\" (\"id\")"));
        assert!(sql.contains("PRIMARY KEY (\"id\")"));
    }

    #[test]
    fn locale_compare_like_icu() {
        let mut v = vec!["b", "A", "a_b", "a", "B", "a1"];
        v.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(v, vec!["a", "A", "a_b", "a1", "b", "B"]);
    }
}
