//! Port of components/studio/notes/notes-view.tsx and note-widget.tsx
//! (+ lib/studio/note-utils.ts). Notes live in `note_state.notes_json` per
//! connection: `{ id, name, content, folderId, createdAt, updatedAt, widgets }`,
//! where `content` is Markdown with `[[widget:<id>]]` embeds.
//!
//! The note is a single column (`max-w-3xl`) of click-to-edit Markdown blocks
//! and live widget cards, a between-block "+" inserter, the dashed composer at
//! the bottom with the `/` widget menu, the "Add widget to note" picker and the
//! "Edit widget" dialog.

use crate::charts::{self, Cartesian, CursorKind, Curve, Domain, Marks, Pattern, Series, Ticks, TipStyle, TipTokens};
use crate::dashboard::{run_widget_query, s, to_num, RunState};
use gpui::{div, img, prelude::*, px, AnyElement, AnyView, App, AppContext, Context, Entity, Focusable, FontWeight, Hsla, SharedString, Subscription, Window};
use gpui_component::input::{Enter, Escape, InputEvent, InputState, MoveDown, MoveUp, TextareaState};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, Dialog, IconName, Kbd, Select, SelectOption, TextArea, TextInput, Tooltip, Tw};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};

const PALETTE: &[&str] = &["#6366f1", "#22c55e", "#f59e0b", "#ef4444", "#06b6d4", "#a855f7", "#ec4899"];

const NOTE_WIDGET_TYPES: &[(&str, &str)] = &[
    ("metric", "Metric"),
    ("table", "Table"),
    ("bar-chart", "Bar chart"),
    ("p-chart-1", "Bar chart (Grid)"),
    ("p-chart-2", "Bar chart (Grouped)"),
    ("p-chart-3", "Bar chart (Striped)"),
    ("p-chart-4", "Bar chart (Dotted)"),
    ("p-chart-12", "Bar chart (Horizontal)"),
    ("p-chart-19", "Bar chart (Metric)"),
    ("p-chart-21", "Bar chart (Stacked)"),
    ("p-chart-20", "Dot matrix"),
    ("area-chart", "Area chart"),
    ("p-chart-13", "Area chart (Gradient)"),
    ("p-chart-14", "Area chart (Stacked)"),
    ("p-chart-15", "Area chart (Step)"),
    ("p-chart-17", "Line + area (Forecast)"),
    ("p-chart-18", "Area chart (Crosshatch)"),
    ("pie-chart", "Pie chart"),
    ("sparkline", "Sparkline"),
    ("progress", "Progress"),
    ("text", "Text"),
    ("image", "Image"),
    ("gif", "GIF"),
];

/// `NOTE_SLASH_COMMANDS`: key, label, description, action, glyph paths (24×24, stroke 1.8).
const SLASH: &[(&str, &str, &str, &str, &str)] = &[
    ("metric", "Metric", "Big number from a query", "metric", "<path d='M9 3 7 21M17 3l-2 18M4 8.5h17M3 15.5h17'/>"),
    ("table", "Table", "Live query results grid", "table", "<rect x='3' y='3' width='18' height='18' rx='2'/><path d='M3 9h18M9 21V9'/>"),
    ("bar", "Bar chart", "Label + value bars", "bar-chart", "<path d='M4 20V10M10 20V4M16 20v-7M22 20H2'/>"),
    ("area", "Area chart", "Trend over labels", "area-chart", "<path d='M2 20 9 12l4 3 7-9'/><path d='M2 20h20'/>"),
    ("pie", "Pie chart", "Share of total", "pie-chart", "<circle cx='12' cy='12' r='9'/><path d='M12 3a9 9 0 0 1 9 9h-9z'/>"),
    ("sparkline", "Sparkline", "Tiny trend line", "sparkline", "<path d='M2 14l4-6 4 4 5-8 4 4 3-2'/>"),
    ("progress", "Progress", "0–100 value bar", "progress", "<path d='M4 17a8 8 0 0 1 16 0'/><path d='M12 17l4.5-5.5'/>"),
    ("text", "Text", "Static note with {{fields}}", "text", "<path d='M5 6V4h14v2M12 4v16M9 20h6'/>"),
    ("image", "Image", "Image from a URL", "image", "<rect x='3' y='3' width='18' height='18' rx='2'/><circle cx='9' cy='9' r='2'/><path d='m21 15-3.5-3.5a1.5 1.5 0 0 0-2 0L6 21'/>"),
    ("gif", "GIF", "Animated GIF from a URL", "gif", "<rect x='3' y='3' width='18' height='18' rx='2'/><path d='M7 15V9h2.5a1.5 1.5 0 0 1 0 3H7m5-3v6m4-6v6m0-6h2.5a1.5 1.5 0 0 1 0 3H16'/>"),
    ("hbar", "Horizontal bars", "Label + value bars, sideways", "p-chart-12", "<path d='M4 6h10M4 12h14M4 18h8M20 20H2'/>"),
    ("dots", "Dot matrix", "Values as dot grids", "p-chart-20", "<circle cx='6' cy='6' r='1.4'/><circle cx='12' cy='6' r='1.4'/><circle cx='18' cy='6' r='1.4'/><circle cx='6' cy='12' r='1.4'/><circle cx='12' cy='12' r='1.4'/><circle cx='18' cy='12' r='1.4'/><circle cx='6' cy='18' r='1.4'/><circle cx='12' cy='18' r='1.4'/>"),
    ("stacked", "Stacked bars", "Stacked multi-series bars", "p-chart-21", "<path d='M4 20V12M10 20V7M16 20v-4M22 20H2'/><path d='M4 12V9M10 7V4M16 16v-3'/>"),
    ("grouped", "Grouped bars", "Side-by-side bar groups", "p-chart-2", "<path d='M5 20v-6M9 20V8M15 20v-6M19 20V8M3 20h18'/>"),
    ("gradient", "Gradient area", "Area chart with gradient", "p-chart-13", "<path d='M2 20 9 12l4 3 7-9'/><path d='M2 20h20'/>"),
    ("step", "Step area", "Stepped area trend", "p-chart-15", "<path d='M2 18h6v-6h6V6h6'/><path d='M2 20h20'/>"),
    ("forecast", "Forecast line", "Line + area forecast", "p-chart-17", "<path d='M2 16 8 10l3 3 6-7'/><path d='M14 6h5v5'/>"),
    ("widget", "Widget from dashboard", "Clone an existing widget", "picker", "<rect x='3' y='3' width='7' height='7' rx='1.5'/><rect x='14' y='3' width='7' height='7' rx='1.5'/><rect x='3' y='14' width='7' height='7' rx='1.5'/><rect x='14' y='14' width='7' height='7' rx='1.5'/>"),
];

fn is_content_type(t: &str) -> bool {
    matches!(t, "text" | "image" | "gif")
}
fn placeholder_for(t: &str) -> &'static str {
    match t {
        "text" => "Static text…",
        "image" | "gif" => "Image URL…",
        _ => "SELECT …",
    }
}

// ---- persistence ------------------------------------------------------------------

fn open_db() -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(rexa_store::Store::database_path(), OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS note_state (connection_id INTEGER PRIMARY KEY, notes_json TEXT NOT NULL DEFAULT '[]', updated_at INTEGER NOT NULL DEFAULT 0);")?;
    Ok(db)
}
fn timestamp() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
fn load_notes(db: &Connection, connection_id: i64) -> Vec<Value> {
    let raw: Option<String> = db.query_row("SELECT notes_json FROM note_state WHERE connection_id = ?1", [connection_id], |r| r.get(0)).optional().ok().flatten();
    raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}
fn store_notes(db: &Connection, connection_id: i64, notes: &[Value]) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO note_state(connection_id, notes_json, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(connection_id) DO UPDATE SET notes_json = excluded.notes_json, updated_at = excluded.updated_at",
        (connection_id, serde_json::to_string(notes).unwrap_or_else(|_| "[]".into()), timestamp()),
    )?;
    Ok(())
}

/// Read-modify-write one note. Never resurrects a note deleted from the sidebar.
fn update_note(connection_id: i64, note_id: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>)) -> rusqlite::Result<Option<Value>> {
    let db = open_db()?;
    let tx = db.unchecked_transaction()?;
    let mut notes = load_notes(&tx, connection_id);
    let Some(note) = notes.iter_mut().find(|n| n.get("id").and_then(Value::as_str) == Some(note_id)).and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    f(note);
    note.insert("updatedAt".into(), json!(timestamp()));
    let out = Value::Object(note.clone());
    store_notes(&tx, connection_id, &notes)?;
    tx.commit()?;
    Ok(Some(out))
}

fn find_note(connection_id: i64, note_id: &str) -> Option<Value> {
    let db = open_db().ok()?;
    load_notes(&db, connection_id).into_iter().find(|n| n.get("id").and_then(Value::as_str) == Some(note_id))
}

fn create_note(connection_id: i64, note_id: &str, name: &str) -> rusqlite::Result<Value> {
    let db = open_db()?;
    let tx = db.unchecked_transaction()?;
    let mut notes = load_notes(&tx, connection_id);
    let now = timestamp();
    let note = json!({ "id": note_id, "name": if name.trim().is_empty() { "Untitled note" } else { name.trim() }, "content": "", "folderId": null, "createdAt": now, "updatedAt": now, "widgets": [] });
    if !notes.iter().any(|n| n.get("id").and_then(Value::as_str) == Some(note_id)) {
        notes.push(note.clone());
        store_notes(&tx, connection_id, &notes)?;
    }
    tx.commit()?;
    Ok(note)
}

