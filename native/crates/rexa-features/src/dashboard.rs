//! Port of components/studio/dashboard-view.tsx and dashboard-header.tsx
//! (+ the dashboard actions in hooks/use-studio.ts and lib/studio/dashboard-utils.ts).
//!
//! Dashboards live in `dashboard_state.dashboards_json` (per connection), exactly
//! as the old app stores them: a free-form canvas of widgets with pixel
//! `x/y/width/height` snapped to a 40px grid. The canvas supports drawing a new
//! widget with the mouse, moving (top 12px strip) and resizing (bottom-right
//! corner), a right-click Edit/Remove menu, Lock and Refresh, and the contained
//! "Set Widget" sheet. Charts are painted by `crate::charts` with recharts' rules.

use crate::charts::{self, Cartesian, CursorKind, Curve, Domain, Hover, Marks, Pattern, Series, Ticks, TipStyle, TipTokens};
use gpui::{
    canvas, div, img, prelude::*, px, AnyElement, AnyView, App, AppContext, Bounds, Context, Entity, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Subscription, Task, Window,
};
use gpui_component::input::{Enter, InputEvent, InputState, TextareaState};
use rexa_ai::chat_dashboard::chart_columns;
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_drivers::{QueryResult, DEFAULT_ROW_LIMIT};
use rexa_ui::{
    tw, with_alpha, ActiveTokens, Button, ButtonSize, ContextMenu, IconName, MenuItem, Popover, Select, SelectOption, Switch, TextArea,
    TextInput, Tw,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc, time::Duration};

const GRID: f32 = 40.;
const MIN_SIZE: f32 = GRID * 4.;
const GUTTER: f32 = 8.;
/// `METRIC_TINT_TEXT_COLOR` and the chart title color the original hard-codes.
const METRIC_TINT_TEXT: &str = "#e6c4a1";
const CHART_TITLE: &str = "#8b95a7";

pub const WIDGET_TYPE_OPTIONS: &[(&str, &str)] = &[
    ("area-chart", "Area Chart"),
    ("p-chart-13", "Area Chart (Gradient)"),
    ("p-chart-14", "Area Chart (Stacked)"),
    ("p-chart-15", "Area Chart (Step Dotted)"),
    ("p-chart-17", "Line + Area (Forecast)"),
    ("p-chart-18", "Area Chart (Crosshatch)"),
    ("bar-chart", "Bar Chart"),
    ("p-chart-1", "Bar Chart (Grid)"),
    ("p-chart-2", "Bar Chart (Grouped)"),
    ("p-chart-3", "Bar Chart (Striped)"),
    ("p-chart-4", "Bar Chart (Dotted)"),
    ("p-chart-12", "Bar Chart (Horizontal)"),
    ("p-chart-19", "Bar Chart (Metric)"),
    ("p-chart-21", "Bar Chart (Stacked Multi)"),
    ("p-chart-20", "Dot Matrix"),
    ("pie-chart", "Pie Chart"),
    ("table", "Table"),
    ("metric", "Metric"),
    ("sparkline", "Sparkline"),
    ("map", "Map"),
    ("progress", "Progress"),
    ("text", "Text"),
    ("image", "Image"),
    ("gif", "GIF"),
];

const CONDITION_OPERATORS: &[(&str, &str)] = &[
    ("equals", "equals"),
    ("not_equals", "not equals"),
    ("gt", "greater than"),
    ("gte", "greater than or equals"),
    ("lt", "less than"),
    ("lte", "less than or equals"),
    ("is_null", "is null"),
    ("is_not_null", "is not null"),
];

const TINT_COLORS: &[&str] = &[
    "#ef4444", "#f97316", "#f59e0b", "#eab308", "#22c55e", "#14b8a6", "#06b6d4", "#3b82f6", "#6366f1", "#8b5cf6", "#a855f7", "#ec4899", "#f43f5e",
];
pub const CHART_COLORS: &[&str] = &["#3b82f6", "#14b8a6", "#f59e0b", "#a855f7", "#ef4444", "#06b6d4", "#84cc16"];

// ---- persistence ------------------------------------------------------------------

fn open_db() -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(rexa_store::Store::database_path(), OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS dashboard_state (connection_id INTEGER PRIMARY KEY, dashboards_json TEXT NOT NULL DEFAULT '[]', folders_json TEXT NOT NULL DEFAULT '[]', updated_at INTEGER NOT NULL DEFAULT 0);")?;
    Ok(db)
}
fn timestamp() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
pub fn load_dashboards(connection_id: i64) -> Vec<Value> {
    let Ok(db) = open_db() else { return vec![] };
    let raw: Option<String> = db.query_row("SELECT dashboards_json FROM dashboard_state WHERE connection_id=?1", [connection_id], |r| r.get(0)).optional().ok().flatten();
    let mut dashboards: Vec<Value> = raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    for d in &mut dashboards {
        if let Some(widgets) = d.get_mut("widgets") {
            normalize_widgets(widgets);
        }
    }
    dashboards
}

/// `normalizeWidgets` (lib/studio/dashboard-utils.ts), applied in place so extra
/// fields survive. Also migrates widgets written by the previous native editor:
/// `widgetType: "query"` with grid-unit `width: 8, height: 6` at `0,0` — no current
/// type renders "query", and those sizes would be clamped to tiny overlapping
/// boxes. They become query-backed Table widgets laid out like position-less widgets.
pub fn normalize_widgets(widgets: &mut Value) {
    let Some(list) = widgets.as_array_mut() else {
        *widgets = Value::Array(Vec::new());
        return;
    };
    // Agent dashboards saved before `create_dashboard` positioned its widgets.
    let unplaced = |w: &Value| w.get("widgetType").is_some_and(|k| k != "query") && ["x", "y", "width", "height"].iter().all(|k| w.get(k).is_none());
    if list.iter().all(unplaced) {
        rexa_ai::chat_dashboard::layout(list);
    }
    for (index, w) in list.iter_mut().enumerate() {
        let Some(o) = w.as_object_mut() else { continue };
        if o.get("widgetType").and_then(Value::as_str) == Some("query") {
            o.insert("widgetType".into(), json!("table"));
            for k in ["x", "y", "width", "height"] {
                o.remove(k);
            }
        }
        let text = |o: &serde_json::Map<String, Value>, k: &str| o.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
        if text(o, "widgetType").is_none() {
            let kind = if text(o, "tableName").is_some() { "table" } else { "empty" };
            o.insert("widgetType".into(), json!(kind));
        }
        if text(o, "title").is_none() {
            o.insert("title".into(), json!(format!("Widget {}", index + 1)));
        }
        for k in ["query", "content"] {
            if !o.get(k).is_some_and(Value::is_string) {
                o.insert(k.into(), json!(""));
            }
        }
        if !o.get("conditions").is_some_and(Value::is_array) {
            o.insert("conditions".into(), json!([]));
        }
        let num = |o: &serde_json::Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64).map(|v| v as f32);
        let x = snap_pos(num(o, "x").unwrap_or(40. + (index % 2) as f32 * 440.));
        let y = snap_pos(num(o, "y").unwrap_or(40. + (index / 2) as f32 * 280.));
        let width = snap_size(num(o, "width").unwrap_or(400.));
        let height = snap_size(num(o, "height").unwrap_or(240.));
        o.insert("x".into(), json!(x));
        o.insert("y".into(), json!(y));
        o.insert("width".into(), json!(width));
        o.insert("height".into(), json!(height));
    }
}
fn persist(connection_id: i64, dashboards: &[Value]) -> rusqlite::Result<()> {
    open_db()?.execute(
        "INSERT INTO dashboard_state(connection_id,dashboards_json,folders_json,updated_at) VALUES(?1,?2,'[]',?3) ON CONFLICT(connection_id) DO UPDATE SET dashboards_json=excluded.dashboards_json,updated_at=excluded.updated_at",
        (connection_id, serde_json::to_string(dashboards).unwrap_or_else(|_| "[]".into()), timestamp()),
    )?;
    Ok(())
}

thread_local!(static COUNTER: Cell<u64> = const { Cell::new(0) });

/// `Math.random().toString(36).slice(2, 10)`.
pub fn random_id() -> String {
    let count = COUNTER.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut n = nanos.wrapping_mul(6364136223846793005) ^ count.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((std::process::id() as u64) << 17);
    let mut s = String::new();
    for _ in 0..8 {
        s.push(std::char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
        n ^= n.wrapping_mul(2862933555777941757).rotate_left(17);
    }
    s
}

fn snap(v: f32) -> f32 {
    (v / GRID).round() * GRID
}
fn snap_pos(v: f32) -> f32 {
    snap(v).max(0.)
}
fn snap_size(v: f32) -> f32 {
    snap(v).max(MIN_SIZE)
}

// ---- widget model -----------------------------------------------------------------

pub fn s<'a>(w: &'a Value, k: &str) -> &'a str {
    w.get(k).and_then(Value::as_str).unwrap_or("")
}
fn n(w: &Value, k: &str) -> f32 {
    w.get(k).and_then(Value::as_f64).unwrap_or(0.) as f32
}
fn content_json(w: &Value) -> Option<serde_json::Map<String, Value>> {
    serde_json::from_str::<Value>(s(w, "content")).ok().and_then(|v| v.as_object().cloned())
}
/// `parseTintColor`: explicit null → no tint, missing/blank → default.
pub fn tint(w: &Value, default: Option<&str>) -> Option<String> {
    match content_json(w) {
        None => default.map(str::to_string),
        Some(o) => match o.get("tintColor") {
            Some(Value::Null) => None,
            Some(Value::String(c)) if !c.trim().is_empty() => Some(c.clone()),
            _ => default.map(str::to_string),
        },
    }
}
fn opt_bool(w: &Value, k: &str, default: bool) -> bool {
    content_json(w).and_then(|o| o.get(k).and_then(Value::as_bool)).unwrap_or(default)
}
fn opt_str(w: &Value, k: &str) -> String {
    content_json(w).and_then(|o| o.get(k).and_then(Value::as_str).map(str::to_string)).unwrap_or_default()
}

fn is_bar_pattern(t: &str) -> bool {
    matches!(t, "p-chart-1" | "p-chart-2" | "p-chart-3" | "p-chart-4" | "p-chart-12")
}
fn is_area_pattern(t: &str) -> bool {
    matches!(t, "p-chart-13" | "p-chart-14" | "p-chart-15" | "p-chart-17" | "p-chart-18")
}
fn is_bar_like(t: &str) -> bool {
    t == "bar-chart" || is_bar_pattern(t) || matches!(t, "p-chart-19" | "p-chart-20" | "p-chart-21")
}
fn is_area_like(t: &str) -> bool {
    t == "area-chart" || is_area_pattern(t)
}
pub fn is_query_type(t: &str) -> bool {
    t == "metric" || is_bar_like(t) || is_area_like(t) || matches!(t, "pie-chart" | "sparkline" | "map" | "progress")
}
fn supports_conditions(t: &str) -> bool {
    is_query_type(t) || t == "image" || t == "gif"
}

/// `lintSqlQuery`.
pub fn lint_sql(q: &str) -> Option<&'static str> {
    let t = q.trim();
    if t.is_empty() {
        return Some("Query cannot be empty.");
    }
    let lower = t.to_ascii_lowercase();
    let b = lower.as_bytes();
    let has_select = lower.match_indices("select").any(|(i, _)| {
        let pre = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        let post = b.get(i + 6).is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_'));
        pre && post
    });
    if !has_select {
        return Some("Query must include a SELECT statement.");
    }
    let (mut depth, mut sq, mut dq) = (0i32, false, false);
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if !dq && c == '\'' {
            if sq && chars.get(i + 1) == Some(&'\'') {
                i += 2;
                continue;
            }
            sq = !sq;
        } else if !sq && c == '"' {
            dq = !dq;
        } else if !sq && !dq {
            if c == '(' {
                depth += 1;
            }
            if c == ')' {
                depth -= 1;
                if depth < 0 {
                    return Some("Unbalanced parentheses in SQL query.");
                }
            }
        }
        i += 1;
    }
    if sq {
        return Some("Unclosed single quote in SQL query.");
    }
    if dq {
        return Some("Unclosed double quote in SQL query.");
    }
    if depth != 0 {
        return Some("Unbalanced parentheses in SQL query.");
    }
    None
}

/// Run a widget query the way `runQuery` does, inside the engine's read-only
/// context. Drivers without an enforced read-only mode fail closed: widgets run
/// automatically when a dashboard or note opens, so a saved
/// `SELECT 1; DELETE FROM t` must never reach the writable `execute`.
pub async fn run_widget_query(driver: Arc<dyn rexa_drivers::Driver>, sql: String) -> anyhow::Result<QueryResult> {
    driver.execute_readonly(&sql, DEFAULT_ROW_LIMIT).await
}

pub fn to_num(c: Option<&rexa_drivers::Cell>) -> Option<f64> {
    c.and_then(|c| c.as_str()).and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            t.parse::<f64>().ok().filter(|v| v.is_finite())
        }
    })
}

/// `normalizeChartQueryResult`: label + first value column (see `chart_columns`).
pub fn simple_points(r: &QueryResult, positive_only: bool, limit: usize) -> Vec<(String, f64)> {
    if r.rows.is_empty() || r.columns.is_empty() {
        return vec![];
    }
    let (label, numeric) = chart_columns(r);
    let Some(&num) = numeric.first() else { return vec![] };
    r.rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let v = to_num(row.get(num))?;
            if positive_only && v <= 0. {
                return None;
            }
            Some((point_label(row, label, i), v))
        })
        .take(limit)
        .collect()
}