/// `newNoteId`.
fn new_id() -> String {
    crate::dashboard::random_id()
}

// ---- content model -----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Md { text: String, start: usize, end: usize },
    Widget { id: String, start: usize, end: usize },
}
impl Part {
    fn start(&self) -> usize {
        match self {
            Part::Md { start, .. } | Part::Widget { start, .. } => *start,
        }
    }
    fn end(&self) -> usize {
        match self {
            Part::Md { end, .. } | Part::Widget { end, .. } => *end,
        }
    }
}

/// `splitContent`: Markdown runs and `[[widget:id]]` embeds with source ranges.
fn split_content(md: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut last = 0;
    let mut i = 0;
    while let Some(pos) = md[i..].find("[[widget:") {
        let at = i + pos;
        let id_start = at + "[[widget:".len();
        let id_len = md[id_start..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').map(char::len_utf8).sum::<usize>();
        let close = id_start + id_len;
        if id_len > 0 && md[close..].starts_with("]]") {
            if at > last {
                out.push(Part::Md { text: md[last..at].to_string(), start: last, end: at });
            }
            out.push(Part::Widget { id: md[id_start..close].to_string(), start: at, end: close + 2 });
            last = close + 2;
            i = last;
        } else {
            i = id_start;
        }
    }
    if last < md.len() {
        out.push(Part::Md { text: md[last..].to_string(), start: last, end: md.len() });
    }
    out
}

/// Map a byte offset of `old` into `new`, where `new` differs from `old` by one
/// contiguous replaced range. `None` when the offset fell inside that range.
fn relocate_offset(old: &str, new: &str, offset: usize) -> Option<usize> {
    if old == new {
        return Some(offset);
    }
    let (o, n) = (old.as_bytes(), new.as_bytes());
    let prefix = o.iter().zip(n).take_while(|(a, b)| a == b).count();
    let max_suffix = o.len().min(n.len()) - prefix;
    let suffix = o.iter().rev().zip(n.iter().rev()).take(max_suffix).take_while(|(a, b)| a == b).count();
    if offset <= prefix {
        Some(offset)
    } else if offset >= o.len() - suffix {
        Some(offset + n.len() - o.len())
    } else {
        None
    }
}

/// The index of the Markdown block `text` that started at `start` in `old`,
/// after `old` became `new` (falls back to the only block with that text).
fn locate_block(old: &str, new: &str, start: Option<usize>, text: &str) -> Option<usize> {
    let parts = split_content(new);
    let is_block = |p: &Part| matches!(p, Part::Md { text: t, .. } if t == text);
    if let Some(start) = start.and_then(|s| relocate_offset(old, new, s)) {
        if let Some(ix) = parts.iter().position(|p| p.start() == start && is_block(p)) {
            return Some(ix);
        }
    }
    let mut matches = parts.iter().enumerate().filter(|(_, p)| is_block(p));
    match (matches.next(), matches.next()) {
        (Some((ix, _)), None) => Some(ix),
        _ => None,
    }
}

/// A widget command token at the end of the text before the caret.
fn slash_token(text: &str) -> Option<(usize, String)> {
    let bytes = text.as_bytes();
    let mut i = bytes.len();
    while i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'-') {
        i -= 1;
    }
    if i == 0 || bytes[i - 1] != b'/' {
        return None;
    }
    let slash = i - 1;
    if slash > 0 && !bytes[slash - 1].is_ascii_whitespace() {
        return None;
    }
    Some((slash, text[i..].to_lowercase()))
}

fn collapse_blank_lines(s: &str) -> String {
    let mut out = s.to_string();
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out
}

// ---- note widget (note-widget.tsx) ---------------------------------------------------

fn effective_query(w: &Value) -> String {
    let q = s(w, "query").trim();
    if !q.is_empty() {
        return q.to_string();
    }
    let table = s(w, "tableName");
    if !table.is_empty() {
        let r = if s(w, "schema").is_empty() { format!("\"{table}\"") } else { format!("\"{}\".\"{table}\"", s(w, "schema")) };
        return format!("SELECT * FROM {r} LIMIT 50;");
    }
    String::new()
}
fn needs_query(t: &str) -> bool {
    !matches!(t, "text" | "image" | "gif" | "map" | "empty")
}

/// `formatValue`.
fn format_value(c: Option<&rexa_drivers::Cell>) -> String {
    match c {
        None | Some(rexa_drivers::Cell::Null) => "—".into(),
        Some(rexa_drivers::Cell::Text(t)) => match t.trim().parse::<f64>() {
            Ok(v) if v.fract() == 0. && v.abs() < 1e15 && !t.contains('e') => charts::format_number(v),
            Ok(v) if !t.trim().is_empty() => ((v * 100.).round() / 100.).to_string(),
            _ => t.clone(),
        },
    }
}

fn label_value_pairs(r: &rexa_drivers::QueryResult) -> Vec<(String, f64)> {
    if r.rows.is_empty() || r.columns.is_empty() {
        return vec![];
    }
    let num = (0..r.columns.len()).find(|&c| r.rows.iter().any(|row| to_num(row.get(c)).is_some())).unwrap_or(if r.columns.len() > 1 { 1 } else { 0 });
    r.rows.iter().take(12).map(|row| (row.first().and_then(|c| c.as_str()).unwrap_or("").to_string(), to_num(row.get(num)).unwrap_or(0.))).collect()
}

fn duo(r: &rexa_drivers::QueryResult) -> (Vec<String>, Vec<f64>, Vec<f64>, bool) {
    let nums: Vec<usize> = (0..r.columns.len()).filter(|&c| r.rows.iter().any(|row| to_num(row.get(c)).is_some())).collect();
    let a = nums.first().copied().unwrap_or(if r.columns.len() > 1 { 1 } else { 0 });
    let b = nums.get(1).copied().unwrap_or(a);
    let rows: Vec<_> = r.rows.iter().take(12).collect();
    (
        rows.iter().map(|row| row.first().and_then(|c| c.as_str()).unwrap_or("").to_string()).collect(),
        rows.iter().map(|row| to_num(row.get(a)).unwrap_or(0.)).collect(),
        rows.iter().map(|row| to_num(row.get(b)).unwrap_or(0.)).collect(),
        a == b,
    )
}

fn note_chart(labels: Vec<String>, series: Vec<Series>, marks: Marks, t: &rexa_ui::Tokens) -> Cartesian {
    // Plain recharts: CartesianGrid 3 3 @20% of #ccc, 11px ticks in #666, YAxis width 48,
    // default <Tooltip/> (white box).
    let tip = TipTokens { background: t.background, border: t.border, foreground: t.foreground, muted: t.muted_foreground };
    let mut c = Cartesian::new(labels, series, marks, tip, charts::hex("#666666"));
    c.margin = [5., 5., 5., 5.];
    c.grid = Some((with_alpha(charts::hex("#cccccc"), 0.2), true));
    c.tick_size = 11.;
    c.tick_format = false;
    c.ticks = Ticks::PreserveStartEnd(5.);
    c.y_axis = Some(48.);
    c.tooltip = TipStyle::Plain;
    c.cursor = CursorKind::Band(with_alpha(charts::hex("#cccccc"), 0.5));
    c
}

fn palette() -> Vec<Hsla> {
    PALETTE.iter().map(|c| charts::hex(c)).collect()
}

fn note_widget_body(w: &Value, st: Option<&RunState>, t: &rexa_ui::Tokens) -> AnyElement {
    let kind = s(w, "widgetType");
    let msg = |text: &str, color: Hsla| div().tw_text_sm().text_color(color).child(text.to_string()).into_any_element();
    if kind == "text" {
        let mut text = s(w, "content").to_string();
        if let Some(r) = st.and_then(|s| s.result.as_ref()).filter(|r| !r.rows.is_empty()) {
            text = crate::dashboard::render_template(&text, Some(r));
        }
        return div().tw_text_sm().line_height(px(22.75)).text_color(t.foreground).child(if text.is_empty() { "Empty text widget.".into() } else { text }).into_any_element();
    }
    if kind == "image" || kind == "gif" {
        let src = s(w, "content");
        if src.is_empty() {
            return msg("No image source.", t.muted_foreground);
        }
        return img(SharedString::from(src.to_string())).max_h(px(288.)).w_full().rounded(px(8.)).into_any_element();
    }
    match st {
        Some(st) if st.loading => return msg("Loading…", t.muted_foreground),
        Some(RunState { error: Some(e), .. }) => return msg(e, t.destructive),
        _ => {}
    }
    if effective_query(w).is_empty() {
        return msg("No query configured.", t.muted_foreground);
    }
    if kind == "map" || kind == "empty" {
        return msg("This widget type isn't supported in notes yet.", t.muted_foreground);
    }
    let Some(r) = st.and_then(|s| s.result.as_ref()).filter(|r| !r.rows.is_empty() && !r.columns.is_empty()) else {
        return msg("No rows returned.", t.muted_foreground);
    };
    let hover = st.map(|s| s.hover.clone()).unwrap_or_default();
    let pairs = label_value_pairs(r);
    let first_value = r.rows.first().and_then(|row| row.iter().find(|c| to_num(Some(c)).is_some()).or(row.first()));
    let pal = palette();
    let p0 = pal[0];
    let chart = |c: Cartesian, h: f32| div().h(px(h)).w_full().child(charts::cartesian(Rc::new(c), hover.clone())).into_any_element();
    let one = |values: Vec<f64>| vec![Series { label: "value".into(), color: p0, values }];
    let (labels, values): (Vec<String>, Vec<f64>) = pairs.iter().cloned().unzip();
    let bars = |pattern: Pattern| Marks::Bars { pattern, radius: 4., stroke: false, stacked: false, top_radius_only: true, gap_pct: 0.1, bar_size: None };
    let area = |curve: Curve, pattern: Pattern, dashed: bool| Marks::Area { curve, pattern, fill_opacity: 1., stroke_w: 2., dashed, stacked: false };
    match kind {
        "metric" => div()
            .py_2()
            .child(div().text_size(px(30.)).line_height(px(36.)).font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(rexa_ui::tight(format_value(first_value))))
            .when(r.columns.len() > 1 && r.rows.len() > 1, |d| d.child(div().mt_1().tw_text_xs().text_color(t.muted_foreground).child(format!("{} rows · {} columns", r.rows.len(), r.columns.len()))))
            .into_any_element(),
        "table" => div()
            .id("note-table")
            .max_h(px(288.))
            .overflow_scroll()
            .rounded(px(6.))
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .tw_text_xs()
                    .child(div().flex().bg(t.muted).border_b_1().border_color(t.border).children(r.columns.iter().map(|c| div().w(px(160.)).flex_shrink_0().px_2().py(px(6.)).font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(c.clone()))))
                    .children(r.rows.iter().take(50).map(|row| {
                        div()
                            .flex()
                            .border_b_1()
                            .border_color(with_alpha(t.border, 0.5))
                            .hover(|s| s.bg(rexa_ui::veil(0.02)))
                            .children(row.iter().map(|c| div().w(px(160.)).flex_shrink_0().max_w(px(192.)).truncate().px_2().py(px(6.)).text_color(t.foreground).child(format_value(Some(c)))))
                    })),
            )
            .into_any_element(),
        "pie-chart" => {
            let values: Vec<(String, f64, Hsla)> = pairs.iter().enumerate().map(|(i, p)| (p.0.clone(), p.1, pal[i % pal.len()])).collect();
            let tip = TipTokens { background: t.background, border: t.border, foreground: t.foreground, muted: t.muted_foreground };
            div().h_64().w_full().child(charts::pie(Rc::new(values), 48., 88., 2., TipStyle::Plain, tip, hover)).into_any_element()
        }
        "p-chart-12" => {
            let mut c = note_chart(labels, one(values), Marks::HBars { radius: 4. }, t);
            c.bar_colors = Some(pal);
            c.category_width = 96.;
            chart(c, 256.)
        }
        "p-chart-20" => {
            let max = pairs.iter().map(|p| p.1).fold(1., f64::max);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .py_1()
                .children(pairs.iter().enumerate().map(|(i, p)| {
                    let dots = ((p.1 / max) * 24.).round().max(1.) as usize;
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w_24().flex_shrink_0().truncate().tw_text_xs().text_color(t.muted_foreground).child(p.0.clone()))
                        .child(div().flex_1().flex().flex_wrap().gap_1().children((0..dots).map(|_| div().size_2().rounded_full().bg(pal[i % pal.len()]))))
                        .child(div().flex_shrink_0().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(charts::format_number(p.1)))
                }))
                .into_any_element()
        }
        "sparkline" => {
            let mut c = note_chart(labels, one(values), area(Curve::Monotone, Pattern::Solid, false), t);
            c.margin = [5., 5., 5., 5.];
            c.grid = None;
            c.ticks = Ticks::Hidden;
            c.y_axis = None;
            c.band = false;
            c.domain = Domain::ZeroNice;
            if let Marks::Area { ref mut fill_opacity, .. } = c.marks {
                *fill_opacity = 0.25;
            }
            chart(c, 96.)
        }
        "progress" => {
            let pct = to_num(first_value).unwrap_or(0.).clamp(0., 100.);
            div()
                .py_3()
                .child(div().mb_2().flex().items_baseline().justify_between().child(div().text_size(px(24.)).line_height(px(32.)).font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(format_value(first_value))).child(div().tw_text_xs().text_color(t.muted_foreground).child(format!("{pct:.0}%"))))
                .child(div().h(px(10.)).w_full().overflow_hidden().rounded_full().bg(t.muted).child(div().h_full().rounded_full().bg(tw("indigo-500")).w(gpui::relative(pct as f32 / 100.))))
                .into_any_element()
        }
        "p-chart-1" => {
            let mut c = note_chart(labels, one(values), bars(Pattern::Solid), t);
            c.grid = Some((with_alpha(charts::hex("#cccccc"), 0.55), true));
            c.bar_colors = Some(pal);
            chart(c, 256.)
        }
        "p-chart-2" | "p-chart-21" => {
            let (labels, a, b, single) = duo(r);
            let mut series = vec![Series { label: "a".into(), color: pal[0], values: a }];
            if !single {
                series.push(Series { label: "b".into(), color: pal[1], values: b });
            }
            let stacked = kind == "p-chart-21";
            let c = note_chart(labels, series, Marks::Bars { pattern: Pattern::Solid, radius: 4., stroke: false, stacked, top_radius_only: true, gap_pct: 0.1, bar_size: None }, t);
            chart(c, 256.)
        }
        "p-chart-3" | "p-chart-4" => {
            let mut c = note_chart(labels, one(values), bars(if kind == "p-chart-3" { Pattern::Stripe } else { Pattern::Dots }), t);
            c.bar_colors = Some(pal);
            chart(c, 256.)
        }
        "p-chart-19" => {
            let mut c = note_chart(labels, one(values), bars(Pattern::Solid), t);
            c.bar_colors = Some(pal);
            div()
                .w_full()
                .child(div().pb_1().text_size(px(24.)).line_height(px(32.)).font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(rexa_ui::tight(format_value(first_value))))
                .child(chart(c, 208.))
                .into_any_element()
        }
        "p-chart-13" => chart(note_chart(labels, one(values), area(Curve::Monotone, Pattern::Gradient(0.55, 0.08), false), t), 256.),
        "p-chart-14" => {
            let (labels, a, b, single) = duo(r);
            let mut series = vec![Series { label: "a".into(), color: pal[0], values: a }];
            if !single {
                series.push(Series { label: "b".into(), color: pal[1], values: b });
            }
            chart(note_chart(labels, series, Marks::Area { curve: Curve::Monotone, pattern: Pattern::Gradient(0.55, 0.08), fill_opacity: 1., stroke_w: 2., dashed: false, stacked: true }, t), 256.)
        }
        "p-chart-15" => chart(note_chart(labels, one(values), area(Curve::StepAfter, Pattern::Dots, true), t), 256.),
        "p-chart-17" => {
            let mut c = note_chart(labels, one(values), Marks::Area { curve: Curve::Natural, pattern: Pattern::Solid, fill_opacity: 0.12, stroke_w: 2.5, dashed: false, stacked: false }, t);
            c.band = false;
            chart(c, 256.)
        }
        "p-chart-18" => chart(note_chart(labels, one(values), area(Curve::Monotone, Pattern::Cross, false), t), 256.),
        "area-chart" => {
            let mut c = note_chart(labels, one(values), area(Curve::Monotone, Pattern::Solid, false), t);
            if let Marks::Area { ref mut fill_opacity, .. } = c.marks {
                *fill_opacity = 0.3;
            }
            c.band = false;
            chart(c, 256.)
        }
        _ => {
            let mut c = note_chart(labels, one(values), bars(Pattern::Solid), t);
            c.bar_colors = Some(pal);
            chart(c, 256.)
        }
    }
}

// ---- the view -------------------------------------------------------------------

enum Insert {
    End,
    At(usize),
    Draft { owner: String, offset: usize },
}

pub struct NoteEditor {
    session: Arc<Session>,
    connection_id: i64,
    note_id: String,
    note: Option<Value>,
    title: Entity<InputState>,
    title_focused: bool,
    composer: Entity<TextareaState>,
    editing: Option<(usize, Entity<TextareaState>)>,
    pending: Option<(usize, String, Entity<TextareaState>)>,
    slash: Option<(String, usize, String)>,
    slash_active: usize,
    slash_scroll: gpui::ScrollHandle,
    note_scroll: gpui::ScrollHandle,
    runs: HashMap<String, RunState>,
    insert: Insert,
    picker: Option<(String, Entity<InputState>, Entity<TextareaState>)>,
    editor: Option<(String, Entity<InputState>, String, Entity<TextareaState>)>,
    _subs: Vec<Subscription>,
}