fn point_label(row: &[rexa_drivers::Cell], label: Option<usize>, index: usize) -> String {
    let Some(label) = label else { return format!("#{}", index + 1) };
    match row.get(label).and_then(|c| c.as_str()) {
        Some(s) if !s.trim().is_empty() => s.to_string(),
        _ => "(empty)".into(),
    }
}

type SeriesData = (Vec<String>, Vec<(String, Vec<f64>)>);

/// `normalizeMultiSeriesChartResult`.
pub fn multi_points(r: &QueryResult, series_limit: usize, limit: usize) -> SeriesData {
    if r.rows.is_empty() || r.columns.is_empty() {
        return (vec![], vec![]);
    }
    let (label, numeric) = chart_columns(r);
    if numeric.is_empty() {
        return (vec![], vec![]);
    }
    let rows: Vec<_> = r.rows.iter().take(limit).collect();
    let labels = rows.iter().enumerate().map(|(i, row)| point_label(row, label, i)).collect();
    let series = numeric.iter().take(series_limit).map(|&c| (r.columns[c].clone(), rows.iter().map(|row| to_num(row.get(c)).unwrap_or(0.)).collect())).collect();
    (labels, series)
}

/// `processMultiSeriesChartData`: multi-series, falling back to one "value" series.
fn chart_series(r: &QueryResult, limit: usize, rows: usize) -> SeriesData {
    let (labels, series) = multi_points(r, limit, rows);
    if !labels.is_empty() && !series.is_empty() {
        return (labels, series);
    }
    let (l, v): (Vec<_>, Vec<_>) = simple_points(r, false, rows).into_iter().unzip();
    if l.is_empty() {
        return (vec![], vec![]);
    }
    (l, vec![("value".into(), v)])
}

/// `formatSeriesLabel`.
fn series_label(k: &str) -> String {
    let mut out = String::new();
    let mut prev_word = false;
    for c in k.chars().map(|c| if c == '_' || c == '-' { ' ' } else { c }) {
        let word = c.is_alphanumeric();
        out.push(if word && !prev_word { c.to_ascii_uppercase() } else { c });
        prev_word = word;
    }
    out
}

fn matches_condition(value: Option<&rexa_drivers::Cell>, cond: &Value) -> bool {
    #[derive(PartialEq)]
    enum V {
        N(f64),
        S(String),
    }
    let parse = |v: Option<&str>| -> Option<V> {
        let v = v?;
        match v.trim().parse::<f64>() {
            Ok(n) if !v.trim().is_empty() => Some(V::N(n)),
            _ => Some(V::S(v.to_string())),
        }
    };
    let a = parse(value.and_then(|c| c.as_str()));
    let b = parse(Some(s(cond, "value")));
    let text = |v: &V| match v {
        V::N(n) => n.to_string(),
        V::S(s) => s.clone(),
    };
    let cmp = |f: fn(std::cmp::Ordering) -> bool| match (&a, &b) {
        (Some(V::N(x)), Some(V::N(y))) => x.partial_cmp(y).is_some_and(f),
        (Some(x), Some(y)) => f(text(x).cmp(&text(y))),
        _ => false,
    };
    match s(cond, "operator") {
        "is_null" => a.is_none(),
        "is_not_null" => a.is_some(),
        "equals" => a == b,
        "not_equals" => a != b,
        "gt" => cmp(|o| o.is_gt()),
        "gte" => cmp(|o| o.is_ge()),
        "lt" => cmp(|o| o.is_lt()),
        "lte" => cmp(|o| o.is_le()),
        _ => false,
    }
}