impl NoteEditor {
    fn new(params: &Value, session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tab_id = params.get("baseId").and_then(Value::as_str).or_else(|| params.get("id").and_then(Value::as_str)).unwrap_or("note");
        let tab_id = tab_id.split("::pane::").next().unwrap_or(tab_id);
        let note_id = tab_id.strip_prefix("note-").or_else(|| tab_id.strip_prefix("note_")).unwrap_or(tab_id).to_string();
        let connection_id = session.connection.id;
        let mut note = find_note(connection_id, &note_id);
        if note.is_none() && params.get("create").and_then(Value::as_bool) == Some(true) {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("New Note");
            note = create_note(connection_id, &note_id, name).ok();
            rexa_core::emit_studio(rexa_core::StudioEvent::NotesChanged { connection_id }, cx);
        }
        let name = note.as_ref().map(|n| s(n, "name").to_string()).unwrap_or_default();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Untitled").default_value(name));
        let composer = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 25).placeholder("Write markdown…  ( / for widgets )"));
        let subs = vec![
            cx.subscribe_in(&title, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::PressEnter { secondary: true, .. } => {
                    this.commit_title(cx);
                    window.blur(cx);
                }
                InputEvent::Focus => {
                    this.title_focused = true;
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.title_focused = false;
                    this.commit_title(cx);
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&composer, window, |this, st, e: &InputEvent, window, cx| match e {
                InputEvent::Change => this.refresh_slash("composer", st, cx),
                InputEvent::PressEnter { secondary: true, .. } => this.append_composer(window, cx),
                InputEvent::Blur => this.dismiss_slash("composer", cx),
                _ => {}
            }),
        ];
        let mut this = Self {
            session,
            connection_id,
            note_id,
            note,
            title,
            title_focused: false,
            composer,
            editing: None,
            pending: None,
            slash: None,
            slash_active: 0,
            slash_scroll: gpui::ScrollHandle::new(),
            note_scroll: gpui::ScrollHandle::new(),
            runs: HashMap::new(),
            insert: Insert::End,
            picker: None,
            editor: None,
            _subs: subs,
        };
        this.run_all(cx);
        this
    }

    fn content(&self) -> String {
        self.note.as_ref().map(|n| s(n, "content").to_string()).unwrap_or_default()
    }
    fn widgets(&self) -> Vec<Value> {
        self.note.as_ref().and_then(|n| n.get("widgets")).and_then(Value::as_array).cloned().unwrap_or_default()
    }

    fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut serde_json::Map<String, Value>)) {
        match update_note(self.connection_id, &self.note_id, f) {
            Ok(Some(n)) => self.note = Some(n),
            Ok(None) => {}
            Err(e) => {
                rexa_ui::toast::error(format!("Could not save note: {e}"), cx);
            }
        }
        cx.notify();
    }

    fn set_content(&mut self, content: String, cx: &mut Context<Self>) {
        self.update(cx, |n| {
            n.insert("content".into(), json!(content));
        });
    }

    fn commit_title(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.note.as_ref() else { return };
        let current = s(note, "name").to_string();
        let next = self.title.read(cx).value().trim().to_string();
        if next.is_empty() || next == current {
            return;
        }
        self.update(cx, |n| {
            n.insert("name".into(), json!(next.clone()));
        });
        rexa_core::emit_studio(rexa_core::StudioEvent::RenameTab { tab: TabSpec::View { view: "note".into(), params: json!({ "id": format!("note-{}", self.note_id) }) }, title: next }, cx);
        rexa_core::emit_studio(rexa_core::StudioEvent::NotesChanged { connection_id: self.connection_id }, cx);
    }

    fn run_all(&mut self, cx: &mut Context<Self>) {
        for w in self.widgets() {
            self.run_widget(&w, cx);
        }
    }

    fn run_widget(&mut self, w: &Value, cx: &mut Context<Self>) {
        let id = s(w, "id").to_string();
        let q = effective_query(w);
        let st = self.runs.entry(id.clone()).or_default();
        if !needs_query(s(w, "widgetType")) && s(w, "widgetType") != "text" || q.is_empty() {
            st.loading = false;
            st.result = None;
            st.error = None;
            return;
        }
        st.loading = true;
        st.error = None;
        let driver = self.session.driver.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(run_widget_query(driver, q)).await;
            this.update(cx, |this, cx| {
                if let Some(st) = this.runs.get_mut(&id) {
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
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---- slash menu ----

    fn refresh_slash(&mut self, owner: &str, st: &Entity<TextareaState>, cx: &mut Context<Self>) {
        let input = st.read(cx);
        let text = input.value();
        let selection = input.selected_range();
        let token = if selection.is_empty() {
            text.get(..selection.end).and_then(slash_token)
        } else {
            None
        };
        if token.as_ref().map(|t| &t.1) != self.slash.as_ref().filter(|s| s.0 == owner).map(|s| &s.2) {
            self.slash_active = 0;
            self.slash_scroll.scroll_to_top_of_item(0);
        }
        self.slash = token.map(|(start, q)| (owner.to_string(), start, q));
        cx.notify();
    }

    fn dismiss_slash(&mut self, owner: &str, cx: &mut Context<Self>) {
        if self.slash.as_ref().is_some_and(|s| s.0 == owner) {
            self.slash = None;
            cx.notify();
        }
    }

    fn slash_rows(&self) -> Vec<usize> {
        let Some((_, _, q)) = &self.slash else { return vec![] };
        SLASH.iter().enumerate().filter(|(_, c)| c.0.starts_with(q.as_str()) || c.1.to_lowercase().contains(q.as_str()) || c.2.to_lowercase().contains(q.as_str())).map(|(i, _)| i).collect()
    }

    fn make_widget(kind: &str, title: &str) -> Value {
        json!({ "id": new_id(), "widgetType": kind, "title": if title.trim().is_empty() { "Untitled widget" } else { title.trim() }, "query": "", "content": "", "conditions": [], "x": 0, "y": 0, "width": 800, "height": 320 })
    }

    fn add_widget(&mut self, w: Value, cx: &mut Context<Self>) {
        let w2 = w.clone();
        self.update(cx, move |n| {
            let mut list = n.get("widgets").and_then(Value::as_array).cloned().unwrap_or_default();
            list.push(w2);
            n.insert("widgets".into(), Value::Array(list));
        });
        self.run_widget(&w, cx);
    }

    fn owner_state(&self, owner: &str) -> Option<Entity<TextareaState>> {
        match owner {
            "composer" => Some(self.composer.clone()),
            "pending" => self.pending.as_ref().map(|p| p.2.clone()),
            _ => self.editing.as_ref().and_then(|(ix, state)| {
                (owner.strip_prefix("block-").and_then(|ix| ix.parse::<usize>().ok()) == Some(*ix))
                    .then(|| state.clone())
            }),
        }
    }

    fn pick_slash(&mut self, cmd: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((owner, start, query)) = self.slash.take() else { return };
        cx.notify();
        let Some(state) = self.owner_state(&owner) else { return };
        let input = state.read(cx);
        let text = input.value();
        let selection = input.selected_range();
        let end = selection.end;
        if !selection.is_empty()
            || text.get(..end).and_then(slash_token) != Some((start, query))
        {
            return;
        }
        let (_, label, _, action, _) = SLASH[cmd];
        if action == "picker" {
            state.update(cx, |s, cx| {
                s.set_selected_range(start..end, cx);
                s.replace("", window, cx);
            });
            self.insert = Insert::Draft { owner, offset: start };
            self.open_picker(window, cx);
            return;
        }
        let w = Self::make_widget(action, label);
        self.add_widget(w.clone(), cx);
        let embed = format!("\n[[widget:{}]]\n", s(&w, "id"));
        self.replace_draft(&owner, &state, start..end, &embed, window, cx);
        self.open_editor(&w, window, cx);
    }

    fn replace_draft(
        &mut self,
        owner: &str,
        state: &Entity<TextareaState>,
        range: std::ops::Range<usize>,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if owner.starts_with("block-") {
            if let Some((ix, _)) = &self.editing {
                let mut text = state.read(cx).value().to_string();
                text.replace_range(range, replacement);
                self.commit_block(*ix, text, cx);
            }
        } else {
            state.update(cx, |s, cx| {
                s.set_selected_range(range, cx);
                s.replace(replacement.to_string(), window, cx);
            });
        }
    }

    fn handle_slash_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((owner, _, _)) = &self.slash else { return };
        if !self.owner_state(owner).is_some_and(|state| state.read(cx).focus_handle(cx).is_focused(window))
        {
            return;
        }
        let rows = self.slash_rows();
        match key {
            "escape" => self.slash = None,
            "up" | "down" if !rows.is_empty() => {
                self.slash_active = if key == "up" {
                    (self.slash_active + rows.len() - 1) % rows.len()
                } else {
                    (self.slash_active + 1) % rows.len()
                };
                self.slash_scroll.scroll_to_item(self.slash_active);
            }
            "enter" => {
                if let Some(&cmd) = rows.get(self.slash_active) {
                    self.pick_slash(cmd, window, cx);
                } else {
                    self.slash = None;
                    cx.notify();
                    return;
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- blocks ----

    fn commit_block(&mut self, ix: usize, text: String, cx: &mut Context<Self>) {
        let content = self.content();
        let parts = split_content(&content);
        let Some(p) = parts.get(ix) else { return };
        let next = format!("{}{}{}", &content[..p.start()], text, &content[p.end()..]);
        self.editing = None;
        self.set_content(next, cx);
    }

    /// Save the open block editor's draft when it differs from the block's text.
    /// The original silently dropped it whenever another block, the inserter or a
    /// widget action replaced the editor; Cancel / Esc remain the way to discard.
    fn flush_block_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((ix, st)) = self.editing.take() else { return false };
        let draft = st.read(cx).value().to_string();
        let unchanged = split_content(&self.content()).get(ix).is_some_and(|p| matches!(p, Part::Md { text, .. } if *text == draft));
        if unchanged {
            return false;
        }
        self.commit_block(ix, draft, cx);
        true
    }

    /// Add the parked new-block editor's text (if any) instead of discarding it.
    fn flush_pending_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let has_text = self.pending.as_ref().is_some_and(|p| !p.2.read(cx).value().trim().is_empty());
        if has_text {
            self.save_pending(cx);
        } else {
            self.pending = None;
        }
        has_text
    }

    fn start_block_edit(&mut self, ix: usize, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.as_ref().is_some_and(|e| e.0 == ix) {
            return;
        }
        let before = self.content();
        let target = split_content(&before).get(ix).map(Part::start);
        let saved_block = self.flush_block_draft(cx);
        let saved_pending = self.flush_pending_draft(cx);
        let ix = if saved_block || saved_pending {
            // Saving shifted the content: find the clicked block again.
            match locate_block(&before, &self.content(), target, &text) {
                Some(ix) => ix,
                None => {
                    self.slash = None;
                    cx.notify();
                    return;
                }
            }
        } else {
            ix
        };
        let st = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 30).placeholder("Markdown…  ( / for widgets )").default_value(text));
        let owner = format!("block-{ix}");
        let sub = cx.subscribe_in(&st, window, move |this, st, e: &InputEvent, _, cx| match e {
            InputEvent::Change => this.refresh_slash(&owner, st, cx),
            InputEvent::Blur => this.dismiss_slash(&owner, cx),
            InputEvent::PressEnter { secondary: true, .. } => {
                if let Some((ix, st)) = this.editing.clone() {
                    let text = st.read(cx).value().to_string();
                    this.commit_block(ix, text, cx);
                }
            }
            _ => {}
        });
        self._subs.push(sub);
        st.update(cx, |s, cx| s.focus(window, cx));
        self.editing = Some((ix, st));
        self.pending = None;
        self.slash = None;
        cx.notify();
    }

    /// `pinOrphanWidgets`: tag unembedded widgets at the end before appending.
    fn pin_orphans(&self, base: &str, extra: &str) -> String {
        let hay = format!("{base}\n{extra}");
        let missing: Vec<String> = self.widgets().iter().map(|w| s(w, "id").to_string()).filter(|id| !hay.contains(&format!("[[widget:{id}]]"))).collect();
        if missing.is_empty() {
            return base.to_string();
        }
        let tags = missing.iter().map(|id| format!("[[widget:{id}]]")).collect::<Vec<_>>().join("\n");
        format!("{base}{}{tags}\n", if base.ends_with('\n') { "" } else { "\n" })
    }

    fn append_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let base = self.pin_orphans(&self.content(), &text);
        let sep = if base.is_empty() {
            ""
        } else if base.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        self.set_content(format!("{base}{sep}{text}"), cx);
        self.composer.update(cx, |s, cx| s.set_value("", window, cx));
        self.slash = None;
    }

    fn open_pending(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.content();
        let saved_block = self.flush_block_draft(cx);
        let saved_pending = self.flush_pending_draft(cx);
        let at = if saved_block || saved_pending {
            match relocate_offset(&before, &self.content(), at) {
                Some(at) => at,
                None => {
                    self.slash = None;
                    cx.notify();
                    return;
                }
            }
        } else {
            at
        };
        let base = self.content();
        let st = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 30).placeholder("Write a new block…  ( / for widgets )"));
        let sub = cx.subscribe_in(&st, window, |this, st, e: &InputEvent, _, cx| match e {
            InputEvent::Change => this.refresh_slash("pending", st, cx),
            InputEvent::Blur => this.dismiss_slash("pending", cx),
            InputEvent::PressEnter { secondary: true, .. } => this.save_pending(cx),
            _ => {}
        });
        self._subs.push(sub);
        st.update(cx, |s, cx| s.focus(window, cx));
        self.pending = Some((at.min(base.len()), base, st));
        self.editing = None;
        self.slash = None;
        cx.notify();
    }

    fn save_pending(&mut self, cx: &mut Context<Self>) {
        let Some((at, base, st)) = self.pending.take() else { return };
        let text = st.read(cx).value().trim().to_string();
        self.slash = None;
        if text.is_empty() {
            cx.notify();
            return;
        }
        let base = self.pin_orphans(&base, "");
        let at = at.min(base.len());
        let (before, after) = base.split_at(at);
        let left = if before.is_empty() || before.ends_with("\n\n") {
            ""
        } else if before.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let right = if after.is_empty() || after.starts_with("\n\n") {
            ""
        } else if after.starts_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        self.set_content(format!("{before}{left}{text}{right}{after}"), cx);
    }

    fn insert_embed(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let embed = format!("[[widget:{id}]]\n");
        match std::mem::replace(&mut self.insert, Insert::End) {
            Insert::At(offset) => {
                let base = self.content();
                let at = offset.min(base.len());
                self.set_content(format!("{}\n{embed}{}", &base[..at], &base[at..]), cx);
            }
            Insert::Draft { owner, offset } => {
                if let Some(state) = self.owner_state(&owner) {
                    let text = state.read(cx).value();
                    let at = if text.is_char_boundary(offset) { offset } else { text.len() };
                    self.replace_draft(&owner, &state, at..at, &format!("\n{embed}"), window, cx);
                }
            }
            Insert::End => {
                let base = self.pin_orphans(&self.content(), "");
                let sep = if base.is_empty() || base.ends_with('\n') { "" } else { "\n" };
                self.set_content(format!("{base}{sep}{embed}"), cx);
            }
        }
        self.picker = None;
        cx.notify();
    }

    fn remove_widget(&mut self, id: &str, cx: &mut Context<Self>) {
        self.flush_block_draft(cx);
        let tag = format!("[[widget:{id}]]");
        let cleaned = collapse_blank_lines(&self.content().replace(&tag, ""));
        let id = id.to_string();
        self.update(cx, move |n| {
            let list: Vec<Value> = n.get("widgets").and_then(Value::as_array).cloned().unwrap_or_default().into_iter().filter(|w| s(w, "id") != id).collect();
            n.insert("widgets".into(), Value::Array(list));
            n.insert("content".into(), json!(cleaned));
        });
        self.editing = None;
    }

    fn strip_token(&mut self, id: &str, cx: &mut Context<Self>) {
        // The open block editor addresses its block by index; save it first.
        self.flush_block_draft(cx);
        let cleaned = collapse_blank_lines(&self.content().replace(&format!("[[widget:{id}]]"), ""));
        self.set_content(cleaned, cx);
    }

    // ---- dialogs ----

    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Widget title"));
        let query = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8).placeholder(placeholder_for("bar-chart")));
        self.picker = Some(("bar-chart".into(), title, query));
        cx.notify();
    }

    fn open_editor(&mut self, w: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let kind = s(w, "widgetType").to_string();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title").default_value(s(w, "title").to_string()));
        let body = if is_content_type(&kind) { s(w, "content") } else { s(w, "query") }.to_string();
        let query = cx.new(|cx| TextareaState::new(window, cx).auto_grow(5, 12).placeholder(placeholder_for(&kind)).default_value(body));
        self.editor = Some((s(w, "id").to_string(), title, kind, query));
        cx.notify();
    }

    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let Some((id, title, kind, query)) = self.editor.take() else { return };
        let title = title.read(cx).value().trim().to_string();
        let body = query.read(cx).value().to_string();
        let content = is_content_type(&kind);
        let id2 = id.clone();
        self.update(cx, move |n| {
            let mut list = n.get("widgets").and_then(Value::as_array).cloned().unwrap_or_default();
            if let Some(w) = list.iter_mut().find(|w| s(w, "id") == id2).and_then(Value::as_object_mut) {
                w.insert("title".into(), json!(if title.is_empty() { "Untitled widget".to_string() } else { title }));
                w.insert("widgetType".into(), json!(kind));
                w.insert("content".into(), json!(if content { body.clone() } else { String::new() }));
                w.insert("query".into(), json!(if content { String::new() } else { body }));
            }
            n.insert("widgets".into(), Value::Array(list));
        });
        if let Some(w) = self.widgets().into_iter().find(|w| s(w, "id") == id) {
            self.run_widget(&w, cx);
        }
    }

    fn create_from_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, title, query)) = self.picker.clone() else { return };
        let mut w = Self::make_widget(&kind, &title.read(cx).value());
        let body = query.read(cx).value().to_string();
        w[if is_content_type(&kind) { "content" } else { "query" }] = json!(body);
        let id = s(&w, "id").to_string();
        self.add_widget(w, cx);
        self.insert_embed(&id, window, cx);
    }

    fn clone_widget(&mut self, src: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let mut w = Self::make_widget(if s(src, "widgetType").is_empty() { "metric" } else { s(src, "widgetType") }, if s(src, "title").is_empty() { "Untitled widget" } else { s(src, "title") });
        for k in ["query", "tableName", "schema", "content", "conditions"] {
            if let Some(v) = src.get(k) {
                w[k] = v.clone();
            }
        }
        let id = s(&w, "id").to_string();
        self.add_widget(w, cx);
        self.insert_embed(&id, window, cx);
    }

    fn render_slash_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (owner, _, query) = self.slash.as_ref()?;
        let editor = self.owner_state(owner)?;
        let t = cx.tokens().clone();
        let rows = self.slash_rows();
        let this = cx.entity().downgrade();
        let q = query.clone();
        let panel = div()
            .id("slash-menu")
            .flex()
            .flex_col()
            .w_64()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .overflow_hidden()
            .rounded(px(10.))
            .border_1()
            .border_color(t.border)
            .bg(t.popover)
            .shadow_lg()
            .child(if rows.is_empty() {
                div().px(px(10.)).py_2().tw_text_xs().text_color(t.muted_foreground).child(format!("No matches for “/{q}”")).into_any_element()
            } else {
                div()
                    .id("slash-rows")
                    .track_scroll(&self.slash_scroll)
                    .min_h_0()
                    .max_h_64()
                    .overflow_y_scroll()
                    .p_1()
                    .children(rows.iter().enumerate().map(|(i, &c)| {
                        let (key, _, desc, _, _) = SLASH[c];
                        let this = this.clone();
                        div()
                            .id(SharedString::from(format!("slash-{key}")))
                            .flex()
                            .w_full()
                            .items_center()
                            .gap(px(10.))
                            .rounded(px(6.))
                            .px_2()
                            .py(px(6.))
                            .cursor_pointer()
                            .when(i == self.slash_active, |d| d.bg(t.muted))
                            .hover(|s| s.bg(t.muted))
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.pick_slash(c, window, cx)).ok();
                            })
                            .child(div().size_6().flex_shrink_0().flex().items_center().justify_center().rounded(px(6.)).border_1().border_color(t.border).bg(rexa_ui::veil(0.03)).text_color(t.muted_foreground).child(slash_glyph(key, t.muted_foreground)))
                            .child(div().min_w_0().flex_1().child(div().truncate().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(format!("/{key}"))).child(div().truncate().text_size(px(11.)).line_height(px(16.)).text_color(t.muted_foreground).child(desc)))
                    }))
                    .into_any_element()
            })
            .child(div().flex_shrink_0().border_t_1().border_color(t.border).px(px(10.)).py_1().text_size(px(11.)).line_height(px(16.)).text_color(t.muted_foreground).child("↑↓ navigate · Enter insert · Esc dismiss"));
        Some(gpui::deferred(SlashMenuPlacement {
            editor,
            viewport: self.note_scroll.clone(),
            panel: Some(panel),
            content: None,
            preferred_height: px(if rows.is_empty() { 59. } else { (rows.len() as f32 * 44. + 8.).min(256.) + 27. }),
        }).priority(1).into_any_element())
    }
}