fn hex_ok(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// `getMetricTintBackground`: 145deg gradient tint−45 → tint−10 (55%) → tint+15.
/// GPUI gradients take two stops; the mid stop lies on the line between them.
fn tint_background(c: &str) -> gpui::Background {
    gpui::linear_gradient(145., gpui::linear_color_stop(charts::adjust_hex(c, -45), 0.), gpui::linear_color_stop(charts::adjust_hex(c, 15), 1.))
}

#[derive(Default)]
pub struct RunState {
    pub result: Option<QueryResult>,
    pub error: Option<String>,
    pub loading: bool,
    pub hover: Hover,
    generation: u64,
}

// ---- widget bodies -----------------------------------------------------------------

fn tip(t: &rexa_ui::Tokens) -> TipTokens {
    TipTokens { background: t.background, border: t.border, foreground: t.foreground, muted: t.muted_foreground }
}

fn running(t: &rexa_ui::Tokens) -> AnyElement {
    div().size_full().flex().items_center().justify_center().tw_text_sm().text_color(t.muted_foreground).child("Running query...").into_any_element()
}

/// `QueryShell`: p-3 with loading / error / no-data states.
fn query_shell(st: Option<&RunState>, no_data: bool, msg: &str, body: impl FnOnce() -> AnyElement, t: &rexa_ui::Tokens) -> AnyElement {
    let inner = match st {
        Some(st) if st.loading => running(t),
        Some(RunState { error: Some(e), .. }) => div().size_full().flex().items_center().justify_center().text_center().tw_text_xs().text_color(t.destructive).child(e.clone()).into_any_element(),
        _ if no_data => div().size_full().flex().items_center().justify_center().text_center().tw_text_xs().text_color(t.muted_foreground).child(msg.to_string()).into_any_element(),
        _ => body(),
    };
    div().size_full().min_h_16().p_3().overflow_hidden().child(inner).into_any_element()
}

fn chart_title(title: &str) -> AnyElement {
    div().flex_shrink_0().tw_text_sm().mb_1().text_color(charts::hex(CHART_TITLE)).child(title.to_string()).into_any_element()
}

/// The `flex-1 relative pl-5 pb-5` chart well with the rotated y label
/// (`-rotate-90 origin-top-left`) and the centered x label.
fn chart_well(chart: AnyElement, x_label: &str, y_label: &str, pad: bool, t: &rexa_ui::Tokens) -> AnyElement {
    let label_color = with_alpha(t.muted_foreground, 0.8);
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .when(pad, |d| d.pl_5().pb_5())
        .when(!pad, |d| d.pb_2())
        .child(div().size_full().child(chart))
        .when(!y_label.is_empty() && pad, |d| d.child(div().absolute().left_0().top_0().bottom_0().w(px(16.)).child(charts::rotated_label(y_label, label_color))))
        .when(!x_label.is_empty(), |d| {
            d.child(div().absolute().bottom_0().left_0().right_0().flex().justify_center().child(div().tw_text_xs().text_color(label_color).child(x_label.to_string())))
        })
        .into_any_element()
}

fn title_or_value(title: &str) -> String {
    if title.is_empty() {
        "Value".into()
    } else {
        title.to_string()
    }
}

/// `buildPatternChartConfig`: first series takes the tint, others `--chart-n`.
fn color_series(series: Vec<(String, Vec<f64>)>, tint_c: Option<&str>, vars: &[Hsla; 5], title: &str) -> Vec<Series> {
    let single = series.len() == 1;
    series
        .into_iter()
        .enumerate()
        .map(|(i, (k, v))| Series {
            label: if single { title_or_value(title) } else { series_label(&k) },
            color: match tint_c {
                Some(c) if i == 0 => charts::hex(c),
                _ => vars[i % 5],
            },
            values: v,
        })
        .collect()
}

/// Render a widget body for its type from a query result (or preview data).
pub fn widget_body(w: &Value, st: Option<&RunState>, embedded_table: Option<AnyView>, t: &rexa_ui::Tokens) -> AnyElement {
    let kind = s(w, "widgetType");
    let title = s(w, "title").to_string();
    let result = st.and_then(|s| s.result.as_ref());
    let hover = st.map(|s| s.hover.clone()).unwrap_or_default();
    let tick = t.muted_foreground;
    let vars = charts::chart_vars(t);
    match kind {
        "table" => {
            if let Some(view) = embedded_table {
                return div().size_full().min_h_0().overflow_hidden().rounded(px(3.)).flex().flex_col().bg(t.studio_bg).child(view).into_any_element();
            }
            table_preview(result, st, t)
        }
        "metric" => metric_body(w, st, t),
        "bar-chart" => {
            let pts = result.map(|r| simple_points(r, false, 50)).unwrap_or_default();
            let (tintc, xl, yl) = (tint(w, Some("#ef4444")), opt_str(w, "xLabel"), opt_str(w, "yLabel"));
            query_shell(
                st,
                pts.is_empty(),
                "No chart data returned.",
                || {
                    let (labels, values): (Vec<_>, Vec<_>) = pts.into_iter().unzip();
                    let min = values.iter().cloned().fold(f64::INFINITY, f64::min);
                    let max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                    let spread = max - min;
                    let domain = if spread <= 0. {
                        Domain::Fixed(0., if max * 1.05 == 0. { 1. } else { max * 1.05 })
                    } else if (spread / if max == 0. { 1. } else { max.abs() }).abs() < 0.2 {
                        Domain::Fixed(min - spread * 0.2, max + spread * 0.2)
                    } else {
                        Domain::Fixed(min.min(0.), max * 1.05)
                    };
                    let color = tintc.as_deref().map(charts::hex).unwrap_or(charts::hex("#2f6fe4"));
                    let marks = Marks::Bars { pattern: Pattern::Solid, radius: 0., stroke: false, stacked: false, top_radius_only: false, gap_pct: 0.1, bar_size: Some(56.) };
                    let mut c = Cartesian::new(labels, vec![Series { label: "value".into(), color, values }], marks, tip(t), charts::hex("#9aa3b4"));
                    c.margin = [6., 4., 8., 4.];
                    c.ticks = Ticks::All;
                    c.tick_size = 11.;
                    c.tick_format = false;
                    c.domain = domain;
                    c.tooltip = TipStyle::Dark;
                    c.cursor = CursorKind::Band(gpui::hsla(215. / 360., 0.2, 0.65, 0.12));
                    div().size_full().min_h(px(144.)).flex().flex_col().child(chart_title(&title)).child(chart_well(charts::cartesian(Rc::new(c), hover).into_any_element(), &xl, &yl, true, t)).into_any_element()
                },
                t,
            )
        }
        k if is_bar_pattern(k) => {
            let multi = matches!(k, "p-chart-2" | "p-chart-12");
            let (labels, series) = result.map(|r| chart_series(r, if multi { 2 } else { 1 }, 50)).unwrap_or_default();
            let (tintc, xl, yl) = (tint(w, Some("#ef4444")), opt_str(w, "xLabel"), opt_str(w, "yLabel"));
            query_shell(
                st,
                labels.is_empty(),
                "No chart data returned.",
                || {
                    let series = color_series(series, tintc.as_deref(), &vars, &title);
                    let horizontal = k == "p-chart-12";
                    let marks = if horizontal {
                        Marks::HBars { radius: 2. }
                    } else {
                        let pattern = match k {
                            "p-chart-3" => Pattern::Stripe,
                            "p-chart-4" => Pattern::Dots,
                            _ => Pattern::Solid,
                        };
                        Marks::Bars { pattern, radius: 4., stroke: true, stacked: false, top_radius_only: false, gap_pct: 0.1, bar_size: None }
                    };
                    let mut c = Cartesian::new(labels, series, marks, tip(t), tick);
                    c.margin = if horizontal { [5., 20., 5., 0.] } else { [10., 6., 8., 4.] };
                    c.grid = matches!(k, "p-chart-1" | "p-chart-2").then_some((with_alpha(t.border, 0.5), false));
                    c.tip_title = Some(title_or_value(&title));
                    let well = chart_well(charts::cartesian(Rc::new(c), hover).into_any_element(), if horizontal { "" } else { &xl }, &yl, !horizontal, t);
                    div().size_full().min_h(px(144.)).flex().flex_col().child(chart_title(&title)).child(well).into_any_element()
                },
                t,
            )
        }
        k if is_area_pattern(k) => {
            let multi = matches!(k, "p-chart-14" | "p-chart-18");
            let (labels, series) = result.map(|r| chart_series(r, if multi { 3 } else { 1 }, 120)).unwrap_or_default();
            let (tintc, xl, yl) = (tint(w, None), opt_str(w, "xLabel"), opt_str(w, "yLabel"));
            query_shell(
                st,
                labels.is_empty(),
                "No chart data returned.",
                || {
                    let series = color_series(series, tintc.as_deref(), &vars, &title);
                    let marks = match k {
                        "p-chart-17" => Marks::Composed { curve: Curve::Natural },
                        "p-chart-15" => Marks::Area { curve: Curve::StepAfter, pattern: Pattern::StepDots, fill_opacity: 1., stroke_w: 2., dashed: false, stacked: false },
                        "p-chart-18" => Marks::Area { curve: Curve::Natural, pattern: Pattern::Cross, fill_opacity: 1., stroke_w: 2., dashed: false, stacked: true },
                        "p-chart-14" => Marks::Area { curve: Curve::Natural, pattern: Pattern::Gradient(0.5 * 0.35, 0.1 * 0.35), fill_opacity: 1., stroke_w: 0.8, dashed: true, stacked: true },
                        _ => Marks::Area { curve: Curve::Natural, pattern: Pattern::Gradient(0.5 * 0.35, 0.1 * 0.35), fill_opacity: 1., stroke_w: 2., dashed: false, stacked: false },
                    };
                    let mut c = Cartesian::new(labels, series, marks, tip(t), tick);
                    c.band = k == "p-chart-17";
                    c.grid = Some((with_alpha(t.border, 0.5), true));
                    c.cursor = CursorKind::Line(t.border);
                    c.tip_title = Some(title_or_value(&title));
                    div().size_full().min_h(px(144.)).flex().flex_col().child(chart_title(&title)).child(chart_well(charts::cartesian(Rc::new(c), hover).into_any_element(), &xl, &yl, true, t)).into_any_element()
                },
                t,
            )
        }
        "area-chart" => {
            let (labels, series) = result.map(|r| multi_points(r, 3, 120)).unwrap_or_default();
            let (tintc, xl, yl) = (tint(w, None), opt_str(w, "xLabel"), opt_str(w, "yLabel"));
            query_shell(
                st,
                labels.is_empty(),
                "No area chart data returned.",
                || {
                    let series = series
                        .into_iter()
                        .enumerate()
                        .map(|(i, (k, v))| Series {
                            label: k,
                            color: match &tintc {
                                Some(c) if i == 0 => charts::hex(c),
                                _ => charts::hex(CHART_COLORS[i % CHART_COLORS.len()]),
                            },
                            values: v,
                        })
                        .collect();
                    let marks = Marks::Area { curve: Curve::Monotone, pattern: Pattern::Gradient(0.32, 0.05), fill_opacity: 1., stroke_w: 2., dashed: false, stacked: false };
                    let mut c = Cartesian::new(labels, series, marks, tip(t), charts::hex("#7f8796"));
                    c.band = false;
                    c.margin = [8., 6., 0., 0.];
                    c.tick_size = 11.;
                    c.ticks = Ticks::PreserveStartEnd(24.);
                    c.domain = Domain::MinMax;
                    c.tooltip = TipStyle::Dark;
                    c.cursor = CursorKind::Line(charts::hex("#cccccc"));
                    div().size_full().min_h_24().flex().flex_col().child(chart_title(&title)).child(chart_well(charts::cartesian(Rc::new(c), hover).into_any_element(), &xl, &yl, true, t)).into_any_element()
                },
                t,
            )
        }
        "p-chart-21" => {
            let (labels, series) = result.map(|r| chart_series(r, 6, 60)).unwrap_or_default();
            query_shell(
                st,
                labels.is_empty(),
                "No chart data returned.",
                || {
                    let keys: Vec<String> = series.iter().map(|s| s.0.clone()).collect();
                    let series: Vec<Series> = series.into_iter().enumerate().map(|(i, (k, v))| Series { label: series_label(&k), color: vars[i % 5], values: v }).collect();
                    let marks = Marks::Bars { pattern: Pattern::Solid, radius: 2., stroke: false, stacked: true, top_radius_only: true, gap_pct: 0.25, bar_size: None };
                    let mut c = Cartesian::new(labels, series, marks, tip(t), charts::hex("#7f8796"));
                    c.margin = [4., 6., 8., 4.];
                    c.tick_size = 11.;
                    c.y_axis = Some(38.);
                    c.grid = Some((gpui::hsla(215. / 360., 0.2, 0.65, 0.1), false));
                    c.cursor = CursorKind::Band(t.muted);
                    div()
                        .size_full()
                        .min_h(px(144.))
                        .flex()
                        .flex_col()
                        .child(chart_title(&title))
                        .when(keys.len() > 1, |d| {
                            d.child(div().flex().flex_wrap().gap_x_3().gap_y_1().mb_2().children(keys.iter().enumerate().map(|(i, k)| {
                                div().flex().items_center().gap_1().tw_text_xs().text_color(charts::hex(CHART_TITLE)).child(div().size(px(10.)).rounded(px(2.)).bg(vars[i % 5])).child(series_label(k))
                            })))
                        })
                        .child(chart_well(charts::cartesian(Rc::new(c), hover).into_any_element(), "", "", true, t))
                        .into_any_element()
                },
                t,
            )
        }
        "p-chart-19" => {
            let pts = result.map(|r| simple_points(r, false, 60)).unwrap_or_default();
            let tintc = tint(w, Some("#ef4444")).unwrap_or_else(|| "#3b82f6".into());
            query_shell(
                st,
                pts.is_empty(),
                "No chart data returned.",
                || {
                    let last = pts.last().map(|p| p.1);
                    let (labels, values): (Vec<_>, Vec<_>) = pts.into_iter().unzip();
                    let min = values.iter().cloned().fold(f64::INFINITY, f64::min);
                    let max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                    let color = charts::hex(&tintc);
                    let marks = Marks::Bars { pattern: Pattern::Solid, radius: 2., stroke: false, stacked: false, top_radius_only: true, gap_pct: 0.2, bar_size: None };
                    let mut c = Cartesian::new(labels, vec![Series { label: "value".into(), color, values }], marks, tip(t), charts::hex("#7f8796"));
                    c.margin = [2., 4., 0., 0.];
                    c.tick_size = 10.;
                    c.ticks = Ticks::PreserveStartEnd(5.);
                    c.tick_format = false;
                    c.domain = Domain::Fixed(min - 1., max + 1.);
                    c.tooltip = TipStyle::Dark;
                    c.cursor = CursorKind::Band(gpui::hsla(215. / 360., 0.2, 0.65, 0.08));
                    div()
                        .size_full()
                        .min_h(px(144.))
                        .flex()
                        .flex_col()
                        .child(chart_title(&title))
                        .child(div().text_size(px(30.)).line_height(px(36.)).font_weight(FontWeight::BOLD).mb_2().text_color(color).child(last.map(charts::format_compact).unwrap_or_else(|| "-".into())))
                        .child(div().flex_1().min_h_0().child(charts::cartesian(Rc::new(c), hover)))
                        .into_any_element()
                },
                t,
            )
        }
        "p-chart-20" => {
            let pts = result.map(|r| simple_points(r, false, 200)).unwrap_or_default();
            let tintc = tint(w, Some("#ef4444")).unwrap_or_else(|| "#3b82f6".into());
            let xl = opt_str(w, "xLabel");
            query_shell(
                st,
                pts.is_empty(),
                "No data returned.",
                || {
                    let color = charts::hex(&tintc);
                    let fg = t.foreground;
                    let vals: Vec<f64> = pts.iter().map(|p| p.1).collect();
                    div()
                        .size_full()
                        .min_h(px(144.))
                        .flex()
                        .flex_col()
                        .child(chart_title(&title))
                        .child(div().flex_1().min_h_0().overflow_hidden().child(canvas(|_, _, _| {}, move |bounds, _, window, _| dot_matrix(window, bounds, &vals, color, fg)).size_full()))
                        .when(!xl.is_empty(), |d| d.child(div().tw_text_xs().text_center().mt_1().text_color(charts::hex("#7f8796")).child(xl.clone())))
                        .into_any_element()
                },
                t,
            )
        }
        "pie-chart" => {
            let pts = result.map(|r| simple_points(r, true, 24)).unwrap_or_default();
            let total: f64 = pts.iter().map(|p| p.1).sum();
            let tintc = tint(w, None);
            query_shell(
                st,
                pts.is_empty() || total <= 0.,
                "No positive numeric chart data returned.",
                || {
                    let palette: Vec<Hsla> = match &tintc {
                        Some(c) => charts::tint_palette(c, pts.len()),
                        None => CHART_COLORS.iter().map(|c| charts::hex(c)).collect(),
                    };
                    let values: Vec<(String, f64, Hsla)> = pts.iter().enumerate().map(|(i, p)| (p.0.clone(), p.1, palette[i % palette.len()])).collect();
                    let legend = values.clone();
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(div().flex_shrink_0().child(chart_title(&title)))
                        .child(
                            // grid-cols-[minmax(160px,240px)_1fr] gap-3 items-center
                            div()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(div().w(gpui::relative(0.4)).min_w(px(160.)).max_w(px(240.)).flex_shrink_0().h(px(144.)).child(charts::pie(Rc::new(values), 36., 62., 2., TipStyle::Plain, tip(t), hover)))
                                .child(div().id("pie-legend").flex_1().min_w_0().max_h_full().overflow_y_scroll().pr_1().flex().flex_col().gap(px(6.)).children(legend.into_iter().map(|(label, v, color)| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .tw_text_xs()
                                        .child(div().size(px(10.)).flex_shrink_0().rounded(px(2.)).bg(color))
                                        .child(div().flex_1().min_w_0().truncate().text_color(t.muted_foreground).child(label))
                                        .child(div().font_family(rexa_ui::MONO).child(format!("{:.1}%", v / total * 100.)))
                                }))),
                        )
                        .into_any_element()
                },
                t,
            )
        }
        "sparkline" => {
            let pts = result.map(|r| simple_points(r, false, 200)).unwrap_or_default();
            let tintc = tint(w, Some("#3b82f6")).unwrap_or_else(|| "#3b82f6".into());
            let show = opt_bool(w, "showIncrease", false);
            query_shell(
                st,
                pts.is_empty(),
                "No sparkline data returned.",
                || {
                    let delta = (pts.len() >= 2 && pts[0].1 != 0.).then(|| (pts[pts.len() - 1].1 - pts[0].1) / pts[0].1.abs() * 100.);
                    let (labels, values): (Vec<_>, Vec<_>) = pts.into_iter().unzip();
                    let marks = Marks::Area { curve: Curve::Linear, pattern: Pattern::Gradient(0.35, 0.05), fill_opacity: 1., stroke_w: 2., dashed: false, stacked: false };
                    let mut c = Cartesian::new(labels, vec![Series { label: "value".into(), color: charts::hex(&tintc), values }], marks, tip(t), tick);
                    c.band = false;
                    c.margin = [4., 4., 0., 0.];
                    c.ticks = Ticks::Hidden;
                    c.domain = Domain::MinMax;
                    c.tooltip = TipStyle::Dark;
                    c.cursor = CursorKind::Line(gpui::hsla(215. / 360., 0.2, 0.65, 0.35));
                    div()
                        .size_full()
                        .min_h_24()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .mb_1()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(div().tw_text_sm().truncate().text_color(charts::hex(CHART_TITLE)).child(title.clone()))
                                .when_some(delta.filter(|_| show), |d, v| d.child(div().tw_text_xs().text_color(rexa_ui::ink("emerald-300")).child(format!("{}{:.1}%", if v >= 0. { "+" } else { "" }, v)))),
                        )
                        .child(div().flex_1().min_h_0().child(charts::cartesian(Rc::new(c), hover)))
                        .into_any_element()
                },
                t,
            )
        }
        "progress" => progress_body(w, st, t),
        "text" => text_body(w, st, t),
        "image" | "gif" => value_body(w, st, Some(s(w, "content").to_string()), t),
        "map" => map_body(w, st, t),
        k if is_query_type(k) => value_body(w, st, None, t),
        k => div()
            .size_full()
            .min_h_16()
            .p_4()
            .flex()
            .items_center()
            .justify_center()
            .tw_text_sm()
            .text_color(t.muted_foreground)
            .child(format!("{} widget preview coming soon", WIDGET_TYPE_OPTIONS.iter().find(|o| o.0 == k).map_or(k, |o| o.1)))
            .into_any_element(),
    }
}

fn dot_matrix(window: &mut Window, bounds: Bounds<Pixels>, vals: &[f64], color: Hsla, fg: Hsla) {
    // <svg viewBox="0 0 cols*14 8*14" preserveAspectRatio="xMinYMid meet">
    let rows = 8usize;
    let cols = vals.len().max(1);
    let (vw, vh) = (cols as f32 * 14., rows as f32 * 14.);
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let scale = (bw / vw).min(bh / vh);
    let oy = f32::from(bounds.origin.y) + (bh - vh * scale) / 2.;
    let ox = f32::from(bounds.origin.x);
    let max = vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let max = if max.is_finite() && max != 0. { max } else { 1. };
    for (ci, v) in vals.iter().enumerate() {
        let filled = ((v / max) * rows as f64).round() as i64;
        for ri in 0..rows {
            let on = ((rows - 1 - ri) as i64) < filled;
            let (cx, cy) = (ox + (ci as f32 * 14. + 7.) * scale, oy + (ri as f32 * 14. + 7.) * scale);
            let r = 4. * scale;
            let c = if on { with_alpha(color, 0.9) } else { with_alpha(fg, 0.12) };
            window.paint_quad(gpui::quad(Bounds::new(gpui::point(px(cx - r), px(cy - r)), gpui::size(px(2. * r), px(2. * r))), px(r), c, px(0.), gpui::transparent_black(), gpui::BorderStyle::Solid));
        }
    }
}

fn metric_body(w: &Value, st: Option<&RunState>, t: &rexa_ui::Tokens) -> AnyElement {
    let result = st.and_then(|s| s.result.as_ref());
    let row = result.and_then(|r| r.rows.first());
    let value = row.and_then(|r| r.first());
    let previous = result.zip(row).and_then(|(r, row)| (1..r.columns.len()).find_map(|c| to_num(row.get(c))));
    let compact = opt_str(w, "valueFormat") == "compact";
    let show_change = content_json(w).is_none() || opt_bool(w, "showChange", true);
    let color_by_change = opt_bool(w, "colorByChange", false);
    let matched = w.get("conditions").and_then(Value::as_array).and_then(|cs| cs.iter().find(|c| matches_condition(value, c)).cloned());
    let cond_color = matched.as_ref().map(|c| s(c, "actionValue").to_string()).filter(|c| hex_ok(c));
    let tintc = cond_color.or_else(|| tint(w, None));
    let current = to_num(value);
    let delta_pct = current.zip(previous).filter(|(_, p)| *p != 0.).map(|(c, p)| (c - p) / p.abs() * 100.);
    let formatted = match current {
        Some(v) if compact => charts::format_compact(v),
        Some(v) => charts::format_number(v),
        None => value.and_then(|c| c.as_str()).map(str::to_string).unwrap_or_else(|| "-".into()),
    };
    let inner = match st {
        Some(st) if st.loading => div().tw_text_sm().text_color(t.muted_foreground).child("Running query...").into_any_element(),
        Some(RunState { error: Some(e), .. }) => div().tw_text_xs().text_color(t.destructive).child(e.clone()).into_any_element(),
        _ => metric_content(s(w, "title"), show_change && delta_pct.is_some(), delta_pct, color_by_change, tintc.as_deref(), &formatted, false, t),
    };
    div()
        .size_full()
        .min_h_16()
        .p_4()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(4.))
        .when_some(tintc, |d, c| d.bg(tint_background(&c)))
        .child(inner)
        .into_any_element()
}

/// `MetricPreviewContent` / the metric widget's body.
#[allow(clippy::too_many_arguments)]
fn metric_content(title: &str, show_change: bool, delta: Option<f64>, color_by_change: bool, tintc: Option<&str>, value: &str, preview: bool, t: &rexa_ui::Tokens) -> AnyElement {
    let tint_text = charts::hex(METRIC_TINT_TEXT);
    let (fg, border, bg) = if color_by_change {
        if delta.unwrap_or(0.) >= 0. {
            (rexa_ui::ink("emerald-300"), with_alpha(rexa_ui::ink("emerald-400"), 0.35), with_alpha(tw("emerald-500"), 0.1))
        } else {
            (rexa_ui::ink("rose-300"), with_alpha(rexa_ui::ink("rose-400"), 0.35), with_alpha(tw("rose-500"), 0.1))
        }
    } else if tintc.is_some() {
        (tint_text, with_alpha(tint_text, 0.72), with_alpha(tint_text, 0.16))
    } else {
        (t.muted_foreground, with_alpha(t.studio_border, 0.8), with_alpha(t.background, 0.4))
    };
    let badge_text = match delta {
        None => "↗ +12.5%".to_string(),
        Some(d) => format!("{} {}{:.1}%", if d >= 0. || preview { "↗" } else { "↘" }, if d >= 0. { "+" } else { "" }, d),
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(if preview { 12. } else { 8. }))
                .child(div().min_w_0().tw_text_xs().truncate().when(tintc.is_some(), |d| d.text_color(tint_text)).child(title.to_string()))
                .when(show_change, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .px(px(if preview { 10. } else { 8. }))
                            .py(px(if preview { 4. } else { 2. }))
                            .tw_text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(badge_text),
                    )
                }),
        )
        .child(div().flex_1().flex().items_center().justify_center().child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).text_center().child(rexa_ui::tight(value.to_string()))))
        .into_any_element()
}

fn condition_action(cond: &Value, t: &rexa_ui::Tokens) -> AnyElement {
    let v = s(cond, "actionValue").to_string();
    match s(cond, "actionType") {
        "image" | "gif" if v.is_empty() => div().tw_text_sm().text_color(t.muted_foreground).child("No media URL configured").into_any_element(),
        "image" | "gif" => img(SharedString::from(v)).max_w_full().max_h_full().rounded(px(3.)).into_any_element(),
        _ => div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(rexa_ui::tight(if v.is_empty() { "-".to_string() } else { v })).into_any_element(),
    }
}

/// `QueryValueWidget` (also image / gif with conditions).
fn value_body(w: &Value, st: Option<&RunState>, media: Option<String>, t: &rexa_ui::Tokens) -> AnyElement {
    let value = st.and_then(|s| s.result.as_ref()).and_then(|r| r.rows.first()).and_then(|r| r.first());
    let matched = w.get("conditions").and_then(Value::as_array).and_then(|cs| cs.iter().find(|c| matches_condition(value, c)).cloned());
    let inner = match st {
        Some(st) if st.loading => div().tw_text_sm().text_color(t.muted_foreground).child("Running query...").into_any_element(),
        Some(RunState { error: Some(e), .. }) => div().tw_text_xs().text_color(t.destructive).child(e.clone()).into_any_element(),
        _ => match (matched, media) {
            (Some(c), _) => condition_action(&c, t),
            (None, Some(url)) if !url.is_empty() => img(SharedString::from(url)).max_w_full().max_h_full().rounded(px(3.)).into_any_element(),
            (None, Some(_)) => div().tw_text_xs().text_color(t.muted_foreground).child("No media URL configured").into_any_element(),
            _ => div().tw_text_sm().text_color(t.muted_foreground).child(value.and_then(|c| c.as_str()).unwrap_or("-").to_string()).into_any_element(),
        },
    };
    div().size_full().min_h_16().p_4().flex().items_center().justify_center().overflow_hidden().child(inner).into_any_element()
}

fn progress_body(w: &Value, st: Option<&RunState>, t: &rexa_ui::Tokens) -> AnyElement {
    let r = st.and_then(|s| s.result.as_ref());
    let nums: Vec<f64> = r.and_then(|r| r.rows.first()).map(|row| row.iter().filter_map(|c| to_num(Some(c))).collect()).unwrap_or_default();
    let value = nums.first().copied();
    let target = nums.get(1).copied();
    let cell = r.and_then(|r| r.rows.first()).and_then(|r| r.first());
    let matched = w.get("conditions").and_then(Value::as_array).and_then(|cs| cs.iter().find(|c| matches_condition(cell, c)).cloned());
    let pct = match (value, target) {
        (Some(v), Some(tg)) if tg > 0. => v / tg * 100.,
        (Some(v), _) => v,
        _ => 0.,
    }
    .clamp(0., 100.);
    let base = div().size_full().min_h_16().p_4().flex().flex_col().justify_center().gap_3().overflow_hidden();
    match (st, matched) {
        (Some(st), _) if st.loading => base.child(div().tw_text_sm().text_color(t.muted_foreground).child("Running query...")),
        (Some(RunState { error: Some(e), .. }), _) => base.child(div().tw_text_xs().text_color(t.destructive).child(e.clone())),
        _ if r.is_some_and(|r| !r.rows.is_empty()) && value.is_none() => base.child(div().tw_text_xs().text_color(t.destructive).child("Progress query must return at least one numeric value.")),
        (_, Some(m)) => base.child(div().size_full().flex().items_center().justify_center().child(condition_action(&m, t))),
        _ if value.is_none() => base.child(div().tw_text_sm().text_color(t.muted_foreground).child("No progress data returned.")),
        _ => {
            let v = value.unwrap_or(0.);
            base.child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap_2()
                    .child(div().tw_text_xs().text_color(t.muted_foreground).truncate().child(s(w, "title").to_string()))
                    .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child(format!("{pct:.1}%"))),
            )
            .child(div().h_2().rounded(px(10.)).bg(with_alpha(t.muted, 0.4)).overflow_hidden().child(div().h_full().w(gpui::relative(pct as f32 / 100.)).bg(tw("blue-500"))))
            .child(div().tw_text_xs().text_color(t.muted_foreground).child(match target {
                Some(tg) => format!("{} / {}", charts::format_number(v), charts::format_number(tg)),
                None => charts::format_number(v),
            }))
        }
    }
    .into_any_element()
}

/// `renderTextTemplate`.
pub fn render_template(template: &str, r: Option<&QueryResult>) -> String {
    let row = r.and_then(|r| r.rows.first().map(|row| (r, row)));
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            out.push_str(&rest[i..]);
            return out;
        };
        let key = after[..j].trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            out.push_str(&rest[i..i + 2 + j + 2]);
        } else {
            match row.and_then(|(r, row)| r.columns.iter().position(|c| c == key).map(|ix| row.get(ix))) {
                Some(Some(c)) => out.push_str(c.as_str().unwrap_or("")),
                Some(None) => {}
                None => out.push_str(&format!("{{{{{key}}}}}")),
            }
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    out
}

fn text_body(w: &Value, st: Option<&RunState>, t: &rexa_ui::Tokens) -> AnyElement {
    let raw = s(w, "content");
    let (template, tintc) = match content_json(w) {
        Some(o) => (o.get("template").and_then(Value::as_str).unwrap_or("").to_string(), tint(w, None)),
        None => (raw.to_string(), None),
    };
    let resolved = render_template(&template, st.and_then(|s| s.result.as_ref()));
    let body = match st {
        Some(st) if st.loading => div().tw_text_sm().text_color(t.muted_foreground).child("Running query...").into_any_element(),
        Some(RunState { error: Some(e), .. }) => div().tw_text_xs().text_color(t.destructive).child(e.clone()).into_any_element(),
        _ => div()
            .tw_text_sm()
            .line_height(px(19.25))
            .font_weight(FontWeight::SEMIBOLD)
            .child(if !resolved.is_empty() {
                resolved
            } else if !template.is_empty() {
                template.clone()
            } else {
                "No text configured".into()
            })
            .into_any_element(),
    };
    div()
        .size_full()
        .min_h_16()
        .p_4()
        .overflow_hidden()
        .flex()
        .flex_col()
        .when_some(tintc.clone(), |d, c| d.bg(tint_background(&c)))
        .child(div().tw_text_sm().mb_2().truncate().text_color(if tintc.is_some() { charts::hex(METRIC_TINT_TEXT) } else { charts::hex(CHART_TITLE) }).child(s(w, "title").to_string()))
        .child(div().flex_1().flex().items_center().justify_center().text_center().child(body))
        .into_any_element()
}

/// The Leaflet map has no GPUI counterpart (no tile layer); the widget keeps
/// its frame and lists the plotted points so the data stays visible.
fn map_body(w: &Value, st: Option<&RunState>, t: &rexa_ui::Tokens) -> AnyElement {
    let r = st.and_then(|s| s.result.as_ref());
    let points: Vec<String> = r
        .map(|r| {
            let lower: Vec<String> = r.columns.iter().map(|c| c.to_lowercase()).collect();
            let lat = lower.iter().position(|c| c.contains("lat"));
            let lon = lower.iter().position(|c| c.contains("lon") || c.contains("lng") || c.contains("long"));
            match (lat, lon) {
                (Some(a), Some(b)) => r.rows.iter().take(200).filter_map(|row| Some(format!("{:.4}, {:.4}", to_num(row.get(a))?, to_num(row.get(b))?))).collect(),
                _ => vec![],
            }
        })
        .unwrap_or_default();
    let title = s(w, "title").to_string();
    query_shell(
        st,
        false,
        "",
        || {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(chart_title(&title))
                .child(div().flex_1().rounded(px(6.)).border_1().border_color(with_alpha(t.studio_border, 0.8)).bg(with_alpha(t.background, 0.3)).p_2().flex().flex_col().gap_1().children(points.into_iter().take(12).map(|p| div().tw_text_xs().font_family(rexa_ui::MONO).text_color(t.muted_foreground).child(p))))
                .into_any_element()
        },
        t,
    )
}

/// Read-only result grid for query-backed table widgets (DataGrid look:
/// studio header row, 1px row separators).
pub fn table_preview(r: Option<&QueryResult>, st: Option<&RunState>, t: &rexa_ui::Tokens) -> AnyElement {
    let body = match (st, r) {
        (Some(st), _) if st.loading => running(t),
        (Some(RunState { error: Some(e), .. }), _) => div().p_4().tw_text_xs().text_color(t.destructive).child(e.clone()).into_any_element(),
        (_, Some(r)) => {
            let cols: Vec<String> = r.columns.clone();
            div()
                .id("table-widget-grid")
                .size_full()
                .overflow_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().flex().h(px(32.)).bg(t.studio_header_bg).border_b_1().border_color(t.studio_border).children(cols.iter().map(|c| {
                            div().w(px(160.)).flex_shrink_0().px_3().flex().items_center().border_r_1().border_color(t.studio_border).tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(div().truncate().child(c.clone()))
                        })))
                        .children(r.rows.iter().take(100).map(|row| {
                            div().flex().h(px(32.)).border_b_1().border_color(t.studio_border).children(row.iter().map(|c| {
                                div()
                                    .w(px(160.))
                                    .flex_shrink_0()
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .border_r_1()
                                    .border_color(t.studio_border)
                                    .tw_text_xs()
                                    .text_color(if c.is_null() { t.muted_foreground } else { t.foreground })
                                    .child(div().truncate().child(c.display().to_string()))
                            }))
                        })),
                )
                .into_any_element()
        }
        _ => div().into_any_element(),
    };
    div().size_full().min_h_0().overflow_hidden().rounded(px(3.)).flex().flex_col().bg(t.studio_bg).child(body).into_any_element()
}

// ---- the view -------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Move,
    Resize,
}

struct Transform {
    id: String,
    mode: Mode,
    start: (f32, f32),
    init: (f32, f32, f32, f32),
    delta: (f32, f32),
}

struct Cond {
    id: String,
    operator: String,
    action_type: String,
    value: Entity<InputState>,
    action: Entity<InputState>,
    tint: Option<String>,
}