/// Deferred placement reads the textarea's caret after the current frame lays it out.
struct SlashMenuPlacement {
    editor: Entity<TextareaState>,
    viewport: gpui::ScrollHandle,
    panel: Option<gpui::Stateful<gpui::Div>>,
    content: Option<AnyElement>,
    preferred_height: gpui::Pixels,
}

impl IntoElement for SlashMenuPlacement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for SlashMenuPlacement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        (window.request_layout(gpui::Style { position: gpui::Position::Absolute, ..Default::default() }, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<gpui::Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let input = self.editor.read(cx);
        if !input.focus_handle(cx).is_focused(window) {
            return;
        }
        let Some(geometry) = input.prepaint_caret_geometry() else { return };
        let caret = geometry.cursor_bounds();
        let top = caret.top() + geometry.scroll_offset().y;
        let bottom = top + geometry.line_height();
        let viewport = self.viewport.bounds();
        if top < viewport.top() || bottom > viewport.bottom() {
            return;
        }

        let gap = px(6.);
        let margin = px(8.);
        let below = viewport.bottom() - margin - bottom - gap;
        let above = top - viewport.top() - margin - gap;
        let open_above = below < self.preferred_height && above > below;
        let available_height = if open_above { above } else { below };
        let width = px(256.).min(viewport.size.width - margin * 2.);
        if available_height < px(50.) || width <= px(0.) {
            return;
        }

        let Some(panel) = self.panel.take() else { return };
        let mut panel = panel.w(width).max_h(available_height).into_any_element();
        let size = panel.layout_as_root(gpui::size(
            gpui::AvailableSpace::Definite(width),
            gpui::AvailableSpace::Definite(available_height),
        ), window, cx);
        let x = caret.left().clamp(viewport.left() + margin, viewport.right() - margin - size.width);
        let y = if open_above { top - gap - size.height } else { bottom + gap };
        panel.prepaint_at(gpui::point(x, y), window, cx);
        self.content = Some(panel);
    }

    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<gpui::Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        if let Some(content) = &mut self.content {
            content.paint(window, cx);
        }
    }
}