struct Config {
    widget_id: String,
    title: Entity<InputState>,
    kind: String,
    table: String,
    query: Entity<TextareaState>,
    content: Entity<InputState>,
    template: Entity<TextareaState>,
    x_label: Entity<InputState>,
    y_label: Entity<InputState>,
    value_format: String,
    tint: Option<String>,
    show_change: bool,
    color_by_change: bool,
    show_increase: bool,
    pulse: bool,
    conditions: Vec<Cond>,
    preview: RunState,
    preview_ran: bool,
    _subs: Vec<Subscription>,
}

pub struct Dashboard {
    session: Arc<Session>,
    dashboard_id: String,
    found: bool,
    widgets: Vec<Value>,
    locked: bool,
    runs: HashMap<String, RunState>,
    tables: HashMap<String, AnyView>,
    refreshing: bool,
    refresh_task: Option<Task<()>>,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    draft: Option<((f32, f32), (f32, f32, f32, f32))>,
    transform: Option<Transform>,
    config: Option<Config>,
    table_names: Vec<String>,
    /// Preview request ids, shared by every Set Widget panel: a new panel must not
    /// restart at the ids an earlier (closed) panel's slow preview still carries.
    preview_seq: u64,
}

/// The query the Set Widget sheet generates for a Table widget (`selectWithLimit`).
fn default_table_query(table: &str) -> String {
    format!("SELECT * FROM {} LIMIT 100", if table.is_empty() { "table" } else { table })
}

/// Whether `query` is one the sheet generated (not hand-written) for `table`.
fn is_generated_query(query: &str, table: &str) -> bool {
    let q = query.trim();
    q.is_empty() || q == "SELECT 1;" || q == default_table_query(table) || q == default_table_query("")
}

fn update_cfg(this: &gpui::WeakEntity<Dashboard>, cx: &mut App, f: impl FnOnce(&mut Config)) {
    this.update(cx, |this, cx| {
        if let Some(c) = this.config.as_mut() {
            f(c);
        }
        cx.notify();
    })
    .ok();
}

impl Dashboard {
    fn new(params: &Value, session: Arc<Session>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let raw_id = params.get("baseId").or_else(|| params.get("id")).and_then(Value::as_str).unwrap_or("dashboard-default");
        let raw_id = raw_id.split("::pane::").next().unwrap_or(raw_id);
        let dashboard_id = raw_id.strip_prefix("dashboard-").unwrap_or(raw_id).to_string();
        let mut all = load_dashboards(session.connection.id);
        let mut item = all.iter().find(|d| s(d, "id") == dashboard_id).cloned();
        if item.is_none() && params.get("create").and_then(Value::as_bool) == Some(true) {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("New Dashboard");
            let d = json!({ "id": dashboard_id, "name": name, "folderId": null, "isShared": false, "widgets": [] });
            all.push(d.clone());
            if persist(session.connection.id, &all).is_ok() {
                item = Some(d);
            }
        }
        let widgets = item.as_ref().and_then(|d| d.get("widgets")).and_then(Value::as_array).cloned().unwrap_or_default();
        let locked = item.as_ref().and_then(|d| d.get("isLocked")).and_then(Value::as_bool).unwrap_or(false);
        let mut this = Self {
            session,
            dashboard_id,
            found: item.is_some(),
            widgets,
            locked,
            runs: HashMap::new(),
            tables: HashMap::new(),
            refreshing: false,
            refresh_task: None,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            draft: None,
            transform: None,
            config: None,
            table_names: vec![],
            preview_seq: 0,
        };
        this.run_all(cx);
        this.load_tables(cx);
        this
    }

    fn default_schema(&self) -> String {
        use rexa_drivers::Kind;
        match self.session.driver.kind() {
            Kind::Postgres | Kind::SupabaseMgmt => "public".into(),
            Kind::MsSql => "dbo".into(),
            _ => String::new(),
        }
    }