/// The slash menu glyphs as Lucide equivalents (same 24-grid strokes).
fn slash_glyph(key: &str, color: Hsla) -> AnyElement {
    let name = match key {
        "metric" => "hash",
        "table" => "table",
        "bar" => "chart-column",
        "area" => "chart-area",
        "pie" => "chart-pie",
        "sparkline" => "activity",
        "progress" => "gauge",
        "text" => "type",
        "image" => "image",
        "gif" => "film",
        "hbar" => "chart-bar",
        "dots" => "grip",
        "stacked" => "chart-column-stacked",
        "grouped" => "chart-column-big",
        "gradient" => "chart-spline",
        "step" => "chart-no-axes-combined",
        "forecast" => "trending-up",
        _ => "layout-grid",
    };
    gpui::svg().path(format!("icons/{name}.svg")).size(px(15.)).text_color(color).into_any_element()
}

impl Render for NoteEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let Some(note) = self.note.clone() else {
            return div().flex_1().size_full().flex().items_center().justify_center().bg(t.studio_bg).tw_text_sm().text_color(t.muted_foreground).child("Note not found.").into_any_element();
        };
        let this = cx.entity().downgrade();
        let content = s(&note, "content").to_string();
        let parts = split_content(&content);
        let widgets = self.widgets();
        let by_id: HashMap<String, Value> = widgets.iter().map(|w| (s(w, "id").to_string(), w.clone())).collect();
        let embedded: Vec<String> = parts.iter().filter_map(|p| if let Part::Widget { id, .. } = p { Some(id.clone()) } else { None }).collect();
        let trailing: Vec<Value> = widgets.iter().filter(|w| !embedded.contains(&s(w, "id").to_string())).cloned().collect();
        let dirty = self.title.read(cx).value() != s(&note, "name");
        let composer_empty = self.composer.read(cx).value().is_empty();
        let pending_idx = self.pending.as_ref().map(|(at, _, _)| parts.iter().position(|p| p.start() >= *at).unwrap_or(parts.len()));

        let small_btn = |id: SharedString, label: &'static str, primary: bool, disabled: bool| {
            let b = Button::new(id).size(ButtonSize::Xs).disabled(disabled).child(div().text_size(px(11.)).child(label));
            if primary { b } else { b.ghost() }
        };

        let mut col = div().mx_auto().w_full().max_w(px(768.)).flex().flex_col().gap_2();

        // Title (h-10 transparent, text-xl font-semibold) with the ⌘↵ hint while dirty.
        let tip_content = div().flex().items_center().gap_1().child(Kbd::new("⌘")).child(Kbd::new("↵")).child("renames").child(div().mx(px(2.)).text_color(t.muted_foreground).child("·")).child(Kbd::new("esc")).child("reverts");
        col = col.child(
            div()
                .id("note-title")
                .relative()
                .mb_2()
                .child(Tooltip::studio("").content(tip_content).child(div().h_10().px_2().flex().items_center().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(gpui_component::input::Input::new(&self.title).appearance(false).text_size(px(20.)).h(px(40.)))))
                .when(dirty, |d| {
                    d.child(div().absolute().right_2().top_0().bottom_0().flex().items_center().gap_1().text_size(px(11.)).text_color(t.muted_foreground).child(Kbd::new("⌘")).child(Kbd::new("↵")).child("to save"))
                }),
        );

        if parts.is_empty() && trailing.is_empty() && composer_empty {
            col = col.child(div().py_8().text_center().tw_text_sm().text_color(t.muted_foreground).child("Empty note — start writing below."));
        }

        let inserter = |id: String, at: usize, this: gpui::WeakEntity<Self>, t: &rexa_ui::Tokens| {
            div()
                .id(SharedString::from(id.clone()))
                .group(SharedString::from(id.clone()))
                .relative()
                .flex()
                .h_2()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-btn")))
                        .absolute()
                        .size_5()
                        .rounded_full()
                        .border_1()
                        .border_color(t.border)
                        .bg(t.muted)
                        .text_color(t.muted_foreground)
                        .flex()
                        .items_center()
                        .justify_center()
                        .invisible()
                        .group_hover(SharedString::from(id.clone()), |s| s.visible())
                        .hover(|s| s.text_color(t.foreground))
                        .cursor_pointer()
                        .child(gpui::svg().path("icons/plus.svg").size_3().text_color(t.muted_foreground))
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.open_pending(at, window, cx)).ok();
                        }),
                )
        };

        for (i, part) in parts.iter().enumerate() {
            if pending_idx == Some(i) {
                col = col.child(self.render_pending(cx));
            }
            if let Part::Md { text, .. } = part {
                if text.trim().is_empty() {
                    continue;
                }
            }
            if i > 0 {
                col = col.child(inserter(format!("ins-{i}"), part.start(), this.clone(), &t));
            }
            match part {
                Part::Md { text, .. } => {
                    if let Some((_, st)) = self.editing.clone().filter(|e| e.0 == i) {
                        let (save, cancel) = (this.clone(), this.clone());
                        col = col.child(
                            div()
                                .relative()
                                .rounded(px(10.))
                                .border_1()
                                .border_color(t.border)
                                .bg(rexa_ui::veil(0.02))
                                .p_2()
                                .child(div().font_family(rexa_ui::MONO).text_size(px(13.)).child(gpui_component::input::Textarea::new(&st).appearance(false)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px_1()
                                        .pt_1()
                                        .child(div().text_size(px(11.)).text_color(t.muted_foreground).child("⌘↵ saves · esc cancels"))
                                        .child(
                                            div()
                                                .flex()
                                                .gap_1()
                                                .child(small_btn(format!("blk-cancel-{i}").into(), "Cancel", false, false).on_click(move |_, _, cx| {
                                                    cancel
                                                        .update(cx, |this, cx| {
                                                            this.editing = None;
                                                            cx.notify();
                                                        })
                                                        .ok();
                                                }))
                                                .child(small_btn(format!("blk-save-{i}").into(), "Save", true, false).on_click(move |_, _, cx| {
                                                    save.update(cx, |this, cx| {
                                                        if let Some((ix, st)) = this.editing.clone() {
                                                            let text = st.read(cx).value().to_string();
                                                            this.commit_block(ix, text, cx);
                                                        }
                                                    })
                                                    .ok();
                                                })),
                                        ),
                                ),
                        );
                    } else {
                        let (edit, del) = (this.clone(), this.clone());
                        let text2 = text.clone();
                        let group = SharedString::from(format!("md-{i}"));
                        col = col.child(
                            div()
                                .id(SharedString::from(format!("md-block-{i}")))
                                .group(group.clone())
                                .relative()
                                .cursor_text()
                                .rounded(px(6.))
                                .px_2()
                                .py(px(2.))
                                .hover(|s| s.bg(rexa_ui::veil(0.03)))
                                                .on_click(move |_, window, cx| {
                                    let text = text2.clone();
                                    edit.update(cx, |this, cx| this.start_block_edit(i, text, window, cx)).ok();
                                })
                                .child(gpui_component::text::TextView::markdown(SharedString::from(format!("md-{i}")), text.clone()).selectable(false))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("md-del-{i}")))
                                        .absolute()
                                        .right_1()
                                        .top_1()
                                        .rounded(px(4.))
                                        .p(px(2.))
                                        .invisible()
                                        .group_hover(group, |s| s.visible())
                                        .cursor_pointer()
                                        .child(gpui::svg().path("icons/x.svg").size(px(14.)).text_color(t.muted_foreground))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            del.update(cx, |this, cx| this.commit_block(i, String::new(), cx)).ok();
                                        }),
                                ),
                        );
                    }
                }
                Part::Widget { id, end, .. } => match by_id.get(id) {
                    None => {
                        let (strip, id2) = (this.clone(), id.clone());
                        col = col.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .rounded(px(10.))
                                .border_1()
                                .border_dashed()
                                .border_color(t.border)
                                .px_3()
                                .py_2()
                                .tw_text_xs()
                                .text_color(t.muted_foreground)
                                .child(format!("Widget {id} was deleted."))
                                .child(small_btn(format!("strip-{id}").into(), "Remove", false, false).on_click(move |_, _, cx| {
                                    let id = id2.clone();
                                    strip.update(cx, |this, cx| this.strip_token(&id, cx)).ok();
                                })),
                        );
                    }
                    Some(w) => col = col.child(self.render_widget_card(w, *end, cx)),
                },
            }
        }
        let end = content.len();
        for w in &trailing {
            col = col.child(self.render_widget_card(w, end, cx));
        }
        if !parts.is_empty() || !trailing.is_empty() {
            col = col.child(inserter("ins-end".into(), end, this.clone(), &t));
        }
        if pending_idx == Some(parts.len()) {
            col = col.child(self.render_pending(cx));
        }

        // Composer.
        let add = this.clone();
        col = col.child(
            div()
                .relative()
                .mt_2()
                .rounded(px(10.))
                .border_1()
                .border_dashed()
                .border_color(t.border)
                .p_2()
                .child(div().font_family(rexa_ui::MONO).text_size(px(13.)).child(gpui_component::input::Textarea::new(&self.composer).appearance(false)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_1()
                        .pt_1()
                        .child(div().text_size(px(11.)).text_color(t.muted_foreground).child("⌘↵ adds block · / for widgets"))
                        .child(small_btn("composer-add".into(), "Add", true, composer_empty).on_click(move |_, window, cx| {
                            add.update(cx, |this, cx| this.append_composer(window, cx)).ok();
                        })),
                ),
        );

        let dialogs = self.render_dialogs(window, cx);
        div()
            .id("note-editor")
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.handle_slash_key("escape", window, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| this.handle_slash_key("up", window, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| this.handle_slash_key("down", window, cx)))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if !action.secondary && !action.shift {
                    this.handle_slash_key("enter", window, cx);
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .child(div().id("note-scroll").track_scroll(&self.note_scroll).flex_1().min_h_0().overflow_y_scroll().px_6().py_5().child(col))
            .children(self.render_slash_menu(cx))
            .children(dialogs)
            .into_any_element()
    }
}