    fn load_tables(&mut self, cx: &mut Context<Self>) {
        let driver = self.session.driver.clone();
        let preferred = self.default_schema();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move {
                let schema = if preferred.is_empty() { driver.schemas().await.ok().and_then(|s| s.into_iter().next()).unwrap_or_default() } else { preferred };
                driver.tables(&schema).await
            })
            .await;
            if let Ok(list) = r {
                this.update(cx, |this, _| this.table_names = list.into_iter().map(|t| t.name).collect()).ok();
            }
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let mut all = load_dashboards(self.session.connection.id);
        if let Some(d) = all.iter_mut().find(|d| s(d, "id") == self.dashboard_id).and_then(Value::as_object_mut) {
            d.insert("widgets".into(), Value::Array(self.widgets.clone()));
            if self.locked || d.contains_key("isLocked") {
                d.insert("isLocked".into(), Value::Bool(self.locked));
            }
        }
        if let Err(e) = persist(self.session.connection.id, &all) {
            rexa_ui::toast::error(format!("Could not save dashboard: {e}"), cx);
        }
        cx.notify();
    }

    fn run_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.widgets.iter().map(|w| s(w, "id").to_string()).collect();
        for id in ids {
            self.run_widget(&id, cx);
        }
    }

    fn run_widget(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(w) = self.widgets.iter().find(|w| s(w, "id") == id).cloned() else { return };
        let kind = s(&w, "widgetType");
        let query = s(&w, "query").trim().to_string();
        let needs = is_query_type(kind) || matches!(kind, "text" | "image" | "gif") || (kind == "table" && !query.is_empty());
        let st = self.runs.entry(id.to_string()).or_default();
        st.generation += 1;
        if !needs || query.is_empty() {
            st.loading = false;
            st.error = None;
            st.result = None;
            return;
        }
        st.loading = true;
        st.error = None;
        let generation = st.generation;
        let driver = self.session.driver.clone();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(run_widget_query(driver, query)).await;
            this.update(cx, |this, cx| {
                let Some(st) = this.runs.get_mut(&id) else { return };
                if st.generation != generation {
                    return;
                }
                st.loading = false;
                match r {
                    Ok(r) => {
                        st.result = Some(r);
                        st.error = None;
                    }
                    Err(e) => {
                        st.result = None;
                        st.error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshing = true;
        self.tables.clear();
        self.run_all(cx);
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.refreshing = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn to_canvas(&self, pos: gpui::Point<Pixels>) -> (f32, f32) {
        let b = self.canvas_bounds.get();
        (f32::from(pos.x - b.origin.x), f32::from(pos.y - b.origin.y))
    }

    fn canvas_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.locked || self.transform.is_some() {
            return;
        }
        let (x, y) = self.to_canvas(e.position);
        let start = (snap_pos(x), snap_pos(y));
        self.draft = Some((start, (start.0, start.1, 0., 0.)));
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((start, _)) = self.draft {
            let (x, y) = self.to_canvas(e.position);
            let cur = (snap_pos(x), snap_pos(y));
            self.draft = Some((start, (start.0.min(cur.0), start.1.min(cur.1), (cur.0 - start.0).abs(), (cur.1 - start.1).abs())));
            cx.notify();
        } else if let Some(tr) = self.transform.as_mut() {
            tr.delta = (f32::from(e.position.x) - tr.start.0, f32::from(e.position.y) - tr.start.1);
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, rect)) = self.draft.take() {
            if rect.2 >= MIN_SIZE && rect.3 >= MIN_SIZE {
                let index = self.widgets.len() + 1;
                self.widgets.push(json!({
                    "id": random_id(), "widgetType": "empty", "title": format!("Widget {index}"), "query": "", "content": "", "conditions": [],
                    "x": snap_pos(rect.0), "y": snap_pos(rect.1), "width": snap_size(rect.2), "height": snap_size(rect.3)
                }));
                self.save(cx);
            }
            cx.notify();
        }
        if let Some(tr) = self.transform.take() {
            if let Some(ix) = self.widgets.iter().position(|w| s(w, "id") == tr.id) {
                let mut cand = self.widgets[ix].clone();
                let (x, y, w, h) = tr.init;
                match tr.mode {
                    Mode::Move => {
                        cand["x"] = json!(snap_pos(x + tr.delta.0));
                        cand["y"] = json!(snap_pos(y + tr.delta.1));
                    }
                    Mode::Resize => {
                        cand["width"] = json!(snap_size((w + tr.delta.0).max(MIN_SIZE)));
                        cand["height"] = json!(snap_size((h + tr.delta.1).max(MIN_SIZE)));
                    }
                }
                let overlaps = self.widgets.iter().any(|o| {
                    s(o, "id") != tr.id && n(&cand, "x") < n(o, "x") + n(o, "width") && n(&cand, "x") + n(&cand, "width") > n(o, "x") && n(&cand, "y") < n(o, "y") + n(o, "height") && n(&cand, "y") + n(&cand, "height") > n(o, "y")
                });
                if !overlaps {
                    self.widgets[ix] = cand;
                    self.save(cx);
                }
            }
            cx.notify();
        }
    }

    fn begin_transform(&mut self, id: &str, mode: Mode, e: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.locked {
            return;
        }
        let Some(w) = self.widgets.iter().find(|w| s(w, "id") == id) else { return };
        self.transform = Some(Transform { id: id.to_string(), mode, start: (f32::from(e.position.x), f32::from(e.position.y)), init: (n(w, "x"), n(w, "y"), n(w, "width"), n(w, "height")), delta: (0., 0.) });
        cx.notify();
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.widgets.retain(|w| s(w, "id") != id);
        self.runs.remove(id);
        if self.config.as_ref().is_some_and(|c| c.widget_id == id) {
            self.config = None;
        }
        self.save(cx);
    }

    fn toggle_lock(&mut self, cx: &mut Context<Self>) {
        self.locked = !self.locked;
        self.save(cx);
    }

    // ---- Set Widget sheet ----

    fn open_config(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.widgets.iter().find(|w| s(w, "id") == id).cloned() else { return };
        let orig = s(&w, "widgetType").to_string();
        let kind = if orig == "empty" || orig.is_empty() { "metric".to_string() } else { orig.clone() };
        let table = if s(&w, "tableName").is_empty() { self.table_names.first().cloned().unwrap_or_default() } else { s(&w, "tableName").to_string() };
        let default_query = if !s(&w, "query").is_empty() {
            s(&w, "query").to_string()
        } else if kind == "table" {
            default_table_query(&table)
        } else {
            "SELECT 1;".to_string()
        };
        let template = if orig == "text" {
            match content_json(&w) {
                Some(o) => o.get("template").and_then(Value::as_str).unwrap_or("").to_string(),
                None => s(&w, "content").to_string(),
            }
        } else {
            String::new()
        };
        let media = if matches!(orig.as_str(), "image" | "gif") { s(&w, "content").to_string() } else { String::new() };
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Widget title").default_value(s(&w, "title").to_string()));
        let query = cx.new(|cx| TextareaState::new(window, cx).auto_grow(5, 14).default_value(default_query));
        let content = cx.new(|cx| InputState::new(window, cx).placeholder("https://...").default_value(media));
        let template_s = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 10).placeholder("Product with most quantity is: \"{{name}}\" with {{stock_quantity}} items in stock").default_value(template));
        let x_label = cx.new(|cx| InputState::new(window, cx).placeholder("X axis label").default_value(opt_str(&w, "xLabel")));
        let y_label = cx.new(|cx| InputState::new(window, cx).placeholder("Y axis label").default_value(opt_str(&w, "yLabel")));
        let default_tint = if is_bar_like(&kind) {
            Some("#ef4444")
        } else if kind == "sparkline" {
            Some("#3b82f6")
        } else {
            None
        };
        let conds: Vec<Value> = w.get("conditions").and_then(Value::as_array).cloned().unwrap_or_default();
        let conditions = conds.iter().map(|c| self.make_cond(c, window, cx)).collect();
        let subs = vec![
            cx.subscribe(&title, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&query, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&template_s, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&x_label, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&y_label, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        self.config = Some(Config {
            widget_id: id.to_string(),
            title,
            kind,
            table,
            query,
            content,
            template: template_s,
            x_label,
            y_label,
            value_format: if opt_str(&w, "valueFormat") == "compact" { "compact".into() } else { "number".into() },
            tint: tint(&w, default_tint),
            show_change: content_json(&w).is_none() || opt_bool(&w, "showChange", true),
            color_by_change: opt_bool(&w, "colorByChange", false),
            show_increase: opt_bool(&w, "showIncrease", false),
            pulse: content_json(&w).and_then(|o| o.get("pulse").and_then(Value::as_bool)).unwrap_or(true),
            conditions,
            preview: RunState::default(),
            preview_ran: false,
            _subs: subs,
        });
        cx.notify();
    }

    /// Keep a Table widget's query in step with its table picker. A nonempty query
    /// overrides `tableName`, so a query that is still one of the generated defaults
    /// (`SELECT 1;`, or the previous table's `SELECT * …`) is replaced with the
    /// selected table's default; a hand-written query is left alone.
    fn sync_default_table_query(&mut self, previous_table: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = self.config.as_ref() else { return };
        if cfg.kind != "table" {
            return;
        }
        let current = cfg.query.read(cx).value().to_string();
        if !is_generated_query(&current, previous_table.as_deref().unwrap_or(&cfg.table)) {
            return;
        }
        let next = default_table_query(&cfg.table);
        if current.trim() != next {
            cfg.query.update(cx, |state, cx| state.set_value(next, window, cx));
        }
    }

    fn make_cond(&self, c: &Value, window: &mut Window, cx: &mut Context<Self>) -> Cond {
        let value = cx.new(|cx| InputState::new(window, cx).placeholder("value").default_value(s(c, "value").to_string()));
        let placeholder = if s(c, "actionType") == "text" { "text output" } else { "https://..." };
        let action = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(s(c, "actionValue").to_string()));
        cx.subscribe(&value, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        Cond { id: s(c, "id").to_string(), operator: s(c, "operator").to_string(), action_type: s(c, "actionType").to_string(), value, action, tint: Some(s(c, "actionValue").to_string()).filter(|v| hex_ok(v)) }
    }

    fn add_condition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.config.as_ref().map(|c| c.kind.clone()) else { return };
        let action_type = match kind.as_str() {
            "image" => "image",
            "gif" => "gif",
            _ => "text",
        };
        let c = self.make_cond(&json!({ "id": random_id(), "operator": "equals", "value": "", "actionType": action_type, "actionValue": "" }), window, cx);
        if let Some(cfg) = self.config.as_mut() {
            cfg.conditions.push(c);
        }
        cx.notify();
    }

    fn run_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_seq += 1;
        let seq = self.preview_seq;
        let Some(cfg) = self.config.as_mut() else { return };
        let q = cfg.query.read(cx).value().trim().to_string();
        cfg.preview_ran = true;
        cfg.preview.generation = seq;
        if q.is_empty() {
            cfg.preview.error = Some("Enter a query first.".into());
            cfg.preview.result = None;
            cx.notify();
            return;
        }
        cfg.preview.loading = true;
        cfg.preview.error = None;
        let generation = cfg.preview.generation;
        let driver = self.session.driver.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(run_widget_query(driver, q)).await;
            this.update(cx, |this, cx| {
                let Some(cfg) = this.config.as_mut() else { return };
                if cfg.preview.generation != generation {
                    return;
                }
                cfg.preview.loading = false;
                match r {
                    Ok(r) => cfg.preview.result = Some(r),
                    Err(e) => {
                        cfg.preview.error = Some(format!("{e:#}"));
                        cfg.preview.result = None;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The widget as `applyWidgetConfig` would store it.
    fn config_widget_value(&self, cfg: &Config, cx: &App) -> Value {
        let kind = cfg.kind.as_str();
        let title = cfg.title.read(cx).value().trim().to_string();
        let query = cfg.query.read(cx).value().to_string();
        let content = if kind == "text" {
            json!({ "template": cfg.template.read(cx).value().to_string(), "tintColor": cfg.tint }).to_string()
        } else if kind == "image" || kind == "gif" {
            cfg.content.read(cx).value().to_string()
        } else if kind == "metric" {
            json!({ "valueFormat": cfg.value_format, "tintColor": cfg.tint, "showChange": cfg.show_change, "colorByChange": cfg.color_by_change }).to_string()
        } else if is_bar_like(kind) || is_area_like(kind) {
            json!({ "tintColor": cfg.tint, "xLabel": cfg.x_label.read(cx).value().to_string(), "yLabel": cfg.y_label.read(cx).value().to_string() }).to_string()
        } else if kind == "pie-chart" {
            json!({ "tintColor": cfg.tint }).to_string()
        } else if kind == "sparkline" {
            json!({ "tintColor": cfg.tint, "showIncrease": cfg.show_increase }).to_string()
        } else if kind == "map" {
            json!({ "pulse": cfg.pulse }).to_string()
        } else {
            String::new()
        };
        let conditions: Vec<Value> = if supports_conditions(kind) {
            cfg.conditions
                .iter()
                .map(|c| {
                    let action = if kind == "metric" { c.tint.clone().unwrap_or_default() } else { c.action.read(cx).value().to_string() };
                    json!({ "id": c.id, "operator": c.operator, "value": c.value.read(cx).value().to_string(), "actionType": c.action_type, "actionValue": action })
                })
                .collect()
        } else {
            vec![]
        };
        let mut w = self.widgets.iter().find(|w| s(w, "id") == cfg.widget_id).cloned().unwrap_or_else(|| json!({}));
        if let Some(o) = w.as_object_mut() {
            o.insert("widgetType".into(), json!(kind));
            o.insert("title".into(), json!(title));
            if kind == "table" {
                o.insert("tableName".into(), json!(cfg.table));
                o.insert("schema".into(), json!(self.default_schema()));
            } else {
                o.remove("tableName");
                o.remove("schema");
            }
            o.insert("query".into(), json!(if supports_conditions(kind) || kind == "table" || kind == "text" { query } else { String::new() }));
            o.insert("content".into(), json!(content));
            o.insert("conditions".into(), Value::Array(conditions));
        }
        w
    }

    fn apply_config(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = self.config.as_ref() else { return };
        let w = self.config_widget_value(cfg, cx);
        let id = cfg.widget_id.clone();
        if let Some(ix) = self.widgets.iter().position(|x| s(x, "id") == id) {
            self.widgets[ix] = w;
        }
        self.config = None;
        self.tables.remove(&id);
        self.save(cx);
        self.run_widget(&id, cx);
    }

    fn render_config(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cfg = self.config.as_ref()?;
        let t = cx.tokens().clone();
        let kind = cfg.kind.clone();
        let this = cx.entity().downgrade();
        let query_text = cfg.query.read(cx).value().to_string();
        let uses_query = supports_conditions(&kind) || kind == "table" || kind == "text";
        let lint = if uses_query { lint_sql(&query_text) } else { None };
        let title_ok = !cfg.title.read(cx).value().trim().is_empty();
        let mut body = div().px_4().pb_4().pt_4().flex().flex_col().gap_4();

        let type_entries: Vec<_> = WIDGET_TYPE_OPTIONS.iter().map(|(v, l)| SelectOption::new(*v, *l).into()).collect();
        let tw_ = this.clone();
        body = body.child(
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().child(TextInput::new(&cfg.title)))
                .child(div().flex_1().child(Select::new("widget-type").entries(type_entries).value(Some(kind.clone())).on_change(move |v, window, cx| {
                    update_cfg(&tw_, cx, |c| {
                        c.kind = v.to_string();
                        if is_bar_like(&c.kind) && c.tint.is_none() {
                            c.tint = Some("#ef4444".into());
                        }
                    });
                    // Switching to Table: a still-default query would override the table.
                    tw_.update(cx, |this, cx| this.sync_default_table_query(None, window, cx)).ok();
                }))),
        );

        if kind == "table" {
            let entries: Vec<_> = self.table_names.iter().map(|n| SelectOption::new(n.clone(), n.clone()).into()).collect();
            let tw_ = this.clone();
            body = body.child(
                div().flex().flex_col().gap_2().child(div().tw_text_xs().text_color(t.muted_foreground).child("Table")).child(
                    Select::new("widget-table").entries(entries).placeholder("Select table").value(Some(cfg.table.clone()).filter(|t| !t.is_empty())).on_change(move |v, window, cx| {
                        tw_.update(cx, |this, cx| {
                            let previous = this.config.as_mut().map(|c| std::mem::replace(&mut c.table, v.to_string()));
                            this.sync_default_table_query(previous, window, cx);
                            cx.notify();
                        })
                        .ok();
                    }),
                ),
            );
        }
        if kind == "text" {
            body = body.child(TextArea::new(&cfg.template).min_h(112.));
        }

        // Live preview of the widget being configured (sample data until a query runs).
        if kind != "image" && kind != "gif" {
            let preview_widget = self.config_widget_value(cfg, cx);
            let sample = RunState { result: Some(preview_sample(&kind)), hover: cfg.preview.hover.clone(), ..Default::default() };
            let shown = if cfg.preview_ran && (cfg.preview.result.is_some() || cfg.preview.loading || cfg.preview.error.is_some()) { &cfg.preview } else { &sample };
            let tinted = matches!(kind.as_str(), "metric" | "text") && cfg.tint.is_some();
            let preview_body = if kind == "table" { table_preview(shown.result.as_ref(), Some(shown), &t) } else { widget_body(&preview_widget, Some(shown), None, &t) };
            let height = match kind.as_str() {
                "metric" => 170.,
                "table" => 360.,
                "text" => 220.,
                "progress" => 140.,
                _ => 260.,
            };
            body = body.child(
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(with_alpha(t.studio_border, 0.8))
                    .overflow_hidden()
                    .h(px(height))
                    .when(!tinted, |d| d.bg(gpui::linear_gradient(180., gpui::linear_color_stop(with_alpha(t.muted, 0.2), 0.), gpui::linear_color_stop(with_alpha(t.background, 0.5), 1.))))
                    .child(preview_body),
            );
        }

        // Options.
        let mut options = div().flex().flex_col().gap_2();
        let mut has_options = true;
        if kind == "metric" {
            let tw_ = this.clone();
            options = options.child(Select::new("metric-format").options([SelectOption::new("number", "Number (1,234)"), SelectOption::new("compact", "Compact (1.2K)")]).value(Some(cfg.value_format.clone())).on_change(move |v, _, cx| update_cfg(&tw_, cx, |c| c.value_format = v.to_string())));
            let (a, b2) = (this.clone(), this.clone());
            options = options.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pt_1()
                    .child(self.tint_row(cfg.tint.clone(), 12., cx))
                    .child(labeled_switch("Show change", "metric-show-change", cfg.show_change, &t, move |v, cx| update_cfg(&a, cx, |c| c.show_change = v)))
                    .child(labeled_switch("Color by change", "metric-color-change", cfg.color_by_change, &t, move |v, cx| update_cfg(&b2, cx, |c| c.color_by_change = v))),
            );
        } else if is_bar_like(&kind) || is_area_like(&kind) {
            options = options.child(self.tint_row(cfg.tint.clone(), 16., cx)).child(div().flex().gap_2().child(div().flex_1().child(TextInput::new(&cfg.x_label))).child(div().flex_1().child(TextInput::new(&cfg.y_label))));
        } else if kind == "pie-chart" || kind == "text" {
            options = options.child(self.tint_row(cfg.tint.clone(), 16., cx));
        } else if kind == "sparkline" {
            let a = this.clone();
            options = options.child(div().flex().items_center().gap(px(10.)).child(self.tint_row(cfg.tint.clone(), 16., cx)).child(labeled_switch("Show increase", "spark-inc", cfg.show_increase, &t, move |v, cx| update_cfg(&a, cx, |c| c.show_increase = v))));
        } else if kind == "map" {
            let a = this.clone();
            options = options.child(labeled_switch("Pulse markers", "map-pulse", cfg.pulse, &t, move |v, cx| update_cfg(&a, cx, |c| c.pulse = v)));
        } else {
            has_options = false;
        }
        if has_options {
            body = body.child(div().flex().flex_col().gap_2().child(div().tw_text_sm().text_color(t.muted_foreground).child("Options")).child(options));
        }
        if kind == "image" || kind == "gif" {
            body = body.child(div().flex().flex_col().gap_2().child(div().tw_text_xs().text_color(t.muted_foreground).child("Media URL")).child(TextInput::new(&cfg.content)));
        }

        // RunQuerySection.
        if uses_query {
            let run = this.clone();
            let err = cfg.preview.error.clone();
            let returned = cfg.preview.result.as_ref().map(|r| r.rows.len());
            let tall = !matches!(kind.as_str(), "metric" | "progress" | "image" | "gif");
            body = body.child(
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(with_alpha(t.studio_border, 0.8))
                    .overflow_hidden()
                    .child(div().bg(with_alpha(t.background, 0.3)).font_family(rexa_ui::MONO).child(gpui_component::input::Textarea::new(&cfg.query).appearance(false).h(px(if tall { 256. } else { 112. }))))
                    .child(
                        div()
                            .border_t_1()
                            .border_color(with_alpha(t.studio_border, 0.8))
                            .p_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Button::new("run-widget-query").size(ButtonSize::Sm).icon(IconName::Play).label(if cfg.preview.loading { "Running..." } else { "Run Query" }).disabled(cfg.preview.loading || lint.is_some()).on_click(move |_, _, cx| {
                                run.update(cx, |this, cx| this.run_preview(cx)).ok();
                            }))
                            .when_some(returned.filter(|_| err.is_none()), |d, n| d.child(div().tw_text_xs().text_color(t.muted_foreground).child(format!("Returned rows: {n}"))))
                            .when_some(err, |d, e| d.child(div().tw_text_xs().text_color(t.destructive).child(e))),
                    ),
            );
        }

        // Conditions.
        if (kind == "metric" || !is_bar_like(&kind) && !is_area_like(&kind) && !matches!(kind.as_str(), "sparkline" | "pie-chart" | "map")) && supports_conditions(&kind) {
            let first_value = cfg.preview.result.as_ref().and_then(|r| r.rows.first()).and_then(|r| r.first()).cloned();
            let mut list = div().flex().flex_col().gap_3();
            if kind != "metric" {
                list = list.child(div().tw_text_xs().text_color(t.muted_foreground).child("Evaluate the first column of the first row and apply conditional output."));
            }
            for (i, c) in cfg.conditions.iter().enumerate() {
                let cond_v = json!({ "operator": c.operator, "value": c.value.read(cx).value().to_string() });
                let matches = cfg.preview.result.is_some() && cfg.preview.error.is_none() && matches_condition(first_value.as_ref(), &cond_v);
                let (op_this, rm_this) = (this.clone(), this.clone());
                let (op_id, rm_id) = (c.id.clone(), c.id.clone());
                let ops: Vec<_> = CONDITION_OPERATORS.iter().map(|(v, l)| SelectOption::new(*v, *l).into()).collect();
                let no_value = matches!(c.operator.as_str(), "is_null" | "is_not_null");
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded(px(10.))
                    .border_1()
                    .p_3()
                    .border_color(if matches { with_alpha(tw("emerald-500"), 0.8) } else { with_alpha(t.studio_border, 0.7) })
                    .when(matches, |d| d.bg(with_alpha(tw("emerald-500"), 0.05)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(format!("Condition {}", i + 1)))
                            .child(div().flex().items_center().gap_2().when(matches, |d| d.child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(rexa_ui::ink("emerald-400")).child("Matches"))).child(
                                Button::new(SharedString::from(format!("rm-cond-{rm_id}"))).ghost().size(ButtonSize::IconXs).icon(IconName::X).on_click(move |_, _, cx| {
                                    let id = rm_id.clone();
                                    update_cfg(&rm_this, cx, move |c| c.conditions.retain(|c| c.id != id))
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(Select::new(SharedString::from(format!("op-{op_id}"))).entries(ops).value(Some(c.operator.clone())).on_change(move |v, _, cx| {
                                let id = op_id.clone();
                                update_cfg(&op_this, cx, move |c| {
                                    if let Some(c) = c.conditions.iter_mut().find(|c| c.id == id) {
                                        c.operator = v.to_string();
                                    }
                                })
                            })))
                            .child(div().flex_1().child(if no_value {
                                div().h_8().px_3().flex().items_center().rounded(px(8.)).border_1().border_color(t.input).opacity(0.5).tw_text_sm().child("(no value needed)").into_any_element()
                            } else {
                                TextInput::new(&c.value).into_any_element()
                            })),
                    );
                if kind == "metric" {
                    let (cid, tthis) = (c.id.clone(), this.clone());
                    card = card.child(div().flex().items_center().child(tint_picker(
                        SharedString::from(format!("cond-tint-{cid}")),
                        c.tint.clone(),
                        24.,
                        move |v, cx| {
                            let cid = cid.clone();
                            update_cfg(&tthis, cx, move |c| {
                                if let Some(c) = c.conditions.iter_mut().find(|c| c.id == cid) {
                                    c.tint = v;
                                }
                            })
                        },
                        &t,
                    )));
                } else {
                    let label = match c.action_type.as_str() {
                        "image" => "Image",
                        "gif" => "GIF",
                        _ => "Text",
                    };
                    card = card.child(TextInput::new(&c.action)).child(div().tw_text_xs().text_color(t.muted_foreground).child(format!("Output type: {label}")));
                }
                list = list.child(card);
            }
            let add = this.clone();
            let add_btn = div().child(Button::new("add-condition").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("Add Condition").on_click(move |_, window, cx| {
                add.update(cx, |this, cx| this.add_condition(window, cx)).ok();
            }));
            // The metric sheet puts "Add Condition" above the rows; others below.
            list = if kind == "metric" { div().flex().flex_col().gap_2().child(add_btn).child(list) } else { list.child(add_btn) };
            body = body.child(list);
        }

        let (cancel, apply, close) = (this.clone(), this.clone(), this.clone());
        let disabled = !title_ok || (kind == "table" && cfg.table.is_empty()) || lint.is_some();
        // SheetFooter: `mt-auto flex flex-col gap-2 p-4`.
        let footer = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .when_some(lint.filter(|_| uses_query), |d, l| d.child(div().w_full().tw_text_xs().text_color(t.destructive).child(l)))
            .child(Button::new("cfg-cancel").secondary().label("Cancel").w_full().on_click(move |_, _, cx| {
                cancel
                    .update(cx, |this, cx| {
                        this.config = None;
                        cx.notify();
                    })
                    .ok();
            }))
            .child(Button::new("cfg-apply").label("Apply").w_full().disabled(disabled).on_click(move |_, _, cx| {
                apply.update(cx, |this, cx| this.apply_config(cx)).ok();
            }));
        Some(
            div()
                .id("set-widget-sheet")
                .size_full()
                .flex()
                .flex_col()
                .bg(t.background)
                .text_color(t.foreground)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    // StudioSheetHeader: h-9 tab strip with the pill title and the description.
                    div()
                        .relative()
                        .flex()
                        .flex_shrink_0()
                        .h_9()
                        .items_center()
                        .gap_1()
                        .border_b_1()
                        .border_color(t.border)
                        .p_1()
                        .pl_3()
                        .pr(px(40.))
                        .overflow_hidden()
                        .child(div().h_7().min_w(px(96.)).max_w(px(208.)).flex_shrink_0().flex().items_center().rounded(px(6.)).bg(t.var_or("--studio-tab-active", t.muted)).px_2().tw_text_xs().font_weight(FontWeight::MEDIUM).child("Set Widget"))
                        .child(div().flex_1().min_w_0().truncate().tw_text_xs().text_color(t.muted_foreground).child("Configure widget type, query, and conditional outputs."))
                        .child(div().absolute().top(px(4.)).right(px(12.)).child(Button::new("cfg-close").ghost().size(ButtonSize::IconSm).icon(IconName::X).on_click(move |_, _, cx| {
                            close
                                .update(cx, |this, cx| {
                                    this.config = None;
                                    cx.notify();
                                })
                                .ok();
                        }))),
                )
                .child(div().id("set-widget-body").flex_1().min_h_0().overflow_y_scroll().child(body))
                .child(div().flex_shrink_0().child(footer))
                .into_any_element(),
        )
    }

    fn tint_row(&self, value: Option<String>, size_px: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let this = cx.entity().downgrade();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .child(div().tw_text_xs().text_color(t.muted_foreground).whitespace_nowrap().child("Tint color"))
            .child(tint_picker("widget-tint".into(), value, size_px, move |v, cx| update_cfg(&this, cx, |c| c.tint = v), &t))
            .into_any_element()
    }
}

fn labeled_switch(label: &'static str, id: &'static str, checked: bool, t: &rexa_ui::Tokens, f: impl Fn(bool, &mut App) + 'static) -> AnyElement {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .child(div().tw_text_xs().text_color(t.muted_foreground).whitespace_nowrap().child(label))
        .child(Switch::new(id).checked(checked).on_change(move |v, _, cx| f(v, cx)))
        .into_any_element()
}

/// Preset swatches and a custom RGB hex color.
fn tint_picker(id: SharedString, value: Option<String>, size_px: f32, on_change: impl Fn(Option<String>, &mut App) + 'static, t: &rexa_ui::Tokens) -> AnyElement {
    let on_change = Rc::new(on_change);
    let current = value.clone();
    let border = with_alpha(t.studio_border, 0.8);
    let bg = t.studio_bg;
    let fg = t.foreground;
    let label_color = t.muted_foreground;
    let trigger = {
        let base = div().size(px(size_px)).rounded(px(10.)).border_1().flex().items_center().justify_center().cursor_pointer();
        match value {
            Some(c) => base.bg(charts::hex(&c)).border_color(charts::hex(&c)),
            None => base.bg(tw("gray-500")).border_color(border).child(gpui::svg().path("icons/x.svg").size(px((size_px * 0.66).max(8.))).text_color(gpui::white())),
        }
    };
    let custom_id = rexa_ui::popup::sub_id(&id.clone().into(), current.as_deref().unwrap_or("custom-tint"));
    let grid_width = 7. * 16. + 6. * 4.;
    Popover::new(id)
        .w(None)
        .align(rexa_ui::Align::Start)
        .side_offset(6.)
        .p(6.)
        .trigger(trigger)
        .content(move |ctl, window, cx| {
            let custom = window.use_keyed_state(custom_id.clone(), cx, |window, cx| {
                InputState::new(window, cx).placeholder("#RRGGBB").default_value(current.clone().unwrap_or_default())
            });
            let mut grid = div().bg(bg).flex().flex_wrap().w(px(grid_width)).gap_1();
            let (oc, ctl2) = (on_change.clone(), ctl.clone());
            grid = grid.child(
                div()
                    .id("tint-none")
                    .size_4()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if current.is_none() { with_alpha(fg, 0.8) } else { gpui::transparent_black() })
                    .bg(tw("gray-600"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(gpui::svg().path("icons/x.svg").size(px(10.)).text_color(gpui::white()))
                    .on_click(move |_, w, cx| {
                        oc(None, cx);
                        ctl2.close(w, cx);
                    }),
            );
            for c in TINT_COLORS {
                let sel = current.as_deref() == Some(*c);
                let (oc, ctl2) = (on_change.clone(), ctl.clone());
                grid = grid.child(
                    div()
                        .id(SharedString::from(format!("tint-{c}")))
                        .size_4()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(if sel { with_alpha(fg, 0.8) } else { gpui::transparent_black() })
                        .bg(charts::hex(c))
                        .cursor_pointer()
                        .on_click(move |_, w, cx| {
                            oc(Some(c.to_string()), cx);
                            ctl2.close(w, cx);
                        }),
                );
            }
            let oc = on_change.clone();
            let ctl = ctl.clone();
            let custom_input = custom.clone();
            let apply = move |window: &mut Window, cx: &mut App| {
                let value = custom.read(cx).value();
                let value = value.trim();
                let hex = value.strip_prefix('#').unwrap_or(value);
                if hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    oc(Some(format!("#{}", hex.to_ascii_lowercase())), cx);
                    ctl.close(window, cx);
                } else {
                    rexa_ui::toast::error("Enter a six-digit hex color.", cx);
                }
            };
            div().id("tint-options").flex().flex_col().gap_2().w(px(grid_width))
                .capture_action({
                    let apply = apply.clone();
                    move |_: &Enter, window, cx| {
                        apply(window, cx);
                        cx.stop_propagation();
                    }
                })
                .child(grid)
                .child(div().tw_text_xs().text_color(label_color).child("Custom color"))
                .child(div().flex().items_center().gap_1()
                    .child(div().min_w_0().flex_1().child(TextInput::new(&custom_input).h(24.)))
                    .child(Button::new("apply-custom-tint").ghost().size(ButtonSize::IconSm).icon(IconName::Check)
                        .on_click(move |_, window, cx| apply(window, cx))))
        })
        .into_any_element()
}

/// Default preview data the Set Widget sheet shows before a query runs.
fn preview_sample(kind: &str) -> QueryResult {
    use rexa_drivers::Cell as C;
    let mk = |cols: &[&str], rows: Vec<Vec<String>>| QueryResult { columns: cols.iter().map(|c| c.to_string()).collect(), rows: rows.into_iter().map(|r| r.into_iter().map(C::Text).collect()).collect(), ..Default::default() };
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let pairs = |vals: &[f64]| vals.iter().enumerate().map(|(i, v)| vec![months[i].to_string(), v.to_string()]).collect::<Vec<_>>();
    match kind {
        "metric" => mk(&["value"], vec![vec!["1234".into()]]),
        "table" => mk(&["id", "name", "status"], vec![vec!["1".into(), "Alpha".into(), "active".into()], vec!["2".into(), "Beta".into(), "pending".into()], vec!["3".into(), "Gamma".into(), "active".into()]]),
        "pie-chart" => mk(&["label", "value"], [("Category A", 30), ("Category B", 22), ("Category C", 20), ("Category D", 18), ("Category E", 10)].iter().map(|(l, v)| vec![l.to_string(), v.to_string()]).collect()),
        "sparkline" => mk(&["label", "value"], pairs(&[38., 52., 47., 81., 64., 93., 76., 87.])),
        "p-chart-2" | "p-chart-12" => mk(&["label", "desktop", "mobile"], [(120, 80), (250, 200), (230, 120), (70, 190), (209, 130), (210, 140)].iter().enumerate().map(|(i, (a, b))| vec![months[i].to_string(), a.to_string(), b.to_string()]).collect()),
        k if is_area_like(k) => mk(&["label", "products", "baseline"], [(10., 14.), (13., 18.), (12., 16.), (7., 12.), (11., 14.), (10.5, 14.2), (12.2, 16.4), (11.3, 15.2)].iter().enumerate().map(|(i, (a, b))| vec![months[i].to_string(), a.to_string(), b.to_string()]).collect()),
        "progress" => mk(&["value", "target"], vec![vec!["64".into(), "100".into()]]),
        "text" | "map" => mk(&["name"], vec![]),
        _ => mk(&["label", "value"], pairs(&[62., 95., 78., 24., 68., 70., 88., 82., 64., 100., 85., 106.])),
    }
}

/// `h-8 gap-1.5 px-3 text-xs` outline buttons of DashboardHeader.
fn header_button(id: &'static str, icon: AnyElement, label: &str, disabled: bool, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Button {
    Button::new(id).outline().disabled(disabled).child(div().flex().items_center().gap(px(6.)).tw_text_xs().child(icon).child(label.to_string())).on_click(move |_, w, cx| on_click(w, cx))
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        if !self.found {
            return div().flex_1().size_full().flex().items_center().justify_center().bg(t.studio_bg).text_color(t.muted_foreground).child("Open or create a dashboard from the sidebar.").into_any_element();
        }
        let this = cx.entity().downgrade();
        let fg = t.foreground;

        // Table widgets bound to a table embed the real table editor (toolbar + grid).
        for w in &self.widgets {
            if s(w, "widgetType") == "table" && !s(w, "tableName").is_empty() && s(w, "query").trim().is_empty() {
                let id = s(w, "id").to_string();
                if !self.tables.contains_key(&id) {
                    let schema = if s(w, "schema").is_empty() { self.default_schema() } else { s(w, "schema").to_string() };
                    if let Some(v) = Registry::build_tab(&TabSpec::Table { schema, table: s(w, "tableName").to_string() }, self.session.clone(), window, cx) {
                        self.tables.insert(id, v);
                    }
                }
            }
        }

        // ---- DashboardHeader ----
        let (r, l) = (this.clone(), this.clone());
        let spin = self.refreshing;
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(with_alpha(t.border, 0.6))
            .px_5()
            .py_3()
            .child(header_button("dash-refresh", gpui::svg().path("icons/refresh-cw.svg").size(px(14.)).text_color(fg).into_any_element(), if spin { "Refreshing..." } else { "Refresh" }, spin, move |_, cx| {
                r.update(cx, |this, cx| this.refresh(cx)).ok();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(header_button(
                        "dash-lock",
                        gpui::svg().path(if self.locked { "icons/lock.svg" } else { "icons/lock-open.svg" }).size(px(14.)).text_color(fg).into_any_element(),
                        if self.locked { "Locked" } else { "Unlock" },
                        false,
                        move |_, cx| {
                            l.update(cx, |this, cx| this.toggle_lock(cx)).ok();
                        },
                    ))
                    .child(
                        Button::new("dash-ai")
                            .outline()
                            .child(div().tw_text_xs().child("Edit With AI"))
                            .on_click(move |_, _, cx| {
                                rexa_core::emit_studio(rexa_core::StudioEvent::OpenTab(TabSpec::View { view: "ai-chat".into(), params: Value::Null }), cx);
                            }),
                    ),
            );

        // ---- canvas ----
        let max_x = self.widgets.iter().map(|w| n(w, "x") + n(w, "width")).fold(0., f32::max);
        let max_y = self.widgets.iter().map(|w| n(w, "y") + n(w, "height")).fold(0., f32::max);
        let bounds_cell = self.canvas_bounds.clone();
        let mut inner = div()
            .id("dashboard-canvas-inner")
            .relative()
            .min_w_full()
            .min_h_full()
            .w(px(max_x))
            .h(px(max_y))
            .child(canvas(move |b, _, _| bounds_cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::canvas_down));

        if self.widgets.is_empty() && self.draft.is_none() {
            inner = inner.child(
                div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().text_center().child(
                    div().child(div().tw_text_sm().text_color(t.muted_foreground).child("Empty dashboard canvas")).child(div().tw_text_xs().mt_1().text_color(with_alpha(t.muted_foreground, 0.7)).child("Click and drag to draw your first widget.")),
                ),
            );
        }

        for w in self.widgets.clone() {
            let id = s(&w, "id").to_string();
            let tr = self.transform.as_ref().filter(|tr| tr.id == id);
            let (mut x, mut y, mut ww, mut hh) = (n(&w, "x"), n(&w, "y"), n(&w, "width"), n(&w, "height"));
            if let Some(tr) = tr {
                match tr.mode {
                    Mode::Move => {
                        x += tr.delta.0;
                        y += tr.delta.1;
                    }
                    Mode::Resize => {
                        ww = (tr.init.2 + tr.delta.0).max(MIN_SIZE);
                        hh = (tr.init.3 + tr.delta.1).max(MIN_SIZE);
                    }
                }
            }
            let active = tr.is_some();
            let kind = s(&w, "widgetType").to_string();
            let tinted = kind == "metric" && tint(&w, None).is_some();
            let body = if kind == "empty" {
                let (open, oid) = (this.clone(), id.clone());
                div()
                    .id(SharedString::from(format!("empty-{id}")))
                    .size_full()
                    .rounded(px(4.))
                    .border_1()
                    .border_dashed()
                    .border_color(with_alpha(t.studio_border, 0.7))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tw_text_xs()
                    .text_color(t.muted_foreground)
                    .cursor_pointer()
                    .hover(|s| s.text_color(fg).border_color(t.studio_border))
                    .child("Click to set widget")
                    .on_click(move |_, window, cx| {
                        let oid = oid.clone();
                        open.update(cx, |this, cx| this.open_config(&oid, window, cx)).ok();
                    })
                    .into_any_element()
            } else {
                widget_body(&w, self.runs.get(&id), self.tables.get(&id).cloned(), &t)
            };
            let (mv, rs) = (id.clone(), id.clone());
            let card = div()
                .id(SharedString::from(format!("card-{id}")))
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(4.))
                .tw_text_sm()
                .text_color(t.foreground)
                .when(!tinted, |d| d.bg(with_alpha(t.var_or("--secondary", t.muted), 0.4)).p_3())
                .child(body)
                .child(div().id(SharedString::from(format!("move-{id}"))).absolute().top_0().left_0().right_0().h_3().cursor_move().on_mouse_down(MouseButton::Left, cx.listener(move |this, e, _, cx| this.begin_transform(&mv, Mode::Move, e, cx))))
                .child(
                    div()
                        .id(SharedString::from(format!("resize-{id}")))
                        .absolute()
                        .right_1()
                        .bottom_1()
                        .size_3()
                        .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e, _, cx| this.begin_transform(&rs, Mode::Resize, e, cx)))
                        .child(div().size_full().border_r_1().border_b_1().border_color(with_alpha(t.studio_border, 0.8))),
                );
            let (ed, rm, eid, rid) = (this.clone(), this.clone(), id.clone(), id.clone());
            let menu = ContextMenu::new(SharedString::from(format!("ctx-{id}")))
                .menu(move |m, _, _| {
                    let (ed, rm, eid, rid) = (ed.clone(), rm.clone(), eid.clone(), rid.clone());
                    m.item(MenuItem::new("Edit").on_select(move |window, cx| {
                        ed.update(cx, |this, cx| this.open_config(&eid, window, cx)).ok();
                    }))
                    .item(MenuItem::new("Remove").destructive().on_select(move |_, cx| {
                        rm.update(cx, |this, cx| this.remove(&rid, cx)).ok();
                    }))
                })
                .size_full()
                .child(card);
            let ring = if active { with_alpha(tw("blue-500"), 0.6) } else { with_alpha(fg, 0.1) };
            inner = inner.child(
                div()
                    .absolute()
                    .left(px(x + GUTTER / 2.))
                    .top(px(y + GUTTER / 2.))
                    .w(px((ww - GUTTER).max(0.)))
                    .h(px((hh - GUTTER).max(0.)))
                    .when(active, |d| d.shadow(vec![gpui::BoxShadow { color: gpui::hsla(0., 0., 0., 0.35), offset: gpui::point(px(0.), px(8.)), blur_radius: px(32.), spread_radius: px(0.), inset: false }]))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(menu)
                    // Card's `ring-1 ring-foreground/10` is drawn outside the box.
                    .child(div().absolute().top(px(-1.)).left(px(-1.)).right(px(-1.)).bottom(px(-1.)).rounded(px(5.)).border_1().border_color(ring)),
            );
        }
        if let Some((_, (x, y, w, h))) = self.draft {
            inner = inner.child(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).border_2().border_color(tw("blue-500")).bg(with_alpha(tw("blue-500"), 0.1)));
        }

        let open = self.render_config(cx).is_some();
        rexa_ui::sheet_dock::sync(cx, open, 420., |this, _, cx| this.render_config(cx));
        let sheet: Option<AnyElement> = None;
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(header)
            .child(div().id("dashboard-canvas").relative().flex_1().min_h_0().w_full().bg(with_alpha(t.background, 0.2)).overflow_scroll().child(inner))
            .children(sheet)
            .into_any_element()
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-dashboard", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        if view != "dashboard" {
            return None;
        }
        let params = params.clone();
        Some(Into::<AnyView>::into(cx.new(|cx| Dashboard::new(&params, session, window, cx))))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexa_drivers::{Driver, Kind, TableRef};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A driver without an enforced read-only mode (like SQL Server's).
    #[derive(Default)]
    struct NoReadOnly {
        wrote: AtomicBool,
    }
    #[async_trait::async_trait]
    impl Driver for NoReadOnly {
        fn kind(&self) -> Kind {
            Kind::MsSql
        }
        async fn schemas(&self) -> anyhow::Result<Vec<String>> {
            Ok(vec![])
        }
        async fn tables(&self, _: &str) -> anyhow::Result<Vec<TableRef>> {
            Ok(vec![])
        }
        async fn execute(&self, _: &str, _: usize) -> anyhow::Result<QueryResult> {
            self.wrote.store(true, Ordering::SeqCst);
            Ok(QueryResult::default())
        }
        async fn table_structure(&self, _: &TableRef) -> anyhow::Result<Vec<rexa_drivers::ColumnDetail>> {
            Ok(vec![])
        }
    }

    #[tokio::test]
    async fn widget_queries_fail_closed_without_read_only_support() {
        let driver = Arc::new(NoReadOnly::default());
        let sql = "SELECT 1; DELETE FROM customers".to_string();
        assert_eq!(lint_sql(&sql), None);
        assert!(run_widget_query(driver.clone(), sql).await.is_err());
        assert!(!driver.wrote.load(Ordering::SeqCst), "widget SQL reached the writable execute()");
    }

    #[test]
    fn legacy_query_widgets_are_migrated() {
        let mut widgets = json!([
            { "id": "a", "widgetType": "query", "title": "Q", "query": "SELECT 1", "x": 0, "y": 0, "width": 8, "height": 6 },
            { "id": "b", "widgetType": "metric", "title": "M", "query": "SELECT 2", "x": 400, "y": 40, "width": 410, "height": 200, "content": "{}" },
            { "id": "c", "tableName": "users" }
        ]);
        normalize_widgets(&mut widgets);
        let w = widgets.as_array().unwrap();
        assert_eq!(s(&w[0], "widgetType"), "table");
        assert_eq!(s(&w[0], "query"), "SELECT 1");
        assert_eq!((n(&w[0], "x"), n(&w[0], "y"), n(&w[0], "width"), n(&w[0], "height")), (40., 40., 400., 240.));
        assert_eq!(s(&w[1], "widgetType"), "metric");
        assert_eq!((n(&w[1], "x"), n(&w[1], "width"), n(&w[1], "height")), (400., 400., 200.));
        assert_eq!(s(&w[1], "content"), "{}");
        assert_eq!(s(&w[2], "widgetType"), "table");
        assert_eq!(s(&w[2], "title"), "Widget 3");
        assert_eq!((n(&w[2], "x"), n(&w[2], "y")), (40., 320.));
        let mut garbage = json!("nope");
        normalize_widgets(&mut garbage);
        assert_eq!(garbage, json!([]));
    }

    #[test]
    fn unplaced_agent_widgets_get_a_layout() {
        let mut widgets = json!([{ "id": "t", "widgetType": "table" }, { "id": "a", "widgetType": "metric" }, { "id": "b", "widgetType": "metric" }]);
        normalize_widgets(&mut widgets);
        let placed: Vec<_> = widgets.as_array().unwrap().iter().map(|w| (s(w, "id"), n(w, "x"), n(w, "y"), n(w, "width"))).collect();
        assert_eq!(placed, [("a", 40., 40., 480.), ("b", 520., 40., 480.), ("t", 40., 200., 960.)]);
    }

    #[test]
    fn numeric_labels_are_not_plotted() {
        let cell = |v: &str| rexa_drivers::Cell::Text(v.into());
        let r = QueryResult { columns: vec!["year".into(), "n".into()], rows: vec![vec![cell("2024"), cell("7")], vec![cell("2025"), cell("9")]], ..Default::default() };
        assert_eq!(simple_points(&r, false, 50), [("2024".to_string(), 7.), ("2025".to_string(), 9.)]);
        assert_eq!(multi_points(&r, 3, 50), (vec!["2024".into(), "2025".into()], vec![("n".into(), vec![7., 9.])]));
    }

    #[test]
    fn generated_table_queries() {
        assert!(is_generated_query("SELECT 1;", "orders"));
        assert!(is_generated_query("SELECT * FROM orders LIMIT 100", "orders"));
        assert!(is_generated_query("SELECT * FROM table LIMIT 100", "orders"));
        assert!(!is_generated_query("SELECT * FROM users LIMIT 100", "orders"));
        assert!(!is_generated_query("SELECT id FROM orders", "orders"));
    }

    #[test]
    fn lint() {
        assert_eq!(lint_sql(""), Some("Query cannot be empty."));
        assert_eq!(lint_sql("update x"), Some("Query must include a SELECT statement."));
        assert_eq!(lint_sql("select ('a"), Some("Unclosed single quote in SQL query."));
        assert_eq!(lint_sql("SELECT COUNT(*) AS value FROM session"), None);
    }
    #[test]
    fn template() {
        let r = QueryResult { columns: vec!["name".into()], rows: vec![vec![rexa_drivers::Cell::Text("Bob".into())]], ..Default::default() };
        assert_eq!(render_template("Hi {{name}} {{x}}", Some(&r)), "Hi Bob {{x}}");
    }
    #[test]
    fn snapping() {
        assert_eq!(snap_pos(-30.), 0.);
        assert_eq!(snap_size(50.), MIN_SIZE);
        assert_eq!(snap_size(410.), 400.);
        assert_eq!(random_id().len(), 8);
    }
    #[test]
    fn labels() {
        assert_eq!(series_label("tokens_input"), "Tokens Input");
    }
}