impl NoteEditor {
    fn render_pending(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let Some((_, _, st)) = self.pending.clone() else { return div().into_any_element() };
        let (save, cancel) = (cx.entity().downgrade(), cx.entity().downgrade());
        let empty = st.read(cx).value().trim().is_empty();
        div()
            .relative()
            .rounded(px(10.))
            .border_1()
            .border_color(with_alpha(tw("indigo-500"), 0.4))
            .bg(rexa_ui::veil(0.02))
            .p_2()
            .child(div().font_family(rexa_ui::MONO).text_size(px(13.)).child(gpui_component::input::Textarea::new(&st).appearance(false)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_1()
                    .pt_1()
                    .child(div().text_size(px(11.)).text_color(t.muted_foreground).child("⌘↵ adds block · esc cancels"))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(Button::new("pending-cancel").ghost().size(ButtonSize::Xs).child(div().text_size(px(11.)).child("Cancel")).on_click(move |_, _, cx| {
                                cancel
                                    .update(cx, |this, cx| {
                                        this.pending = None;
                                        this.slash = None;
                                        cx.notify();
                                    })
                                    .ok();
                            }))
                            .child(Button::new("pending-save").size(ButtonSize::Xs).disabled(empty).child(div().text_size(px(11.)).child("Add block")).on_click(move |_, _, cx| {
                                save.update(cx, |this, cx| this.save_pending(cx)).ok();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// `NoteWidget` card with the `InsertBelowBar` hover controls.
    fn render_widget_card(&self, w: &Value, end: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let id = s(w, "id").to_string();
        let st = self.runs.get(&id);
        let loading = st.is_some_and(|s| s.loading);
        let show_run = needs_query(s(w, "widgetType")) && !effective_query(w).is_empty();
        let this = cx.entity().downgrade();
        let (run, edit, rm, txt, wid) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
        let (w_run, w_edit, rm_id) = (w.clone(), w.clone(), id.clone());
        let group = SharedString::from(format!("nw-{id}"));
        let bar_btn = |bid: String, icon: &'static str, label: &'static str| {
            div()
                .id(SharedString::from(bid))
                .flex()
                .items_center()
                .gap_1()
                .rounded(px(6.))
                .border_1()
                .border_color(t.border)
                .bg(t.popover)
                .px(px(6.))
                .py(px(2.))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(t.muted_foreground)
                .shadow_sm()
                .cursor_pointer()
                .hover(|s| s.text_color(t.foreground))
                .child(gpui::svg().path(icon).size_3().text_color(t.muted_foreground))
                .child(label)
        };
        let icon_btn = |bid: String, icon: &'static str, danger: bool| {
            div()
                .id(SharedString::from(bid))
                .rounded(px(4.))
                .p(px(6.))
                .cursor_pointer()
                .text_color(t.muted_foreground)
                .hover(move |s| s.bg(rexa_ui::veil(0.05)))
                .child(gpui::svg().path(icon).size(px(14.)).text_color(if danger { t.muted_foreground } else { t.muted_foreground }))
        };
        div()
            .id(SharedString::from(format!("nw-wrap-{id}")))
            .group(group.clone())
            .relative()
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.card)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .border_b_1()
                            .border_color(t.border)
                            .py(px(6.))
                            .pl_3()
                            .pr(px(6.))
                            .child(div().min_w_0().flex_1().truncate().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(if s(w, "title").is_empty() { "Untitled widget".to_string() } else { s(w, "title").to_string() }))
                            .when(show_run, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("nw-run-{id}")))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(t.border)
                                        .px_2()
                                        .py_1()
                                        .tw_text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.foreground)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rexa_ui::veil(0.05)))
                                        .when(loading, |d| d.opacity(0.5))
                                        .child(gpui::svg().path(if loading { "icons/refresh-cw.svg" } else { "icons/play.svg" }).size(px(14.)).text_color(t.foreground))
                                        .child("Run")
                                        .on_click(move |_, _, cx| {
                                            let w = w_run.clone();
                                            run.update(cx, |this, cx| this.run_widget(&w, cx)).ok();
                                        }),
                                )
                            })
                            .child(Tooltip::new("Edit widget").child(icon_btn(format!("nw-edit-{id}"), "icons/pencil.svg", false).on_click(move |_, window, cx| {
                                let w = w_edit.clone();
                                edit.update(cx, |this, cx| this.open_editor(&w, window, cx)).ok();
                            })))
                            .child(Tooltip::new("Remove widget").child(icon_btn(format!("nw-rm-{id}"), "icons/trash.svg", true).on_click(move |_, _, cx| {
                                let id = rm_id.clone();
                                rm.update(cx, |this, cx| this.remove_widget(&id, cx)).ok();
                            }))),
                    )
                    .child(div().px_3().py_2().child(note_widget_body(w, st, &t))),
            )
            .child(
                // InsertBelowBar: `absolute -top-3 right-2`, visible on group hover.
                div()
                    .absolute()
                    .top(px(-12.))
                    .right_2()
                    .flex()
                    .gap_1()
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child(bar_btn(format!("nw-text-{id}"), "icons/type.svg", "Text").on_click(move |_, window, cx| {
                        txt.update(cx, |this, cx| this.open_pending(end, window, cx)).ok();
                    }))
                    .child(bar_btn(format!("nw-widget-{id}"), "icons/plus.svg", "Widget").on_click(move |_, window, cx| {
                        wid.update(cx, |this, cx| {
                            this.insert = Insert::At(end);
                            this.open_picker(window, cx);
                        })
                        .ok();
                    })),
            )
            .into_any_element()
    }

    fn render_dialogs(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = cx.tokens().clone();
        let this = cx.entity().downgrade();
        let mut out = Vec::new();
        let backdrop = |inner: AnyElement, close: gpui::WeakEntity<Self>, picker: bool| {
            div()
                .id(if picker { "picker-backdrop" } else { "editor-backdrop" })
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(gpui::hsla(0., 0., 0., 0.5))
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .on_click(move |_, _, cx| {
                    close
                        .update(cx, |this, cx| {
                            if picker {
                                this.picker = None;
                                this.insert = Insert::End;
                            } else {
                                this.editor = None;
                            }
                            cx.notify();
                        })
                        .ok();
                })
                .child(div().id("dialog-stop").on_click(|_, _, cx| cx.stop_propagation()).child(inner))
                .into_any_element()
        };
        if let Some((kind, title, query)) = self.picker.clone() {
            let entries: Vec<_> = NOTE_WIDGET_TYPES.iter().map(|(v, l)| SelectOption::new(*v, *l).into()).collect();
            let (set_kind, create, close) = (this.clone(), this.clone(), this.clone());
            let dashboards = crate::dashboard::load_dashboards(self.connection_id);
            let mut from = div().flex().flex_col().gap_2().child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(rexa_ui::tracked_text::tracked("FROM DASHBOARDS".to_string(), 0.025)));
            if dashboards.is_empty() {
                from = from.child(div().tw_text_xs().text_color(t.muted_foreground).child("No dashboards yet."));
            }
            for d in &dashboards {
                let ws = d.get("widgets").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut card = div().rounded(px(6.)).border_1().border_color(t.border).p_2().child(div().mb_1().truncate().tw_text_xs().font_weight(FontWeight::MEDIUM).child(s(d, "name").to_string()));
                if ws.is_empty() {
                    card = card.child(div().text_size(px(11.)).text_color(t.muted_foreground).child("No widgets"));
                }
                for w in ws {
                    let cl = this.clone();
                    let wv = w.clone();
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("clone-{}-{}", s(d, "id"), s(&w, "id"))))
                            .flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .rounded(px(4.))
                            .px(px(6.))
                            .py_1()
                            .tw_text_xs()
                            .cursor_pointer()
                            .hover(|s| s.bg(rexa_ui::veil(0.05)))
                            .child(div().truncate().child(s(&w, "title").to_string()))
                            .child(div().flex_shrink_0().text_size(px(11.)).text_color(t.muted_foreground).child(s(&w, "widgetType").to_string()))
                            .on_click(move |_, window, cx| {
                                let w = wv.clone();
                                cl.update(cx, |this, cx| this.clone_widget(&w, window, cx)).ok();
                            }),
                    );
                }
                from = from.child(card);
            }
            let dialog = Dialog::new()
                .title("Add widget to note")
                .max_w(576.)
                .child(
                    div()
                        .id("picker-body")
                        .max_h(px(560.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .py_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(t.border)
                                .p_3()
                                .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(rexa_ui::tracked_text::tracked("NEW WIDGET".to_string(), 0.025)))
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(div().w_40().flex_shrink_0().child(Select::new("picker-type").entries(entries).value(Some(kind.clone())).on_change(move |v, _, cx| {
                                            set_kind
                                                .update(cx, |this, cx| {
                                                    if let Some(p) = this.picker.as_mut() {
                                                        p.0 = v.to_string();
                                                    }
                                                    cx.notify();
                                                })
                                                .ok();
                                        })))
                                        .child(div().flex_1().child(TextInput::new(&title))),
                                )
                                .child(div().font_family(rexa_ui::MONO).tw_text_xs().child(TextArea::new(&query)))
                                .child(div().child(Button::new("picker-create").size(ButtonSize::Sm).icon(IconName::Plus).label("Create + insert").on_click(move |_, window, cx| {
                                    create.update(cx, |this, cx| this.create_from_picker(window, cx)).ok();
                                }))),
                        )
                        .child(from),
                )
                .footer(Button::new("picker-close").ghost().size(ButtonSize::Sm).icon(IconName::X).label("Close").on_click(move |_, _, cx| {
                    close
                        .update(cx, |this, cx| {
                            this.picker = None;
                            this.insert = Insert::End;
                            cx.notify();
                        })
                        .ok();
                }));
            out.push(backdrop(dialog.into_any_element(), this.clone(), true));
        }
        if let Some((_, title, kind, query)) = self.editor.clone() {
            let entries: Vec<_> = NOTE_WIDGET_TYPES.iter().map(|(v, l)| SelectOption::new(*v, *l).into()).collect();
            let (set_kind, save, cancel) = (this.clone(), this.clone(), this.clone());
            let dialog = Dialog::new()
                .title("Edit widget")
                .max_w(512.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .py_2()
                        .child(div().flex().gap_2().child(div().flex_1().child(TextInput::new(&title))).child(div().w_40().flex_shrink_0().child(Select::new("editor-type").entries(entries).value(Some(kind.clone())).on_change(move |v, _, cx| {
                            set_kind
                                .update(cx, |this, cx| {
                                    if let Some(e) = this.editor.as_mut() {
                                        e.2 = v.to_string();
                                    }
                                    cx.notify();
                                })
                                .ok();
                        }))))
                        .child(div().font_family(rexa_ui::MONO).tw_text_xs().child(TextArea::new(&query).min_h(120.))),
                )
                .footer(
                    div()
                        .flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("editor-cancel").ghost().size(ButtonSize::Sm).label("Cancel").on_click(move |_, _, cx| {
                            cancel
                                .update(cx, |this, cx| {
                                    this.editor = None;
                                    cx.notify();
                                })
                                .ok();
                        }))
                        .child(Button::new("editor-save").size(ButtonSize::Sm).label("Save").on_click(move |_, _, cx| {
                            save.update(cx, |this, cx| this.save_editor(cx)).ok();
                        })),
                );
            out.push(backdrop(dialog.into_any_element(), this.clone(), false));
        }
        out
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-notes", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        if view != "note" {
            return None;
        }
        let params = params.clone();
        Some(Into::<AnyView>::into(cx.new(|cx| NoteEditor::new(&params, session, window, cx))))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split() {
        let p = split_content("# Hi\n[[widget:ab1]]\ntext");
        assert_eq!(p.len(), 3);
        assert_eq!(p[1], Part::Widget { id: "ab1".into(), start: 5, end: 19 });
        assert!(split_content("").is_empty());
    }
    #[test]
    fn slash() {
        assert_eq!(slash_token("hello /met"), Some((6, "met".into())));
        assert_eq!(slash_token("/"), Some((0, String::new())));
        assert_eq!(slash_token("a/b"), None);
    }
    #[test]
    fn relocates_blocks_after_saving_a_draft() {
        let old = "first\n[[widget:w1]]\nsecond";
        // Block 0 edited ("first" → "first, longer"): block 2 shifts by 8 bytes.
        let new = "first, longer\n[[widget:w1]]\nsecond";
        let start = split_content(old)[2].start();
        assert_eq!(relocate_offset(old, new, start), Some(start + 8));
        assert_eq!(locate_block(old, new, Some(start), "\nsecond"), Some(2));
        // Earlier blocks keep their offsets.
        let new2 = "first\n[[widget:w1]]\nsecond edited";
        assert_eq!(locate_block(old, new2, Some(0), "first\n"), Some(0));
        // An offset inside the replaced range has no mapping.
        assert_eq!(relocate_offset("abcdef", "abXYZef", 3), None);
    }
}
