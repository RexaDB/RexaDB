//! Port of components/workflows/{workflow-view,workflow-editor,workflow-canvas,
//! node-palette,node-config-panel,workflow-run-logs,schedule-builder}.tsx and
//! lib/workflows/node-registry-data.ts (exported verbatim to workflow_nodes.json).
//!
//! Workflows live in the `workflows` table (`nodes_json` / `edges_json` /
//! schedule columns) and runs in `workflow_runs`, shared with the old app.
//! The React Flow canvas is reproduced on a GPUI canvas: dotted background
//! (gap 18, r 0.75), pan by dragging, wheel zoom (d3-zoom factor), fitView
//! (padding 0.2, zoom 0.5–2), the 264px node cards scaled with the zoom,
//! dashed bezier edges tinted by the source node with an × to remove them,
//! drag-from-handle connections, Controls and the Tidy / Add Node panel.

use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, AnyView, App, AppContext, Bounds, Context, Entity, FontWeight, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, ScrollEvent, SharedString, Subscription, Window,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use rexa_core::{runtime, Registry, Session, StudioEvent, TabSpec};
use rexa_ui::{
    tw, with_alpha, ActiveTokens, Button, ButtonSize, Checkbox, Dialog, IconName, Select, SelectOption, TextArea,
    TextInput, Toast, Tw,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc, sync::OnceLock, time::Duration};

// ---- node registry ----------------------------------------------------------------

struct Registry_ {
    nodes: Vec<Value>,
    categories: Vec<Value>,
}

fn registry() -> &'static Registry_ {
    static R: OnceLock<Registry_> = OnceLock::new();
    R.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("workflow_nodes.json")).unwrap_or(Value::Null);
        Registry_ {
            nodes: v.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default(),
            categories: v.get("categories").and_then(Value::as_array).cloned().unwrap_or_default(),
        }
    })
}
fn node_def(t: &str) -> Option<&'static Value> {
    registry().nodes.iter().find(|n| s(n, "type") == t)
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}
fn hex(c: &str) -> Hsla {
    rexa_ui::parse_color(c).unwrap_or(gpui::black())
}

/// `getNodeIcon`: lucide-react PascalCase → the Lucide SVG in our asset set
/// (newer Lucide renamed a few of the icons the registry names).
fn lucide_path(name: &str) -> String {
    let alias = match name {
        "AlignJustify" => Some("text-align-justify"),
        "BarChart2" => Some("chart-no-axes-column"),
        "CheckSquare" => Some("square-check-big"),
        "Code2" => Some("code-xml"),
        "FileCode2" => Some("file-code-corner"),
        "FileJson" => Some("file-braces"),
        "FileJson2" => Some("file-braces-corner"),
        "FilePlus2" => Some("file-plus-corner"),
        "FileX2" => Some("file-x-corner"),
        "Filter" => Some("funnel"),
        "Fingerprint" => Some("fingerprint-pattern"),
        "GitCommit" => Some("git-commit-horizontal"),
        "GitDiff" => Some("git-compare"),
        "MinusSquare" => Some("square-minus"),
        "PenSquare" => Some("square-pen"),
        "SendHorizonal" => Some("send-horizontal"),
        "Trash2" => Some("trash"),
        "Unlock" => Some("lock-open"),
        "Wand2" => Some("wand-sparkles"),
        "" => Some("workflow"),
        _ => None,
    };
    let kebab = alias.map(str::to_string).unwrap_or_else(|| {
        let mut out = String::new();
        let chars: Vec<char> = name.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            if i > 0 && (c.is_ascii_uppercase() || (c.is_ascii_digit() && !chars[i - 1].is_ascii_digit())) {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        }
        out
    });
    format!("icons/{kebab}.svg")
}

fn icon(path: impl Into<SharedString>, size: f32, color: Hsla) -> gpui::Svg {
    gpui::svg().path(path.into()).size(px(size)).flex_shrink_0().text_color(color)
}

fn category_label(cat: &str, fallback: &str) -> String {
    match cat {
        "trigger" => "Triggers",
        "database" => "Database",
        "data" => "Data",
        "code" => "Code",
        "http" => "Requests",
        "file" => "Files",
        "flow" => "Flow",
        "notify" => "Channels",
        "ai" => "Agent",
        "transform" => "Tools",
        "utility" => "Memory",
        _ => return fallback.to_string(),
    }
    .to_string()
}

fn summarize(v: &Value, max: usize) -> String {
    let raw = match v {
        Value::Null => return String::new(),
        Value::String(s) => s.clone(),
        Value::Number(_) | Value::Bool(_) => v.to_string(),
        other => other.to_string(),
    };
    let s = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    } else {
        s
    }
}

/// `SENSITIVE_FIELD_PATTERN`.
fn sensitive(key: &str) -> bool {
    let k = key.to_lowercase();
    k == "key" || k.ends_with("_key") || k.starts_with("key_") || ["apikey", "api_key", "api-key", "secret", "token", "passwd", "password", "auth", "private_key", "private-key", "privatekey", "webhook_url", "webhookurl", "webhook-url", "smtp_pass", "smtppass", "header", "account_sid", "accountsid"].iter().any(|p| k.contains(p))
}

fn preview_rows(node: &Value) -> Vec<String> {
    let Some(cfg) = node.get("config").and_then(Value::as_object) else { return vec![] };
    cfg.iter()
        .filter(|(_, v)| !(v.is_null() || v.as_str() == Some("")))
        .map(|(k, v)| if sensitive(k) { format!("{k}: ••••••") } else { Some(summarize(v, 42)).filter(|s| !s.is_empty()).unwrap_or_else(|| k.clone()) })
        .take(5)
        .collect()
}

fn needs_setup(node: &Value) -> bool {
    let Some(def) = node_def(s(node, "type")) else { return true };
    let missing = def.get("fields").and_then(Value::as_array).is_some_and(|fs| {
        fs.iter().any(|f| f.get("required").and_then(Value::as_bool) == Some(true) && node.get("config").and_then(|c| c.get(s(f, "key"))).is_none_or(|v| v.is_null() || v.as_str() == Some("")))
    });
    missing || def.get("implemented").and_then(Value::as_bool) != Some(true)
}

fn default_config(t: &str) -> Value {
    let mut cfg = serde_json::Map::new();
    if let Some(fs) = node_def(t).and_then(|d| d.get("fields")).and_then(Value::as_array) {
        for f in fs {
            if let Some(dv) = f.get("defaultValue") {
                cfg.insert(s(f, "key").to_string(), dv.clone());
            }
        }
    }
    Value::Object(cfg)
}

/// Replace `$input`, `$input.field` and `$input[0].field` with the previous
/// node's data. A field read straight off a list uses its first item.
fn fill_input(template: &str, input: &Value) -> Result<String, String> {
    static REF: OnceLock<regex::Regex> = OnceLock::new();
    let re = REF.get_or_init(|| regex::Regex::new(r"\$input\b((?:\.[A-Za-z_]\w*|\[\d+\])*)").unwrap());
    let mut out = String::new();
    let mut last = 0;
    for c in re.captures_iter(template) {
        let whole = c.get(0).unwrap();
        let mut v = input;
        for part in c[1].split(['.', '[']).filter(|p| !p.is_empty()) {
            v = match part.strip_suffix(']') {
                Some(i) => i.parse::<usize>().ok().and_then(|i| v.get(i)),
                None => v.as_array().map_or(Some(v), |a| a.first()).and_then(|v| v.get(part)),
            }
            .unwrap_or(&Value::Null);
        }
        out.push_str(&template[last..whole.start()]);
        match v {
            Value::Null => return Err(format!("{} has no value in the previous node's output", whole.as_str())),
            Value::String(text) => out.push_str(text),
            other => out.push_str(&other.to_string()),
        }
        last = whole.end();
    }
    out.push_str(&template[last..]);
    Ok(out)
}

// ---- persistence ------------------------------------------------------------------

fn open_db() -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(rexa_store::Store::database_path(), OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflows (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, description TEXT, nodes_json TEXT NOT NULL DEFAULT '[]',
            schedule_enabled INTEGER DEFAULT 0, schedule_type TEXT, schedule_value TEXT, last_run_at INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
            connection_id INTEGER, edges_json TEXT NOT NULL DEFAULT '[]');
         CREATE TABLE IF NOT EXISTS workflow_runs (id TEXT PRIMARY KEY NOT NULL, workflow_id TEXT NOT NULL, status TEXT NOT NULL, started_at INTEGER NOT NULL,
            finished_at INTEGER, nodes_output_json TEXT, error TEXT, trigger TEXT NOT NULL);",
    )?;
    let columns: Vec<String> = db.prepare("PRAGMA table_info(workflows)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
    for (name, decl) in [("connection_id", "INTEGER"), ("description", "TEXT"), ("edges_json", "TEXT NOT NULL DEFAULT '[]'"), ("schedule_enabled", "INTEGER DEFAULT 0"), ("schedule_type", "TEXT"), ("schedule_value", "TEXT"), ("last_run_at", "INTEGER")] {
        if !columns.iter().any(|c| c == name) {
            db.execute_batch(&format!("ALTER TABLE workflows ADD COLUMN {name} {decl}"))?;
        }
    }
    Ok(db)
}

#[derive(Clone, Default)]
struct Row {
    id: String,
    name: String,
    nodes: String,
    edges: String,
    schedule_enabled: bool,
    schedule_type: Option<String>,
    schedule_value: Option<String>,
}

fn load_row(id: &str) -> Option<Row> {
    let db = open_db().ok()?;
    db.query_row(
        "SELECT id, name, COALESCE(nodes_json,'[]'), COALESCE(edges_json,'[]'), COALESCE(schedule_enabled,0), schedule_type, schedule_value FROM workflows WHERE id = ?1",
        [id],
        |r| Ok(Row { id: r.get(0)?, name: r.get(1)?, nodes: r.get(2)?, edges: r.get(3)?, schedule_enabled: r.get::<_, i64>(4)? != 0, schedule_type: r.get(5)?, schedule_value: r.get(6)? }),
    )
    .optional()
    .ok()
    .flatten()
}

fn timestamp() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
fn rand6() -> String {
    crate::dashboard::random_id()[..6].to_string()
}

#[derive(Clone)]
struct RunRow {
    id: String,
    status: String,
    started: i64,
    finished: Option<i64>,
    outputs: Vec<Value>,
    error: Option<String>,
    trigger: String,
}

fn selected_step<'a>(outputs: &'a [Value], selected: Option<&str>) -> Option<&'a Value> {
    selected.and_then(|id| outputs.iter().find(|o| s(o, "nodeId") == id))
        .or_else(|| outputs.iter().find(|o| !s(o, "error").is_empty()))
        .or_else(|| outputs.first())
}

fn elapsed(ms: i64) -> String {
    match ms.max(0) {
        0 => "<1 ms".into(),
        n if n < 1000 => format!("{n} ms"),
        n if n < 60000 => format!("{:.1} s", n as f64 / 1000.),
        n => format!("{}m {}s", n / 60000, n % 60000 / 1000),
    }
}

fn step_details(o: &Value, t: &rexa_ui::Tokens) -> gpui::Div {
    let error = s(o, "error");
    let skipped = o["skipped"].as_bool() == Some(true);
    let mut content = div().flex().flex_col().flex_shrink_0().gap_3();
    let section = |label: &'static str, text: String| div().flex_shrink_0()
        .child(div().mb_2().tw_text_xs().font_weight(FontWeight::MEDIUM).child(label))
        .child(div().rounded(px(6.)).bg(t.muted).p_3().font_family(rexa_ui::MONO)
            .text_size(px(12.)).line_height(px(19.)).whitespace_normal().child(text));
    if !error.is_empty() {
        content = content.child(div().flex_shrink_0().flex().items_start().gap_3().rounded(px(8.))
            .border_1().border_color(with_alpha(t.destructive, 0.25)).bg(with_alpha(t.destructive, 0.05)).p_4()
            .child(icon("icons/circle-alert.svg", 16., t.destructive))
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(div().tw_text_xs().font_weight(FontWeight::SEMIBOLD).child("Step failed"))
                .child(div().tw_text_sm().whitespace_normal().child(error.to_owned()))));
    }
    let logs = o["logs"].as_array().into_iter().flatten()
        .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect::<Vec<_>>().join("\n");
    let has_logs = !logs.is_empty();
    if has_logs {
        content = content.child(section("Logs", logs));
    }
    if !o["output"].is_null() {
        content = content.child(section("Output", serde_json::to_string_pretty(&o["output"]).unwrap_or_default()));
    } else if error.is_empty() && (!has_logs || skipped) {
        content = content.child(div().tw_text_xs().text_color(t.muted_foreground)
            .child(if skipped { "Step skipped" } else { "Step completed without output." }));
    }
    content
}

fn load_runs(workflow_id: &str) -> Vec<RunRow> {
    let Ok(db) = open_db() else { return vec![] };
    let Ok(mut st) = db.prepare("SELECT id, status, started_at, finished_at, nodes_output_json, error, trigger FROM workflow_runs WHERE workflow_id = ?1 ORDER BY started_at DESC LIMIT 50") else { return vec![] };
    st.query_map([workflow_id], |r| {
        let raw: Option<String> = r.get(4)?;
        Ok(RunRow { id: r.get(0)?, status: r.get(1)?, started: r.get(2)?, finished: r.get(3)?, outputs: raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(), error: r.get(5)?, trigger: r.get(6)? })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

// ---- layout (getLayeredLayout / tidyPositions) ------------------------------------

const SPACING_X: f32 = 340.;
const CARD_W: f32 = 264.;

fn pos(n: &Value) -> Option<(f32, f32)> {
    let p = n.get("position")?;
    let (x, y) = (p.get("x")?.as_f64()?, p.get("y")?.as_f64()?);
    (x.is_finite() && y.is_finite()).then_some((x as f32, y as f32))
}

fn estimate_height(n: &Value) -> f32 {
    (120. + preview_rows(n).len() as f32 * 38.).max(170.)
}

fn layered_layout(nodes: &[Value], edges: &[Value]) -> HashMap<String, (f32, f32)> {
    let ids: Vec<String> = nodes.iter().map(|n| s(n, "id").to_string()).collect();
    let mut out: HashMap<&str, Vec<&str>> = ids.iter().map(|i| (i.as_str(), vec![])).collect();
    let mut indeg: HashMap<&str, i32> = ids.iter().map(|i| (i.as_str(), 0)).collect();
    for e in edges {
        let (a, b) = (s(e, "source"), s(e, "target"));
        if out.contains_key(a) && indeg.contains_key(b) {
            out.get_mut(a).unwrap().push(b);
            *indeg.get_mut(b).unwrap() += 1;
        }
    }
    let mut depth: HashMap<&str, usize> = ids.iter().map(|i| (i.as_str(), 0)).collect();
    let mut queue: Vec<&str> = ids.iter().map(String::as_str).filter(|i| indeg[i] == 0).collect();
    if queue.is_empty() && !ids.is_empty() {
        queue.push(&ids[0]);
    }
    let order = |i: &str| ids.iter().position(|x| x == i).unwrap_or(0);
    let mut visited = std::collections::HashSet::new();
    let mut ind = indeg.clone();
    while !queue.is_empty() {
        queue.sort_by_key(|i| (depth[i], order(i)));
        let cur = queue.remove(0);
        if !visited.insert(cur) {
            continue;
        }
        for next in out[cur].clone() {
            let d = depth[cur] + 1;
            if d > depth[next] {
                depth.insert(next, d);
            }
            *ind.get_mut(next).unwrap() -= 1;
            if ind[next] <= 0 && !visited.contains(next) {
                queue.push(next);
            }
        }
    }
    let mut max_depth = depth.values().copied().max().unwrap_or(0);
    for i in &ids {
        if !visited.contains(i.as_str()) {
            max_depth += 1;
            depth.insert(i, max_depth);
        }
    }
    let mut layers: std::collections::BTreeMap<usize, Vec<&str>> = Default::default();
    for i in &ids {
        layers.entry(depth[i.as_str()]).or_default().push(i);
    }
    let by_id: HashMap<&str, &Value> = nodes.iter().map(|n| (s(n, "id"), n)).collect();
    let mut positions = HashMap::new();
    for (d, mut layer) in layers {
        let parent = |id: &str| edges.iter().find(|e| s(e, "target") == id).map(|e| order(s(e, "source"))).unwrap_or(0);
        layer.sort_by_key(|id| (parent(id), order(id)));
        let step = layer.iter().map(|id| estimate_height(by_id[id])).fold(0., f32::max) + 90.;
        let total = step * layer.len() as f32;
        for (i, id) in layer.iter().enumerate() {
            positions.insert(id.to_string(), (d as f32 * SPACING_X, -total / 2. + step * i as f32 + step / 2.));
        }
    }
    positions
}

fn overlapping(nodes: &[Value]) -> bool {
    let pts: Vec<_> = nodes.iter().map(pos).collect();
    if pts.iter().any(Option::is_none) {
        return false;
    }
    for i in 0..pts.len() {
        for j in i + 1..pts.len() {
            let (a, b) = (pts[i].unwrap(), pts[j].unwrap());
            if (a.0 - b.0).abs() < 300. && (a.1 - b.1).abs() < 200. {
                return true;
            }
        }
    }
    false
}

fn set_pos(n: &mut Value, p: (f32, f32)) {
    n["position"] = json!({ "x": p.0, "y": p.1 });
}

/// `tidyPositions`: fill position-less nodes / untangle overlapping stacks.
fn tidy(nodes: &[Value], edges: &[Value]) -> Option<Vec<Value>> {
    if nodes.is_empty() {
        return None;
    }
    let missing = nodes.iter().any(|n| pos(n).is_none());
    let overlap = !missing && overlapping(nodes);
    if !missing && !overlap {
        return None;
    }
    let layout = layered_layout(nodes, edges);
    if overlap {
        return Some(nodes.iter().cloned().map(|mut n| {
            let p = layout.get(s(&n, "id")).copied().unwrap_or((0., 0.));
            set_pos(&mut n, p);
            n
        }).collect());
    }
    let mut occupied: Vec<(f32, f32)> = nodes.iter().filter_map(pos).collect();
    Some(
        nodes
            .iter()
            .cloned()
            .map(|mut n| {
                if pos(&n).is_some() {
                    return n;
                }
                let mut p = layout.get(s(&n, "id")).copied().unwrap_or((0., 0.));
                let mut guard = 0;
                while guard < 60 && occupied.iter().any(|q| (q.0 - p.0).abs() < 300. && (q.1 - p.1).abs() < 200.) {
                    p.1 += 120.;
                    guard += 1;
                }
                occupied.push(p);
                set_pos(&mut n, p);
                n
            })
            .collect(),
    )
}

// ---- schedule (schedule-builder.tsx) ------------------------------------------------

#[derive(Clone, PartialEq)]
struct Visual {
    frequency: String,
    minute: u32,
    hour: u32,
    weekdays: Vec<u32>,
    day_of_month: u32,
    datetime: String,
}

const WEEKDAYS: &[(u32, &str)] = &[(1, "Monday"), (2, "Tuesday"), (3, "Wednesday"), (4, "Thursday"), (5, "Friday"), (6, "Saturday"), (0, "Sunday")];

const DATETIME_LOCAL: &str = "%Y-%m-%dT%H:%M";

/// `defaultDatetimeLocal`: the next whole hour, local time.
fn default_datetime(now: chrono::NaiveDateTime) -> String {
    use chrono::Timelike;
    let next = now + chrono::Duration::minutes(60 - i64::from(now.minute() % 60));
    next.with_second(0).and_then(|d| d.with_nanosecond(0)).unwrap_or(next).format(DATETIME_LOCAL).to_string()
}

/// `parseDatetimeLocal` (the `YYYY-MM-DDTHH:mm` form).
fn parse_datetime(value: &str) -> Option<chrono::NaiveDateTime> {
    let v = value.trim();
    chrono::NaiveDateTime::parse_from_str(v.get(..16).unwrap_or(v), DATETIME_LOCAL).ok()
}

impl Visual {
    /// `setOnceDate`: keep the chosen time, change the day.
    fn set_once_date(&mut self, date: chrono::NaiveDate) {
        use chrono::Timelike;
        let (hour, minute) = parse_datetime(&self.datetime).map_or((self.hour, self.minute), |d| (d.hour(), d.minute()));
        self.set_once(date, hour, minute);
    }

    /// `setOnceTime`: keep the chosen day (today when none), change the time.
    fn set_once_time(&mut self, hour: u32, minute: u32) {
        let date = parse_datetime(&self.datetime).map_or_else(|| chrono::Local::now().date_naive(), |d| d.date());
        self.set_once(date, hour, minute);
    }

    fn set_once(&mut self, date: chrono::NaiveDate, hour: u32, minute: u32) {
        if let Some(at) = date.and_hms_opt(hour, minute, 0) {
            self.datetime = at.format(DATETIME_LOCAL).to_string();
            self.hour = hour;
            self.minute = minute;
        }
    }
}

/// date-fns `PPP` (`April 29th, 2026`).
fn format_ppp(date: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    let day = date.day();
    let suffix = match (day % 10, day % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{} {day}{suffix}, {}", date.format("%B"), date.year())
}

fn parse_schedule(kind: Option<&str>, value: Option<&str>) -> Visual {
    let base = Visual {
        frequency: "daily".into(),
        minute: 0,
        hour: 9,
        weekdays: vec![1],
        day_of_month: 1,
        datetime: default_datetime(chrono::Local::now().naive_local()),
    };
    if value.is_none_or(|v| v.trim().is_empty()) {
        return base;
    }
    match (kind, value) {
        (Some("datetime"), Some(v)) => Visual { frequency: "once".into(), datetime: v.to_string(), ..base },
        (Some("cron"), Some(v)) => {
            let p: Vec<&str> = v.split_whitespace().collect();
            if p.len() != 5 {
                return base;
            }
            let num = |x: &str, d: u32| if x == "*" { 0 } else { x.parse().unwrap_or(d) };
            let (minute, hour) = (num(p[0], 0), num(p[1], 9));
            if p[1] == "*" && p[2] == "*" && p[4] == "*" {
                Visual { frequency: "hourly".into(), minute, hour: 0, ..base }
            } else if p[2] == "*" && p[4] == "*" {
                Visual { frequency: "daily".into(), minute, hour, ..base }
            } else if p[2] == "*" {
                let days: Vec<u32> = p[4].split(',').filter_map(|d| d.parse().ok()).filter(|d| *d <= 6).collect();
                Visual { frequency: "weekly".into(), minute, hour, weekdays: if days.is_empty() { vec![1] } else { days }, ..base }
            } else if p[4] == "*" {
                Visual { frequency: "monthly".into(), minute, hour, day_of_month: p[2].parse().ok().filter(|d| (1..=31).contains(d)).unwrap_or(1), ..base }
            } else {
                base
            }
        }
        _ => base,
    }
}

fn to_stored(v: &Visual) -> (String, String) {
    let (m, h) = (v.minute, v.hour);
    match v.frequency.as_str() {
        "once" => ("datetime".into(), v.datetime.clone()),
        "hourly" => ("cron".into(), format!("{m} * * * *")),
        "weekly" => {
            let mut d = v.weekdays.clone();
            d.sort();
            ("cron".into(), format!("{m} {h} * * {}", d.iter().map(u32::to_string).collect::<Vec<_>>().join(",")))
        }
        "monthly" => ("cron".into(), format!("{m} {h} {} * *", v.day_of_month)),
        _ => ("cron".into(), format!("{m} {h} * * *")),
    }
}

fn describe(v: &Visual) -> String {
    let time = format!("{:02}:{:02}", v.hour, v.minute);
    match v.frequency.as_str() {
        "once" => match chrono::NaiveDateTime::parse_from_str(&v.datetime, "%Y-%m-%dT%H:%M") {
            Ok(d) => format!("Once on {} at {}", d.format("%B %-d, %Y"), d.format("%H:%M")),
            Err(_) => "Once".into(),
        },
        "hourly" if v.minute == 0 => "Every hour".into(),
        "hourly" => format!("Every hour at :{:02}", v.minute),
        "weekly" => format!("Weekly on {} at {time}", WEEKDAYS.iter().filter(|d| v.weekdays.contains(&d.0)).map(|d| &d.1[..3]).collect::<Vec<_>>().join(", ")),
        "monthly" => format!("Monthly on day {} at {time}", v.day_of_month),
        _ => format!("Every day at {time}"),
    }
}

// ---- the editor -------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Running,
    Success,
    Error,
}

enum Drag {
    Pan { start: (f32, f32), pan0: (f32, f32) },
    Node { id: String, start: (f32, f32), pos0: (f32, f32), moved: bool },
    Connect { source: String, at: (f32, f32) },
}

struct Panel {
    node_id: String,
    tab: &'static str,
    name: Entity<InputState>,
    fields: HashMap<String, FieldState>,
    _subs: Vec<Subscription>,
}

enum FieldState {
    Input(Entity<InputState>),
    Area(Entity<TextareaState>),
    Other,
}

pub struct WorkflowEditor {
    session: Arc<Session>,
    connection_id: i64,
    row: Option<Row>,
    tab_id: String,
    nodes: Vec<Value>,
    edges: Vec<Value>,
    schedule_enabled: bool,
    schedule_type: String,
    schedule_value: String,
    selected: Option<String>,
    panel: Option<Panel>,
    statuses: HashMap<String, Status>,
    history_open: bool,
    failures_only: bool,
    saving: bool,
    running: bool,
    last_outputs: Option<Vec<Value>>,
    pan: (f32, f32),
    zoom: f32,
    fitted: bool,
    viewport: Rc<Cell<Bounds<Pixels>>>,
    heights: Rc<std::cell::RefCell<HashMap<String, f32>>>,
    collapsed: HashMap<String, bool>,
    show_all: HashMap<String, bool>,
    drag: Option<Drag>,
    palette: Option<Entity<InputState>>,
    schedule: Option<Visual>,
    runs: Vec<RunRow>,
    selected_run: Option<String>,
    selected_output: Option<String>,
    create: Option<(Entity<InputState>, Entity<TextareaState>)>,
}

/// `parseEdges` (workflow-editor.tsx): legacy linear workflows chain their nodes
/// when the saved edge list is unreadable *or empty* — the column default and the
/// previous native editor both store `'[]'`.
fn parse_edges(raw: &str, nodes: &[Value]) -> Vec<Value> {
    let parsed: Vec<Value> = serde_json::from_str(if raw.is_empty() { "[]" } else { raw }).unwrap_or_default();
    if !parsed.is_empty() || nodes.len() < 2 {
        return parsed;
    }
    nodes.windows(2).map(|w| json!({ "id": format!("e-{}-{}", s(&w[0], "id"), s(&w[1], "id")), "source": s(&w[0], "id"), "target": s(&w[1], "id") })).collect()
}

impl WorkflowEditor {
    fn new(params: &Value, session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tab_id = params.get("baseId").or_else(|| params.get("id")).and_then(Value::as_str).unwrap_or("workflow").split("::pane::").next().unwrap_or("workflow").to_string();
        let wid = params.get("workflowId").and_then(Value::as_str).map(str::to_owned).or_else(|| tab_id.strip_prefix("workflow-").filter(|i| !i.is_empty()).map(str::to_owned));
        let mut row = wid.as_deref().and_then(load_row);
        if row.is_none() && params.get("create").and_then(Value::as_bool) == Some(true) {
            let id = wid.clone().unwrap_or_else(|| format!("wf_{}_{}", timestamp(), rand6()));
            let name = params.get("name").and_then(Value::as_str).unwrap_or("New Workflow").to_string();
            if let Ok(db) = open_db() {
                let now = timestamp();
                if db.execute("INSERT OR IGNORE INTO workflows(id, connection_id, name, description, nodes_json, edges_json, created_at, updated_at) VALUES (?1, ?2, ?3, '', '[]', '[]', ?4, ?4)", (&id, session.connection.id, &name, now)).is_ok() {
                    rexa_core::emit_studio(StudioEvent::WorkflowsChanged { connection_id: session.connection.id }, cx);
                }
            }
            row = load_row(&id);
        }
        let _ = window;
        let mut this = Self {
            connection_id: session.connection.id,
            session,
            row: None,
            tab_id,
            nodes: vec![],
            edges: vec![],
            schedule_enabled: false,
            schedule_type: "cron".into(),
            schedule_value: String::new(),
            selected: None,
            panel: None,
            statuses: HashMap::new(),
            history_open: false,
            failures_only: false,
            saving: false,
            running: false,
            last_outputs: None,
            pan: (0., 0.),
            zoom: 1.,
            fitted: false,
            viewport: Rc::new(Cell::new(Bounds::default())),
            heights: Default::default(),
            collapsed: HashMap::new(),
            show_all: HashMap::new(),
            drag: None,
            palette: None,
            schedule: None,
            runs: vec![],
            selected_run: None,
            selected_output: None,
            create: None,
        };
        if let Some(r) = row {
            this.load(r);
        }
        this
    }

    fn load(&mut self, r: Row) {
        let nodes: Vec<Value> = serde_json::from_str(&r.nodes).unwrap_or_default();
        let edges = parse_edges(&r.edges, &nodes);
        self.nodes = tidy(&nodes, &edges).unwrap_or(nodes);
        self.edges = edges;
        self.schedule_enabled = r.schedule_enabled;
        self.schedule_type = r.schedule_type.clone().unwrap_or_else(|| "cron".into());
        self.schedule_value = r.schedule_value.clone().unwrap_or_default();
        self.runs = load_runs(&r.id);
        self.row = Some(r);
    }

    fn wid(&self) -> String {
        self.row.as_ref().map(|r| r.id.clone()).unwrap_or_default()
    }

    // ---- graph edits ----

    fn select(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == id {
            return;
        }
        self.selected = id.clone();
        self.panel = id.and_then(|id| self.nodes.iter().find(|n| s(n, "id") == id).cloned()).map(|n| self.make_panel(&n, window, cx));
        cx.notify();
    }

    fn make_panel(&mut self, n: &Value, window: &mut Window, cx: &mut Context<Self>) -> Panel {
        let id = s(n, "id").to_string();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Enter node name...").default_value(s(n, "name").to_string()));
        let mut subs = vec![];
        let nid = id.clone();
        subs.push(cx.subscribe(&name, move |this, st, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let v = st.read(cx).value().to_string();
                if let Some(node) = this.nodes.iter_mut().find(|x| s(x, "id") == nid) {
                    node["name"] = json!(v);
                }
                cx.notify();
            }
        }));
        let mut fields = HashMap::new();
        if let Some(fs) = node_def(s(n, "type")).and_then(|d| d.get("fields")).and_then(Value::as_array) {
            for f in fs {
                let key = s(f, "key").to_string();
                let ty = s(f, "type");
                let cur = n.get("config").and_then(|c| c.get(&key)).cloned().or_else(|| if matches!(ty, "number" | "text") { f.get("defaultValue").cloned() } else { None }).unwrap_or(Value::Null);
                let text = match &cur {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let ph = s(f, "placeholder").to_string();
                let (nid, k2, ty2) = (id.clone(), key.clone(), ty.to_string());
                let on_change = move |this: &mut Self, v: String, cx: &mut Context<Self>| {
                    if let Some(node) = this.nodes.iter_mut().find(|x| s(x, "id") == nid) {
                        if !node.get("config").is_some_and(Value::is_object) {
                            node["config"] = json!({});
                        }
                        node["config"][&k2] = if ty2 == "number" { if v.is_empty() { Value::Null } else { v.parse::<f64>().map(|n| json!(n)).unwrap_or(json!(v)) } } else { json!(v) };
                    }
                    cx.notify();
                };
                let st = match ty {
                    "select" | "boolean" => FieldState::Other,
                    "code" | "textarea" | "json" | "expression" => {
                        let rows = if ty == "code" { 6 } else { 3 };
                        let e = cx.new(|cx| TextareaState::new(window, cx).auto_grow(rows, 16).placeholder(ph).default_value(text));
                        subs.push(cx.subscribe(&e, move |this, st, ev: &InputEvent, cx| {
                            if matches!(ev, InputEvent::Change) {
                                let v = st.read(cx).value().to_string();
                                on_change(this, v, cx);
                            }
                        }));
                        FieldState::Area(e)
                    }
                    _ => {
                        let ph = if ty == "datetime" { "YYYY-MM-DDTHH:MM".to_string() } else { ph };
                        let e = cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(text));
                        subs.push(cx.subscribe(&e, move |this, st, ev: &InputEvent, cx| {
                            if matches!(ev, InputEvent::Change) {
                                let v = st.read(cx).value().to_string();
                                on_change(this, v, cx);
                            }
                        }));
                        FieldState::Input(e)
                    }
                };
                fields.insert(key, st);
            }
        }
        Panel { node_id: id, tab: "config", name, fields, _subs: subs }
    }

    fn set_field(&mut self, node_id: &str, key: &str, v: Value, cx: &mut Context<Self>) {
        if let Some(node) = self.nodes.iter_mut().find(|x| s(x, "id") == node_id) {
            if !node.get("config").is_some_and(Value::is_object) {
                node["config"] = json!({});
            }
            node["config"][key] = v;
        }
        cx.notify();
    }

    fn delete_node(&mut self, id: &str, cx: &mut Context<Self>) {
        self.nodes.retain(|n| s(n, "id") != id);
        self.edges.retain(|e| s(e, "source") != id && s(e, "target") != id);
        if self.selected.as_deref() == Some(id) {
            self.selected = None;
            self.panel = None;
        }
        cx.notify();
    }

    fn add_node(&mut self, ty: &str, window: &mut Window, cx: &mut Context<Self>) {
        let def = node_def(ty);
        let id = format!("node_{}_{}", timestamp(), self.nodes.len() + 1);
        let attach = self.selected.clone().or_else(|| self.nodes.last().map(|n| s(n, "id").to_string()));
        let node = json!({ "id": id, "type": ty, "name": def.map(|d| s(d, "name")).unwrap_or(ty), "config": default_config(ty) });
        self.nodes.push(node);
        if let Some(a) = attach.filter(|_| !ty.starts_with("trigger-")) {
            self.edges.push(json!({ "id": format!("e-{a}-{id}"), "source": a, "target": id }));
        }
        if let Some(t) = tidy(&self.nodes, &self.edges) {
            self.nodes = t;
        }
        self.palette = None;
        self.fitted = false;
        self.selected = None;
        self.select(Some(id), window, cx);
    }

    fn tidy_layout(&mut self, cx: &mut Context<Self>) {
        let layout = layered_layout(&self.nodes, &self.edges);
        for n in &mut self.nodes {
            if let Some(p) = layout.get(s(n, "id")).copied() {
                set_pos(n, p);
            }
        }
        self.fitted = false;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.row.clone() else { return };
        self.saving = true;
        let name = row.name.clone();
        let r = open_db().and_then(|db| {
            db.execute(
                "UPDATE workflows SET name = ?2, nodes_json = ?3, edges_json = ?4, schedule_enabled = ?5, schedule_type = ?6, schedule_value = ?7, updated_at = ?8 WHERE id = ?1",
                (
                    &row.id,
                    &name,
                    serde_json::to_string(&self.nodes).unwrap_or_default(),
                    serde_json::to_string(&self.edges).unwrap_or_default(),
                    self.schedule_enabled as i64,
                    self.schedule_enabled.then(|| self.schedule_type.clone()),
                    self.schedule_enabled.then(|| self.schedule_value.clone()),
                    timestamp(),
                ),
            )
        });
        self.saving = false;
        match r {
            Ok(_) => {
                Toast::success("Workflow saved").show(cx);
                rexa_core::emit_studio(StudioEvent::RenameTab { tab: TabSpec::View { view: "workflow".into(), params: json!({ "id": self.tab_id }) }, title: name }, cx);
                rexa_core::emit_studio(StudioEvent::WorkflowsChanged { connection_id: self.connection_id }, cx);
            }
            Err(_) => {
                Toast::error("Failed to save workflow").show(cx);
            }
        }
        cx.notify();
    }

    /// Native runtime: walks the graph from its roots in topological order.
    /// Triggers, `db-query`, `http-web-search` and `util-log` run here; other node types report
    /// that they need the old app's JS runtime.
    fn run(&mut self, cx: &mut Context<Self>) {
        if self.running || self.nodes.is_empty() {
            return;
        }
        self.running = true;
        self.statuses.clear();
        self.last_outputs = None;
        let order: Vec<Value> = {
            let layout_depth = layered_layout(&self.nodes, &self.edges);
            let mut v = self.nodes.clone();
            v.sort_by(|a, b| {
                let (pa, pb) = (layout_depth.get(s(a, "id")).copied().unwrap_or((0., 0.)), layout_depth.get(s(b, "id")).copied().unwrap_or((0., 0.)));
                pa.0.partial_cmp(&pb.0).unwrap_or(std::cmp::Ordering::Equal).then(pa.1.partial_cmp(&pb.1).unwrap_or(std::cmp::Ordering::Equal))
            });
            v
        };
        let edges = self.edges.clone();
        let wid = self.wid();
        let driver = self.session.driver.clone();
        let run_id = format!("run_{}_{}", timestamp(), rand6());
        let started = timestamp();
        cx.spawn(async move |this, cx| {
            let mut outputs: Vec<Value> = vec![];
            let mut values: HashMap<String, Value> = HashMap::new();
            let mut failed: Option<String> = None;
            let roots_ok = |id: &str, values: &HashMap<String, Value>| edges.iter().filter(|e| s(e, "target") == id).all(|e| values.contains_key(s(e, "source")));
            for node in &order {
                let id = s(node, "id").to_string();
                let ty = s(node, "type").to_string();
                let name = s(node, "name").to_string();
                let input = edges.iter().find(|e| s(e, "target") == id).and_then(|e| values.get(s(e, "source"))).cloned().unwrap_or(Value::Null);
                let reachable = ty.starts_with("trigger-") || edges.iter().any(|e| s(e, "target") == id) && roots_ok(&id, &values);
                if failed.is_some() || !reachable {
                    outputs.push(json!({ "nodeId": id, "nodeName": name, "nodeType": ty, "output": null, "logs": [], "durationMs": 0, "skipped": true }));
                    continue;
                }
                this.update(cx, |this, cx| {
                    this.statuses.insert(id.clone(), Status::Running);
                    cx.notify();
                })
                .ok();
                let t0 = std::time::Instant::now();
                let mut logs: Vec<String> = vec![];
                let result: Result<Value, String> = match ty.as_str() {
                    t if t.starts_with("trigger-") => Ok(node.get("config").and_then(|c| c.get("initialData")).and_then(|v| v.as_str().and_then(|s| serde_json::from_str(s).ok()).or(Some(v.clone()))).unwrap_or(Value::Null)),
                    "db-query" | "db-execute" => {
                        let sql = node.get("config").and_then(|c| c.get("sql")).and_then(Value::as_str).unwrap_or("").to_string();
                        if sql.trim().is_empty() {
                            Err("SQL is required".into())
                        } else {
                            let d = driver.clone();
                            match runtime::spawn(async move { d.execute(&sql, 10_000).await }).await {
                                Ok(r) => Ok(Value::Array(r.rows.iter().map(|row| Value::Object(r.columns.iter().cloned().zip(row.iter().map(|c| c.as_str().map_or(Value::Null, |s| json!(s)))).collect())).collect())),
                                Err(e) => Err(format!("{e:#}")),
                            }
                        }
                    }
                    "http-web-search" => {
                        let cfg = node.get("config").cloned().unwrap_or(Value::Null);
                        match fill_input(s(&cfg, "query"), &input) {
                            Ok(query) => {
                                let n = cfg["numResults"].as_f64().map_or(5, |n| n as u64);
                                logs.push(format!("Searching the web for \"{query}\""));
                                let search = async move {
                                    let key = rexa_ai::settings::exa_api_key(&rexa_ai::settings::load());
                                    rexa_ai::web::search(&query, key.as_deref(), n).await
                                };
                                runtime::spawn(search).await.map(|mut r| r["results"].take()).map_err(|e| format!("{e:#}"))
                            }
                            Err(e) => Err(e),
                        }
                    }
                    "util-log" => {
                        let msg = node.get("config").and_then(|c| c.get("message")).and_then(Value::as_str).unwrap_or("$input");
                        let text = if msg.trim() == "$input" || msg.trim().is_empty() { serde_json::to_string_pretty(&input).unwrap_or_default() } else { msg.to_string() };
                        logs.push(text);
                        Ok(input.clone())
                    }
                    _ => Err(format!("\"{}\" nodes need the RexaDB workflow runtime and can't run in this build yet.", node_def(&ty).map(|d| s(d, "name")).unwrap_or(&ty))),
                };
                let ms = t0.elapsed().as_millis() as u64;
                let ok = result.is_ok();
                match result {
                    Ok(v) => {
                        values.insert(id.clone(), v.clone());
                        outputs.push(json!({ "nodeId": id, "nodeName": name, "nodeType": ty, "output": v, "logs": logs, "durationMs": ms }));
                    }
                    Err(e) => {
                        failed = Some(format!("Node \"{name}\" failed: {e}"));
                        outputs.push(json!({ "nodeId": id, "nodeName": name, "nodeType": ty, "output": null, "logs": logs, "error": e, "durationMs": ms }));
                    }
                }
                this.update(cx, |this, cx| {
                    this.statuses.insert(id.clone(), if ok { Status::Success } else { Status::Error });
                    cx.notify();
                })
                .ok();
            }
            let status = if failed.is_some() { "error" } else { "success" };
            if let Ok(db) = open_db() {
                db.execute(
                    "INSERT INTO workflow_runs(id, workflow_id, status, started_at, finished_at, nodes_output_json, error, trigger) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'manual')",
                    (&run_id, &wid, status, started, timestamp(), serde_json::to_string(&outputs).unwrap_or_default(), &failed),
                )
                .ok();
                db.execute("UPDATE workflows SET last_run_at = ?2 WHERE id = ?1", (&wid, started)).ok();
            }
            this.update(cx, |this, cx| {
                this.running = false;
                this.last_outputs = Some(outputs);
                this.runs = load_runs(&wid);
                this.selected_run = Some(run_id.clone());
                this.selected_output = None;
                match &failed {
                    None => {
                        Toast::success("Workflow completed successfully").show(cx);
                    }
                    Some(e) => {
                        Toast::error(e.clone()).show(cx);
                        this.history_open = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---- canvas helpers ----

    fn height_of(&self, id: &str) -> f32 {
        self.heights.borrow().get(id).copied().unwrap_or(170.)
    }

    fn fit(&mut self) {
        let vp = self.viewport.get();
        let (vw, vh) = (f32::from(vp.size.width), f32::from(vp.size.height));
        if vw <= 0. || self.nodes.is_empty() {
            return;
        }
        let pts: Vec<(f32, f32, f32)> = self.nodes.iter().map(|n| { let p = pos(n).unwrap_or((0., 0.)); (p.0, p.1, self.height_of(s(n, "id"))) }).collect();
        let x0 = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
        let y0 = pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
        let x1 = pts.iter().map(|p| p.0 + CARD_W).fold(f32::NEG_INFINITY, f32::max);
        let y1 = pts.iter().map(|p| p.1 + p.2).fold(f32::NEG_INFINITY, f32::max);
        let (bw, bh) = (x1 - x0, y1 - y0);
        let zoom = (vw / (bw * 1.4)).min(vh / (bh * 1.4)).clamp(0.5, 2.);
        self.zoom = zoom;
        self.pan = (vw / 2. - (x0 + bw / 2.) * zoom, vh / 2. - (y0 + bh / 2.) * zoom);
        self.fitted = true;
    }

    fn local(&self, p: gpui::Point<Pixels>) -> (f32, f32) {
        let vp = self.viewport.get();
        (f32::from(p.x - vp.origin.x), f32::from(p.y - vp.origin.y))
    }

    fn node_at(&self, p: (f32, f32)) -> Option<String> {
        self.nodes.iter().rev().find(|n| {
            let (x, y) = pos(n).unwrap_or((0., 0.));
            let (sx, sy) = (self.pan.0 + x * self.zoom, self.pan.1 + y * self.zoom);
            p.0 >= sx && p.0 <= sx + CARD_W * self.zoom && p.1 >= sy && p.1 <= sy + self.height_of(s(n, "id")) * self.zoom
        }).map(|n| s(n, "id").to_string())
    }

    fn on_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let dy = match e.delta {
            gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
            gpui::ScrollDelta::Lines(l) => l.y * 20.,
        };
        // d3-zoom defaultWheelDelta: -deltaY * 0.002 (×10 with ctrl), scale *= 2^delta.
        let k = if e.modifiers.control || e.modifiers.platform { 10. } else { 1. };
        let next = (self.zoom * 2f32.powf(dy * 0.002 * k)).clamp(0.5, 2.);
        let m = self.local(e.position);
        let world = ((m.0 - self.pan.0) / self.zoom, (m.1 - self.pan.1) / self.zoom);
        self.zoom = next;
        self.pan = (m.0 - world.0 * next, m.1 - world.1 * next);
        cx.notify();
    }

    fn on_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.local(e.position);
        self.drag = Some(Drag::Pan { start: p, pan0: self.pan });
        cx.notify();
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.local(e.position);
        let zoom = self.zoom;
        match self.drag.as_mut() {
            Some(Drag::Pan { start, pan0 }) => {
                self.pan = (pan0.0 + p.0 - start.0, pan0.1 + p.1 - start.1);
            }
            Some(Drag::Node { id, start, pos0, moved }) => {
                let (dx, dy) = (p.0 - start.0, p.1 - start.1);
                if dx.abs() + dy.abs() > 1. {
                    *moved = true;
                }
                if *moved {
                    let np = (pos0.0 + dx / zoom, pos0.1 + dy / zoom);
                    let id = id.clone();
                    if let Some(n) = self.nodes.iter_mut().find(|n| s(n, "id") == id) {
                        set_pos(n, np);
                    }
                }
            }
            Some(Drag::Connect { at, .. }) => *at = p,
            None => return,
        }
        cx.notify();
    }

    fn on_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.local(e.position);
        match self.drag.take() {
            Some(Drag::Pan { start, .. }) if (p.0 - start.0).abs() + (p.1 - start.1).abs() < 3. => self.select(None, window, cx),
            Some(Drag::Node { id, moved: false, .. }) => self.select(Some(id), window, cx),
            Some(Drag::Connect { source, .. }) => {
                if let Some(target) = self.node_at(p).filter(|t| *t != source) {
                    if !self.edges.iter().any(|e| s(e, "source") == source && s(e, "target") == target) {
                        self.edges.push(json!({ "id": format!("e-{source}-{target}-{}", timestamp()), "source": source, "target": target }));
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // ---- rendering ----

    fn render_card(&self, n: &Value, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let z = self.zoom;
        let zp = |v: f32| px(v * z);
        let id = s(n, "id").to_string();
        let def = node_def(s(n, "type"));
        let color = def.map(|d| hex(s(d, "color"))).unwrap_or(tw("zinc-500"));
        let icon_path = lucide_path(def.map(|d| s(d, "icon")).unwrap_or(""));
        let implemented = def.and_then(|d| d.get("implemented")).and_then(Value::as_bool) == Some(true);
        let header = category_label(def.map(|d| s(d, "category")).unwrap_or(""), def.map(|d| s(d, "name")).unwrap_or(s(n, "type")));
        let rows = preview_rows(n);
        let setup = needs_setup(n);
        let collapsed = self.collapsed.get(&id).copied().unwrap_or(false);
        let show_all = self.show_all.get(&id).copied().unwrap_or(false);
        let visible: Vec<String> = if show_all { rows.clone() } else { rows.iter().take(3).cloned().collect() };
        let hidden = rows.len() - visible.len();
        let selected = self.selected.as_deref() == Some(id.as_str());
        let status = self.statuses.get(&id).copied();
        let (x, y) = pos(n).unwrap_or((0., 0.));
        let this = cx.entity().downgrade();
        let heights = self.heights.clone();
        let hid = id.clone();
        let border = match status {
            Some(Status::Success) => with_alpha(tw("green-500"), 0.6),
            Some(Status::Error) => with_alpha(tw("red-500"), 0.6),
            Some(Status::Running) => with_alpha(tw("blue-500"), 0.6),
            None if selected => t.primary,
            None => t.border,
        };
        let text13 = |d: gpui::Div| d.text_size(zp(13.)).line_height(zp(19.5));
        let muted40 = with_alpha(t.muted, 0.4);
        let row_el = |text: String| {
            div()
                .flex()
                .items_center()
                .gap(zp(8.))
                .px(zp(12.))
                .py(zp(8.))
                .border_t(px(1.))
                .border_color(t.border)
                .child(div().size(zp(24.)).flex_shrink_0().flex().items_center().justify_center().rounded(zp(6.)).border(px(1.)).border_color(t.border).bg(with_alpha(t.muted, 0.6)).child(icon(icon_path.clone(), 14. * z, color)))
                .child(div().min_w_0().flex_1().truncate().font_family(rexa_ui::MONO).text_size(zp(12.)).line_height(zp(16.)).text_color(with_alpha(t.foreground, 0.8)).child(text))
        };
        let (ta, tb, tc, td, te) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
        let (ia, ib, ic, idd, ie) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let group = SharedString::from(format!("wfn-{id}"));
        div()
            .id(SharedString::from(format!("node-{id}")))
            .group(group.clone())
            .absolute()
            .left(px(self.pan.0 + x * z))
            .top(px(self.pan.1 + y * z))
            .w(zp(CARD_W))
            .cursor_pointer()
            .rounded(zp(16.))
            .border(px(1.))
            .when(selected && status.is_none(), |d| d.border_dashed().bg(with_alpha(t.primary, 0.06)))
            .when(!(selected && status.is_none()), |d| d.bg(t.card))
            .border_color(border)
            .p(zp(8.))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let p = this.local(e.position);
                let p0 = this.nodes.iter().find(|n| s(n, "id") == ia).and_then(pos).unwrap_or((0., 0.));
                this.drag = Some(Drag::Node { id: ia.clone(), start: p, pos0: p0, moved: false });
            }))
            .child(canvas(move |b, window, _| {
                let height = f32::from(b.size.height) / z;
                let previous = heights.borrow_mut().insert(hid.clone(), height);
                if previous.is_none_or(|previous| (previous - height).abs() > 0.01) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            // target handle
            .child(div().absolute().left(zp(-3.) - px(1.)).top(gpui::relative(0.5)).mt(zp(-4.)).size(zp(8.)).rounded_full().bg(t.muted_foreground))
            .child(
                div()
                    .id(SharedString::from(format!("hdr-{id}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(zp(6.))
                    .rounded(zp(10.))
                    .px(zp(8.))
                    .pb(zp(6.))
                    .pt(zp(4.))
                    .hover(|s| s.bg(with_alpha(t.muted, 0.5)))
                    .on_click(move |_, _, cx| {
                        let id = ib.clone();
                        ta.update(cx, |this, cx| {
                            let c = this.collapsed.entry(id).or_default();
                            *c = !*c;
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(icon(if collapsed { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" }, 14. * z, t.muted_foreground))
                    .child(text13(div()).min_w_0().flex_1().truncate().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(header))
                    .when(!implemented, |d| d.child(div().flex_shrink_0().rounded(zp(6.)).border(px(1.)).border_color(with_alpha(tw("blue-500"), 0.3)).bg(with_alpha(tw("blue-500"), 0.1)).px(zp(6.)).py(zp(2.)).text_size(zp(11.)).line_height(zp(11.)).font_weight(FontWeight::MEDIUM).text_color(if t.dark { tw("blue-300") } else { tw("blue-600") }).child("New")))
                    .when(implemented && setup, |d| {
                        let amber = if t.dark { tw("amber-300") } else { tw("amber-600") };
                        d.child(div().flex().flex_shrink_0().items_center().gap(zp(4.)).rounded(zp(6.)).border(px(1.)).border_color(with_alpha(tw("amber-500"), 0.3)).bg(with_alpha(tw("amber-500"), 0.1)).px(zp(6.)).py(zp(2.)).text_size(zp(11.)).line_height(zp(11.)).font_weight(FontWeight::MEDIUM).text_color(amber).child(icon("icons/triangle-alert.svg", 12. * z, amber)).child("Set up"))
                    })
                    .when(status == Some(Status::Success), |d| d.child(icon("icons/circle-check.svg", 14. * z, tw("green-500"))))
                    .when(status == Some(Status::Error), |d| d.child(icon("icons/circle-alert.svg", 14. * z, tw("red-500"))))
                    .when(status == Some(Status::Running), |d| d.child(icon("icons/loader-circle.svg", 14. * z, tw("blue-400")))),
            )
            .when(!collapsed, |d| {
                d.child(
                    div()
                        .overflow_hidden()
                        .rounded(zp(14.))
                        .border(px(1.))
                        .border_color(t.border)
                        .bg(muted40)
                        .child(
                            div()
                                .px(zp(12.))
                                .py(zp(10.))
                                .child(div().truncate().text_size(zp(13.)).line_height(zp(16.25)).font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(s(n, "name").to_string()))
                                .child(div().mt(zp(4.)).max_h(zp(34.4)).overflow_hidden().text_size(zp(12.5)).line_height(zp(17.2)).text_color(t.muted_foreground).child(def.map(|d| s(d, "description").to_string()).unwrap_or_else(|| s(n, "type").to_string()))),
                        )
                        .children(visible.into_iter().map(row_el))
                        .when(hidden > 0, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("more-{id}")))
                                    .flex()
                                    .items_center()
                                    .gap(zp(8.))
                                    .border_t(px(1.))
                                    .border_color(t.border)
                                    .px(zp(12.))
                                    .py(zp(8.))
                                    .text_size(zp(12.))
                                    .text_color(t.muted_foreground)
                                    .hover(|s| s.bg(with_alpha(t.muted, 0.5)).text_color(t.foreground))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(move |_, _, cx| {
                                        let id = ic.clone();
                                        tb.update(cx, |this, cx| {
                                            this.show_all.insert(id, true);
                                            cx.notify();
                                        })
                                        .ok();
                                    })
                                    .child(div().size(zp(24.)).flex().items_center().justify_center().rounded(zp(6.)).border(px(1.)).border_color(t.border).bg(with_alpha(t.muted, 0.6)).child(icon("icons/chevron-down.svg", 14. * z, t.muted_foreground)))
                                    .child(format!("Show {hidden} more")),
                            )
                        })
                        .when(show_all && rows.len() > 3, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("less-{id}")))
                                    .flex()
                                    .items_center()
                                    .gap(zp(8.))
                                    .border_t(px(1.))
                                    .border_color(t.border)
                                    .px(zp(12.))
                                    .py(zp(8.))
                                    .text_size(zp(12.))
                                    .text_color(t.muted_foreground)
                                    .hover(|s| s.bg(with_alpha(t.muted, 0.5)).text_color(t.foreground))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(move |_, _, cx| {
                                        let id = idd.clone();
                                        tc.update(cx, |this, cx| {
                                            this.show_all.insert(id, false);
                                            cx.notify();
                                        })
                                        .ok();
                                    })
                                    .child(div().size(zp(24.)).flex().items_center().justify_center().rounded(zp(6.)).border(px(1.)).border_color(t.border).bg(with_alpha(t.muted, 0.6)).child(icon("icons/chevron-up.svg", 14. * z, t.muted_foreground)))
                                    .child("Show less"),
                            )
                        })
                        .when(!implemented, |d| d.child(div().border_t(px(1.)).border_color(t.border).px(zp(12.)).py(zp(8.)).text_size(zp(11.)).text_color(if t.dark { tw("yellow-400") } else { tw("yellow-600") }).child("Not yet implemented"))),
                )
            })
            // delete (group-hover)
            .child(
                div()
                    .id(SharedString::from(format!("del-{id}")))
                    .absolute()
                    .right(zp(6.))
                    .top(zp(6.))
                    .rounded(zp(6.))
                    .p(zp(4.))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .hover(|s| s.bg(with_alpha(t.destructive, 0.1)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        let id = ie.clone();
                        td.update(cx, |this, cx| this.delete_node(&id, cx)).ok();
                    })
                    .child(icon("icons/trash.svg", 12. * z, t.muted_foreground)),
            )
            // source handle: drag to connect
            .child(
                div()
                    .id(SharedString::from(format!("src-{id}")))
                    .absolute()
                    .right(zp(-3.) - px(1.))
                    .top(gpui::relative(0.5))
                    .mt(zp(-4.))
                    .size(zp(8.))
                    .rounded_full()
                    .bg(color)
                    .cursor_crosshair()
                    .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let pos = e.position;
                        let id = id.clone();
                        te.update(cx, |this, cx| {
                            let p = this.local(pos);
                            this.drag = Some(Drag::Connect { source: id, at: p });
                            cx.notify();
                        })
                        .ok();
                    }),
            )
            .into_any_element()
    }

    fn edge_points(&self, e: &Value) -> Option<((f32, f32), (f32, f32), Hsla)> {
        let src = self.nodes.iter().find(|n| s(n, "id") == s(e, "source"))?;
        let dst = self.nodes.iter().find(|n| s(n, "id") == s(e, "target"))?;
        let z = self.zoom;
        let (a, b) = (pos(src).unwrap_or((0., 0.)), pos(dst).unwrap_or((0., 0.)));
        let sp = (self.pan.0 + (a.0 + CARD_W + 3.) * z, self.pan.1 + a.1 * z);
        let tp = (self.pan.0 + (b.0 - 3.) * z, self.pan.1 + b.1 * z);
        let src_color = node_def(s(src, "type")).map(|d| hex(s(d, "color"))).unwrap_or(tw("zinc-500"));
        let color = match self.statuses.get(s(src, "id")) {
            Some(Status::Success) => hex("#22c55e"),
            Some(Status::Error) => hex("#ef4444"),
            Some(Status::Running) => hex("#60a5fa"),
            None => src_color,
        };
        Some((sp, tp, color))
    }

    fn render_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        if !self.fitted && self.viewport.get().size.width > px(0.) && !self.heights.borrow().is_empty() {
            self.fit();
            window.refresh();
        }
        let z = self.zoom;
        let pan = self.pan;
        let vp = self.viewport.clone();
        let dot = t.border;
        let mut edges = vec![];
        for e in &self.edges {
            if let Some((a, b, color)) = self.edge_points(e) {
                edges.push((s(e, "id").to_string(), s(e, "source").to_string(), Some(s(e, "target").to_string()), a, b, color));
            }
        }
        if let Some(Drag::Connect { source, at }) = &self.drag {
            if let Some(src) = self.nodes.iter().find(|n| s(n, "id") == source) {
                let p = pos(src).unwrap_or((0., 0.));
                let sp = (pan.0 + (p.0 + CARD_W + 3.) * z, pan.1 + p.1 * z);
                edges.push((String::new(), source.clone(), None, sp, *at, t.muted_foreground));
            }
        }
        let paint_edges = edges.clone();
        let heights = self.heights.clone();
        let bg_canvas = canvas(
            move |b, window, _| {
                let previous = vp.replace(b);
                if (previous.size.width < px(450.)) != (b.size.width < px(450.)) {
                    window.refresh();
                }
            },
            move |b, _, window, _| {
                let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
                let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                // <Background variant=Dots gap={18} size={1.5} color=var(--border)>
                let gap = 18. * z;
                let r = 0.75 * z;
                let mut y = oy + pan.1.rem_euclid(gap);
                while y < oy + h {
                    let mut x = ox + pan.0.rem_euclid(gap);
                    while x < ox + w {
                        window.paint_quad(gpui::quad(Bounds::new(point(px(x - r), px(y - r)), gpui::size(px(2. * r), px(2. * r))), px(r), dot, px(0.), gpui::transparent_black(), gpui::BorderStyle::Solid));
                        x += gap;
                    }
                    y += gap;
                }
                // Every node has reported its current height by the paint phase.
                let heights = heights.borrow();
                let center_offset = |id: &str| heights.get(id).copied().unwrap_or(170.) * z / 2.;
                for (_, source, target, mut a, mut bb, color) in &paint_edges {
                    a.1 += center_offset(source);
                    bb.1 += target.as_deref().map_or(0., center_offset);
                    // getBezierPath (Right → Left), curvature 0.25.
                    let off = |d: f32| if d >= 0. { 0.5 * d } else { 0.25 * 25. * (-d).sqrt() };
                    let c1 = (a.0 + off(bb.0 - a.0), a.1);
                    let c2 = (bb.0 - off(bb.0 - a.0), bb.1);
                    let mut pb = PathBuilder::stroke(px(1.5)).dash_array(&[px(3.), px(6.)]);
                    pb.move_to(point(px(ox + a.0), px(oy + a.1)));
                    pb.cubic_bezier_to(point(px(ox + bb.0), px(oy + bb.1)), point(px(ox + c1.0), px(oy + c1.1)), point(px(ox + c2.0), px(oy + c2.1)));
                    if let Ok(p) = pb.build() {
                        window.paint_path(p, with_alpha(*color, 0.85));
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let mut root = div()
            .id("wf-canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(t.var_or("--shell-content-bg", t.studio_bg))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(bg_canvas);
        for n in self.nodes.clone() {
            root = root.child(self.render_card(&n, cx));
        }
        // Edge × buttons at the bezier midpoint.
        for (id, source, target, a, b, _) in edges {
            let Some(target) = target else { continue };
            let center_offset = (self.height_of(&source) + self.height_of(&target)) * z / 2.;
            let mid = ((a.0 + b.0) / 2., (a.1 + b.1 + center_offset) / 2.);
            let this = cx.entity().downgrade();
            root = root.child(
                div()
                    .id(SharedString::from(format!("edge-x-{id}")))
                    .absolute()
                    .left(px(mid.0 - 8.))
                    .top(px(mid.1 - 8.))
                    .size_4()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(t.border)
                    .bg(t.card)
                    .shadow_sm()
                    .text_color(t.muted_foreground)
                    .cursor_pointer()
                    .hover(|s| s.border_color(t.destructive).bg(with_alpha(t.destructive, 0.1)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        this.update(cx, |this, cx| {
                            this.edges.retain(|e| s(e, "id") != id);
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(icon("icons/x.svg", 10., t.muted_foreground)),
            );
        }
        if self.history_open { return root.into_any_element(); }
        // Canvas tools stay out of the history inspector.
        let (zi, zo, fv) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        let ctrl = |id: &'static str, path: &'static str, last: bool| {
            div()
                .id(id)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .bg(t.card)
                .when(!last, |d| d.border_b_1().border_color(t.border))
                .hover(|s| s.bg(t.muted))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(path, 12., with_alpha(t.foreground, 0.5)))
        };
        root = root.child(
            div()
                .absolute()
                .left(px(15.))
                .bottom(px(15.))
                .overflow_hidden()
                .rounded_full()
                .border_1()
                .border_color(t.border)
                .bg(t.card)
                .shadow_md()
                .child(ctrl("zoom-in", "icons/plus.svg", false).on_click(move |_, _, cx| {
                    zi.update(cx, |this, cx| {
                        this.zoom_by(1.2);
                        cx.notify();
                    })
                    .ok();
                }))
                .child(ctrl("zoom-out", "icons/minus.svg", false).on_click(move |_, _, cx| {
                    zo.update(cx, |this, cx| {
                        this.zoom_by(1. / 1.2);
                        cx.notify();
                    })
                    .ok();
                }))
                .child(ctrl("fit-view", "icons/maximize.svg", true).on_click(move |_, _, cx| {
                    fv.update(cx, |this, cx| {
                        this.fit();
                        cx.notify();
                    })
                    .ok();
                })),
        );
        let compact = self.viewport.get().size.width < px(450.);
        let (tidy_t, add_t) = (cx.entity().downgrade(), cx.entity().downgrade());
        root = root.child(
            div()
                .absolute()
                .right_4()
                .top_4()
                .rounded_full().p_1().bg(t.card).border_1().border_color(t.border).shadow_md()
                .flex()
                .items_center()
                .gap(px(6.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Button::new("wf-tidy").pill().aria_label("Tidy layout").ghost().size(ButtonSize::Sm).child(div().flex().items_center().gap(px(6.)).child(icon("icons/wand-sparkles.svg", 14., t.foreground)).when(!compact, |d| d.child("Tidy"))).on_click(move |_, _, cx| {
                    tidy_t.update(cx, |this, cx| this.tidy_layout(cx)).ok();
                }))
                .child(Button::new("wf-add").pill().secondary().size(ButtonSize::Sm).icon(IconName::Plus).aria_label("Add node").when(!compact, |b| b.label("Add node")).on_click(move |_, window, cx| {
                    add_t.update(cx, |this, cx| this.open_palette(window, cx)).ok();
                })),
        );
        root.into_any_element()
    }

    fn zoom_by(&mut self, f: f32) {
        let vp = self.viewport.get();
        let c = (f32::from(vp.size.width) / 2., f32::from(vp.size.height) / 2.);
        let world = ((c.0 - self.pan.0) / self.zoom, (c.1 - self.pan.1) / self.zoom);
        self.zoom = (self.zoom * f).clamp(0.5, 2.);
        self.pan = (c.0 - world.0 * self.zoom, c.1 - world.1 * self.zoom);
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = registry().nodes.iter().filter(|n| n.get("implemented").and_then(Value::as_bool) == Some(true)).count();
        let q = cx.new(|cx| InputState::new(window, cx).placeholder(format!("Search {n} node types...")));
        cx.subscribe(&q, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        q.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(q);
        cx.notify();
    }

    fn render_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let q = self.palette.clone()?;
        let t = cx.tokens().clone();
        let query = q.read(cx).value().to_lowercase();
        let impl_nodes: Vec<&Value> = registry().nodes.iter().filter(|n| n.get("implemented").and_then(Value::as_bool) == Some(true)).collect();
        let total = impl_nodes.len();
        let filtered: Vec<&Value> = impl_nodes.into_iter().filter(|n| query.is_empty() || s(n, "name").to_lowercase().contains(&query) || s(n, "description").to_lowercase().contains(&query) || s(n, "type").contains(&query)).collect();
        let order = ["trigger", "database", "data", "code", "http", "file", "flow", "notify", "ai", "transform", "utility"];
        let this = cx.entity().downgrade();
        let mut list = div().id("palette-list").flex_1().min_h_0().overflow_y_scroll().p(px(10.));
        if filtered.is_empty() {
            list = list.child(div().size_full().flex().items_center().justify_center().tw_text_sm().text_color(t.muted_foreground).child("No nodes match your search"));
        }
        for cat in order {
            let nodes: Vec<&&Value> = filtered.iter().filter(|n| s(n, "category") == cat).collect();
            if nodes.is_empty() {
                continue;
            }
            let cdef = registry().categories.iter().find(|c| s(c, "id") == cat);
            let mut group = div().mb_3().child(
                div().mb(px(6.)).flex().items_center().gap(px(6.)).px_1().child(div().size(px(6.)).rounded_full().bg(hex(cdef.map(|c| s(c, "color")).unwrap_or("#888")))).child(div().text_size(px(10.)).line_height(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted_foreground).child(rexa_ui::tracked_text::tracked(cdef.map(|c| s(c, "label")).unwrap_or(cat).to_uppercase(), 0.05))),
            );
            let mut col = div().flex().flex_col().gap(px(6.));
            for n in nodes {
                let color = s(n, "color");
                let ty = s(n, "type").to_string();
                let this = this.clone();
                col = col.child(
                    div()
                        .id(SharedString::from(format!("pal-{ty}")))
                        .flex()
                        .w_full()
                        .items_center()
                        .gap_3()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(with_alpha(t.border, 0.8))
                        .bg(t.card)
                        .px_3()
                        .py(px(10.))
                        .cursor_pointer()
                        .hover(|s| s.border_color(t.border).bg(with_alpha(t.accent, 0.4)))
                        .on_click(move |_, window, cx| {
                            let ty = ty.clone();
                            this.update(cx, |this, cx| this.add_node(&ty, window, cx)).ok();
                        })
                        .child(
                            div()
                                .size_8()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(with_alpha(hex(color), 0.55))
                                .bg(gpui::linear_gradient(145., gpui::linear_color_stop(hex(color), 0.), gpui::linear_color_stop(with_alpha(hex(color), 0.72), 1.)))
                                .shadow_sm()
                                .child(icon(lucide_path(s(n, "icon")), 14., gpui::white())),
                        )
                        .child(div().min_w_0().flex_1().child(div().truncate().tw_text_sm().line_height(px(17.5)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(s(n, "name").to_string())).child(div().mt(px(2.)).max_h(px(33.)).overflow_hidden().tw_text_xs().line_height(px(16.5)).text_color(t.muted_foreground).child(s(n, "description").to_string()))),
                );
            }
            group = group.child(col);
            list = list.child(group);
        }
        let close = this.clone();
        let close2 = this.clone();
        Some(
            div()
                .id("palette-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::hsla(0., 0., 0., 0.5))
                .occlude()
                .on_click(move |_, _, cx| {
                    close.update(cx, |this, cx| {
                        this.palette = None;
                        cx.notify();
                    })
                    .ok();
                })
                .child(
                    div()
                        .id("palette")
                        .relative()
                        .flex()
                        .flex_col()
                        .h(px(480.))
                        .w(px(420.))
                        .overflow_hidden()
                        .rounded(px(14.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.background)
                        .shadow_2xl()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .border_b_1()
                                .border_color(t.border)
                                .px_3()
                                .py(px(10.))
                                .child(div().flex_1().min_w_0().child(TextInput::new(&q).prefix(icon("icons/search.svg", 16., t.muted_foreground))))
                                .child(div().id("palette-x").size_8().flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|s| s.bg(t.accent)).child(icon("icons/x.svg", 16., t.muted_foreground)).on_click(move |_, _, cx| {
                                    close2
                                        .update(cx, |this, cx| {
                                            this.palette = None;
                                            cx.notify();
                                        })
                                        .ok();
                                })),
                        )
                        .child(list)
                        .child(div().border_t_1().border_color(t.border).px_3().py_2().text_size(px(10.)).line_height(px(15.)).text_color(t.muted_foreground).child(format!("{total} node types"))),
                )
                .into_any_element(),
        )
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.panel.as_ref()?;
        let node = self.nodes.iter().find(|n| s(n, "id") == panel.node_id)?.clone();
        let t = cx.tokens().clone();
        let def = node_def(s(&node, "type"));
        let this = cx.entity().downgrade();
        let Some(def) = def else {
            return Some(div().w_72().flex_shrink_0().h_full().border_l_1().border_color(t.border).flex().items_center().justify_center().tw_text_sm().text_color(t.muted_foreground).child(format!("Unknown node type: {}", s(&node, "type"))).into_any_element());
        };
        let implemented = def.get("implemented").and_then(Value::as_bool) == Some(true);
        let log = self.last_outputs.as_ref().and_then(|o| o.iter().find(|x| s(x, "nodeId") == panel.node_id));
        let (c1, c2, tab1, tab2) = (this.clone(), this.clone(), this.clone(), this.clone());
        let tab_btn = |id: &'static str, label: &'static str, active: bool| {
            div().id(id).border_b_2().border_color(if active { t.primary } else { gpui::transparent_black() }).px(px(10.)).py_2().tw_text_xs().font_weight(FontWeight::MEDIUM).cursor_pointer().when(active, |d| d.text_color(t.foreground)).when(!active, |d| d.text_color(t.muted_foreground).hover(|s| s.text_color(t.foreground))).child(label)
        };
        let mut body = div().id("panel-body").flex_1().min_h_0().overflow_y_scroll().p_4().flex().flex_col().gap_4();
        if panel.tab == "logs" {
            if let Some(o) = log {
                let duration = o["durationMs"].as_i64().map(|ms| format!(" · {}", elapsed(ms))).unwrap_or_default();
                body = body.child(div().tw_text_xs().text_color(t.muted_foreground).child(format!("Last run{duration}")))
                    .child(step_details(o, &t));
            } else {
                body = body.child(div().tw_text_xs().text_color(t.muted_foreground).child("No recent result for this node."));
            }
        } else {
            body = body.child(div().flex().flex_col().gap(px(6.)).child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).child("Node Name")).child(TextInput::new(&panel.name)));
            let fields = def.get("fields").and_then(Value::as_array).cloned().unwrap_or_default();
            if fields.is_empty() {
                body = body.child(div().tw_text_xs().text_color(t.muted_foreground).child(s(def, "description").to_string()));
            }
            for f in fields {
                let key = s(&f, "key").to_string();
                let ty = s(&f, "type").to_string();
                let required = f.get("required").and_then(Value::as_bool) == Some(true);
                let mut row = div().flex().flex_col().gap(px(6.)).child(div().flex().tw_text_xs().font_weight(FontWeight::MEDIUM).child(s(&f, "label").to_string()).when(required, |d| d.child(div().ml(px(2.)).text_color(t.destructive).child("*"))));
                let cur = node.get("config").and_then(|c| c.get(&key)).cloned().or_else(|| f.get("defaultValue").cloned()).unwrap_or(Value::Null);
                let nid = panel.node_id.clone();
                let this = this.clone();
                row = row.child(match (ty.as_str(), panel.fields.get(&key)) {
                    ("select", _) => {
                        let opts: Vec<_> = f.get("options").and_then(Value::as_array).cloned().unwrap_or_default().iter().map(|o| SelectOption::new(s(o, "value").to_string(), s(o, "label").to_string()).into()).collect();
                        let k = key.clone();
                        Select::new(SharedString::from(format!("f-{key}"))).entries(opts).value(Some(cur.as_str().unwrap_or("").to_string())).on_change(move |v, _, cx| {
                            let (nid, k) = (nid.clone(), k.clone());
                            this.update(cx, |this, cx| this.set_field(&nid, &k, json!(v.to_string()), cx)).ok();
                        })
                        .into_any_element()
                    }
                    ("boolean", _) => {
                        let k = key.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Checkbox::new(SharedString::from(format!("f-{key}"))).checked(cur.as_bool().unwrap_or(false)).on_change(move |v, _, cx| {
                                let (nid, k) = (nid.clone(), k.clone());
                                this.update(cx, |this, cx| this.set_field(&nid, &k, json!(v), cx)).ok();
                            }))
                            .child(div().tw_text_xs().child(s(&f, "label").to_string()))
                            .into_any_element()
                    }
                    (_, Some(FieldState::Area(st))) => div().when(matches!(ty.as_str(), "code" | "json"), |d| d.font_family(rexa_ui::MONO)).tw_text_xs().child(TextArea::new(st).min_h(80.)).into_any_element(),
                    (_, Some(FieldState::Input(st))) => TextInput::new(st).into_any_element(),
                    _ => div().into_any_element(),
                });
                if !s(&f, "hint").is_empty() {
                    row = row.child(div().text_size(px(10.)).line_height(px(13.75)).text_color(t.muted_foreground).child(s(&f, "hint").to_string()));
                }
                body = body.child(row);
            }
            if !implemented {
                let y = if t.dark { tw("yellow-400") } else { tw("yellow-700") };
                body = body.child(div().flex().items_start().gap_2().rounded(px(10.)).bg(with_alpha(tw("yellow-500"), 0.1)).p_3().tw_text_xs().text_color(y).child(icon("icons/circle-alert.svg", 14., y).mt(px(2.))).child("This node type is not yet implemented. You can configure it, but it will throw an error when the workflow runs."));
            }
        }
        Some(
            div()
                .w_72()
                .flex_shrink_0()
                .h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .border_l_1()
                .border_color(t.border)
                .bg(t.background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(t.border)
                        .px_4()
                        .py_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().size_6().flex().items_center().justify_center().rounded(px(4.)).bg(hex(s(def, "color"))).child(icon(lucide_path(s(def, "icon")), 14., gpui::white())))
                                .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child(s(def, "name").to_string()))
                                .when(!implemented, |d| d.child(div().rounded(px(4.)).bg(with_alpha(tw("yellow-500"), 0.1)).px(px(6.)).py(px(2.)).text_size(px(10.)).text_color(tw("yellow-600")).child("Coming Soon"))),
                        )
                        .child(div().id("panel-x").rounded(px(4.)).p_1().cursor_pointer().hover(|s| s.bg(t.accent)).child(icon("icons/x.svg", 16., t.muted_foreground)).on_click(move |_, window, cx| {
                            c1.update(cx, |this, cx| this.select(None, window, cx)).ok();
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(2.))
                        .border_b_1()
                        .border_color(t.border)
                        .px_4()
                        .pt_2()
                        .child(tab_btn("cfg-tab", "Config", panel.tab == "config").on_click(move |_, _, cx| {
                            tab1.update(cx, |this, cx| {
                                if let Some(p) = this.panel.as_mut() {
                                    p.tab = "config";
                                }
                                cx.notify();
                            })
                            .ok();
                        }))
                        .child(
                            tab_btn("log-tab", "Logs", panel.tab == "logs")
                                .when(log.is_some_and(|l| !s(l, "error").is_empty()), |d| d.child(div().ml_1().size(px(6.)).rounded_full().bg(t.destructive)))
                                .flex()
                                .items_center()
                                .on_click(move |_, _, cx| {
                                    tab2.update(cx, |this, cx| {
                                        if let Some(p) = this.panel.as_mut() {
                                            p.tab = "logs";
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        ),
                )
                .child(body)
                .child(div().border_t_1().border_color(t.border).p_3().child(Button::new("panel-done").outline().size(ButtonSize::Sm).label("Done").w_full().on_click(move |_, window, cx| {
                    c2.update(cx, |this, cx| this.select(None, window, cx)).ok();
                })))
                .into_any_element(),
        )
    }

    fn show_history(&mut self, cx: &mut Context<Self>) {
        self.history_open = true;
        self.runs = load_runs(&self.wid());
        self.selected_run = None;
        self.selected_output = None;
        cx.notify();
    }

    fn render_history(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let this = cx.entity().downgrade();
        let fmt_time = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format("%b %-d, %H:%M:%S").to_string()).unwrap_or_default();
        let detail = self.selected_run.as_ref().and_then(|id| self.runs.iter().find(|r| &r.id == id));
        let status = |state: &str| {
            let (glyph, color, label) = match state {
                "success" => ("icons/circle-check.svg", tw("green-600"), "Succeeded"),
                "error" | "failed" => ("icons/circle-x.svg", t.destructive, "Failed"),
                "running" => ("icons/loader-circle.svg", t.primary, "Running"),
                _ => ("icons/clock.svg", t.muted_foreground, state),
            };
            div().flex().items_center().gap_2().tw_text_xs().font_weight(FontWeight::MEDIUM)
                .child(icon(glyph, 14., color)).child(label.to_owned())
        };
        let close = this.clone();
        let back = this.clone();
        let refresh = this.clone();
        let filter = this.clone();
        let header = div().flex().flex_shrink_0().items_center().gap_2().px_3().h(px(48.))
            .border_b_1().border_color(t.border)
            .when(detail.is_some(), |d| d.child(Button::new("runs-back").ghost().size(ButtonSize::Sm)
                .child(icon("icons/arrow-left.svg", 15., t.foreground)).aria_label("Back to history")
                .on_click(move |_, _, cx| {
                    back.update(cx, |this, cx| {
                        this.selected_run = None;
                        this.selected_output = None;
                        cx.notify();
                    }).ok();
                })))
            .child(div().flex_1().min_w_0().truncate().tw_text_sm().font_weight(FontWeight::SEMIBOLD)
                .child(if detail.is_some() { "Run details" } else { "Run history" }))
            .when(detail.is_none() && !self.runs.is_empty(), |d| d.child(
                Button::new("runs-filter").ghost().size(ButtonSize::Sm)
                    .child(div().flex().items_center().gap_1()
                        .child(icon(if self.failures_only { "icons/check.svg" } else { "icons/list-filter.svg" }, 14.,
                            if self.failures_only { t.primary } else { t.muted_foreground }))
                        .child("Failed only"))
                    .on_click(move |_, _, cx| {
                        filter.update(cx, |this, cx| {
                            this.failures_only = !this.failures_only;
                            cx.notify();
                        }).ok();
                    })))
            .child(Button::new("runs-refresh").ghost().size(ButtonSize::Sm)
                .child(icon("icons/refresh-cw.svg", 14., t.muted_foreground)).aria_label("Refresh history")
                .on_click(move |_, _, cx| {
                    refresh.update(cx, |this, cx| {
                        this.runs = load_runs(&this.wid());
                        cx.notify();
                    }).ok();
                }))
            .child(Button::new("runs-close").ghost().size(ButtonSize::Sm)
                .child(icon("icons/x.svg", 15., t.foreground)).aria_label("Close history")
                .on_click(move |_, _, cx| {
                    close.update(cx, |this, cx| {
                        this.history_open = false;
                        cx.notify();
                    }).ok();
                }));
        let body = match detail {
            None => {
                let mut list = div().id("runs").flex_1().min_h_0().overflow_y_scroll().p_2();
                let mut count = 0;
                for r in &self.runs {
                    let failed = matches!(r.status.as_str(), "error" | "failed");
                    if self.failures_only && !failed { continue; }
                    count += 1;
                    let rid = r.id.clone();
                    let select = this.clone();
                    let summary = r.outputs.iter().find(|o| !s(o, "error").is_empty())
                        .map(|o| s(o, "nodeName").to_owned()).filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("{} step{}", r.outputs.len(), if r.outputs.len() == 1 { "" } else { "s" }));
                    list = list.child(div().id(SharedString::from(format!("run-{rid}")))
                        .flex().items_center().gap_3().rounded(px(8.)).px_3().py_2().cursor_pointer()
                        .hover(|style| style.bg(t.muted))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                            .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).child(fmt_time(r.started)))
                            .child(div().text_size(px(11.)).text_color(t.muted_foreground).truncate()
                                .child(format!("{} · {summary}", r.trigger))))
                        .child(div().w(px(100.)).child(status(&r.status)))
                        .child(div().w(px(60.)).text_right().tw_text_xs().text_color(t.muted_foreground)
                            .child(r.finished.map(|f| elapsed(f - r.started)).unwrap_or_default()))
                        .child(icon("icons/chevron-right.svg", 14., t.muted_foreground))
                        .on_click(move |_, _, cx| {
                            select.update(cx, |this, cx| {
                                this.selected_run = Some(rid.clone());
                                this.selected_output = None;
                                cx.notify();
                            }).ok();
                        }));
                }
                if count == 0 {
                    let message = if self.running { "Workflow running…" }
                        else if self.failures_only && !self.runs.is_empty() { "No failed runs in recent history" }
                        else { "Run the workflow to see its history" };
                    list = list.child(div().size_full().flex().flex_col().items_center().justify_center().gap_3()
                        .text_color(t.muted_foreground).tw_text_xs()
                        .child(icon("icons/history.svg", 28., t.muted_foreground)).child(message));
                }
                div().flex().flex_col().flex_1().min_h_0().child(list)
            }
            Some(r) => {
                let entry = selected_step(&r.outputs, self.selected_output.as_deref());
                let mut chips = div().id("run-steps").max_h(px(120.)).overflow_y_scroll().flex().flex_wrap().flex_shrink_0().items_center().gap_1().border_b_1().border_color(t.border).px_3().py_2();
                for o in &r.outputs {
                    let nid = s(o, "nodeId").to_string();
                    let active = entry.is_some_and(|step| s(step, "nodeId") == nid);
                    let skipped = o["skipped"].as_bool() == Some(true);
                    let this = this.clone();
                    let err = !s(o, "error").is_empty();
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!("chip-{nid}")))
                            .flex()
                            .items_center()
                            .gap_1()
                            .rounded(px(6.))
                            .px_2()
                            .py_1()
                            .text_size(px(11.))
                            .cursor_pointer()
                            .when(active, |d| d.bg(t.muted).text_color(t.foreground))
                            .when(!active, |d| d.text_color(t.muted_foreground))
                            .child(icon(if err { "icons/circle-x.svg" } else if skipped { "icons/skip-forward.svg" } else { "icons/circle-check.svg" },
                                12., if err { t.destructive } else if skipped { t.muted_foreground } else { tw("green-600") }))
                            .child(div().truncate().child(s(o, "nodeName").to_string()))
                            .on_click(move |_, _, cx| {
                                let nid = nid.clone();
                                this.update(cx, |this, cx| {
                                    this.selected_output = Some(nid);
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                let mut content = div().id("run-detail").flex_1().min_h_0().overflow_y_scroll().p_5().flex().flex_col().gap_4();
                if let Some(o) = entry {
                    let nid = s(o, "nodeId").to_string();
                    let exists = self.nodes.iter().any(|n| s(n, "id") == nid);
                    let edit = this.clone();
                    content = content.child(div().flex().items_center().gap_2().flex_shrink_0()
                        .child(div().flex_1().min_w_0().truncate().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(s(o, "nodeName").to_string()))
                        .when_some(o["durationMs"].as_i64(), |d, ms| d.child(div().tw_text_xs().text_color(t.muted_foreground).child(elapsed(ms))))
                        .when(exists, |d| d.child(Button::new("wf-open-step").outline().size(ButtonSize::Sm)
                            .child(div().flex().items_center().gap_1().child("Open node").child(icon("icons/arrow-up-right.svg", 14., t.foreground)))
                            .on_click(move |_, window, cx| {
                                edit.update(cx, |this, cx| {
                                    this.history_open = false;
                                    this.select(Some(nid.clone()), window, cx);
                                    if let Some(panel) = &mut this.panel {
                                        panel.tab = "config";
                                    }
                                    this.fitted = false;
                                    cx.notify();
                                }).ok();
                            }))));
                    content = content.child(step_details(o, &t));
                } else if r.error.is_none() {
                    content = content.child(div().tw_text_xs().text_color(t.muted_foreground).child("No steps recorded."));
                }
                let run_error = r.error.as_ref().filter(|e| !entry.is_some_and(|o| {
                    let cause = s(o, "error");
                    !cause.is_empty() && e.ends_with(cause)
                }));
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(div().h_10().flex_shrink_0().flex().items_center().gap_3().border_b_1().border_color(t.border).px_4()
                        .child(status(&r.status))
                        .child(div().tw_text_xs().text_color(t.muted_foreground).child(format!("{} · {}", fmt_time(r.started), r.trigger))))
                    .when_some(run_error, |d, e| d.child(div().flex_shrink_0().px_4().py_3().tw_text_xs().whitespace_normal().child(e.clone())))
                    .when(r.outputs.len() > 1, |d| d.child(chips))
                    .child(content)
            }
        };
        div().absolute().top(px(72.)).bottom(px(76.)).left_4().right_4()
            .flex().justify_center().items_start()
            .child(div().occlude().flex().flex_col().w_full().max_w(px(620.)).h_full().max_h(px(480.))
                .rounded(px(16.)).overflow_hidden().bg(t.background).border_1().border_color(t.border)
                .shadow_lg().child(header).child(body))
            .into_any_element()
    }

    fn render_schedule(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.schedule.clone()?;
        let t = cx.tokens().clone();
        let this = cx.entity().downgrade();
        let upd = |f: Box<dyn Fn(&mut Visual)>| {
            let this = this.clone();
            move |cx: &mut App| {
                this.update(cx, |this, cx| {
                    if let Some(v) = this.schedule.as_mut() {
                        f(v);
                    }
                    cx.notify();
                })
                .ok();
            }
        };
        let freq: Vec<_> = [("once", "Once"), ("hourly", "Hourly"), ("daily", "Daily"), ("weekly", "Weekly"), ("monthly", "Monthly")].iter().map(|(a, b)| SelectOption::new(*a, *b).into()).collect();
        let label = |s: &str| div().tw_text_sm().font_weight(FontWeight::MEDIUM).child(s.to_string());
        let mut body = div().py_1().flex().flex_col().gap_4().child(div().flex().flex_col().gap(px(6.)).child(label("Frequency")).child(Select::new("sch-freq").entries(freq).value(Some(v.frequency.clone())).on_change({
            let this = this.clone();
            move |val, _, cx| {
                this.update(cx, |this, cx| {
                    if let Some(v) = this.schedule.as_mut() {
                        v.frequency = val.to_string();
                    }
                    cx.notify();
                })
                .ok();
            }
        })));
        let once_at = if v.frequency == "once" { parse_datetime(&v.datetime) } else { None };
        if v.frequency == "once" {
            // Date: outline button + Popover/Calendar (schedule-builder.tsx).
            let selected = once_at.map(|d| {
                use chrono::Datelike;
                rexa_ui::calendar::Date::new(d.year(), d.month(), d.day())
            });
            let td = this.clone();
            let picker = rexa_ui::Popover::new("sch-date")
                .align(rexa_ui::Align::Start)
                .w(None)
                .p(0.)
                .trigger(
                    Button::new("sch-date-btn")
                        .outline()
                        .size(ButtonSize::Sm)
                        .w_full()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(once_at.is_none(), |d| d.text_color(t.muted_foreground))
                                .child(gpui_component::Icon::new(IconName::Calendar).size_4())
                                .child(once_at.map_or_else(|| "Pick a date".to_string(), |d| format_ppp(d.date()))),
                        ),
                )
                .content(move |ctl, _, _| {
                    let (td, ctl) = (td.clone(), ctl.clone());
                    rexa_ui::Calendar::new("sch-date-days").selected(selected).on_select(move |date, window, cx| {
                        if let Some(day) = chrono::NaiveDate::from_ymd_opt(date.year, date.month, date.day) {
                            td.update(cx, |this, cx| {
                                if let Some(v) = this.schedule.as_mut() {
                                    v.set_once_date(day);
                                }
                                cx.notify();
                            })
                            .ok();
                        }
                        ctl.close(window, cx);
                    })
                });
            body = body.child(div().flex().flex_col().gap(px(6.)).child(label("Date")).child(picker));
        }
        {
            use chrono::Timelike;
            let (hour, minute) = once_at.map_or((v.hour, v.minute), |d| (d.hour(), d.minute()));
            let hours: Vec<_> = (0..24).map(|h| SelectOption::new(h.to_string(), format!("{h:02}")).into()).collect();
            let mins: Vec<_> = (0..60).step_by(5).map(|m| SelectOption::new(m.to_string(), format!("{m:02}")).into()).collect();
            let (th, tm) = (this.clone(), this.clone());
            let mut grid = div().flex().gap_3();
            if v.frequency != "hourly" {
                grid = grid.child(div().flex_1().flex().flex_col().gap(px(6.)).child(label("Hour")).child(Select::new("sch-hour").entries(hours).value(Some(hour.to_string())).on_change(move |val, _, cx| {
                    th.update(cx, |this, cx| {
                        if let Some(v) = this.schedule.as_mut() {
                            let hour = val.parse().unwrap_or(9);
                            if v.frequency == "once" {
                                let minute = parse_datetime(&v.datetime).map_or(v.minute, |d| d.minute());
                                v.set_once_time(hour, minute);
                            } else {
                                v.hour = hour;
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })));
            }
            grid = grid.child(div().flex_1().flex().flex_col().gap(px(6.)).child(label("Minute")).child(Select::new("sch-min").entries(mins).value(Some(minute.to_string())).on_change(move |val, _, cx| {
                tm.update(cx, |this, cx| {
                    if let Some(v) = this.schedule.as_mut() {
                        let minute = val.parse().unwrap_or(0);
                        if v.frequency == "once" {
                            let hour = parse_datetime(&v.datetime).map_or(v.hour, |d| d.hour());
                            v.set_once_time(hour, minute);
                        } else {
                            v.minute = minute;
                        }
                    }
                    cx.notify();
                })
                .ok();
            })));
            body = body.child(grid);
        }
        if v.frequency != "once" {
            if v.frequency == "weekly" {
                let mut days = div().flex().flex_wrap().gap_1();
                for (d, name) in WEEKDAYS {
                    let on = v.weekdays.contains(d);
                    let f = upd(Box::new(move |v: &mut Visual| {
                        if let Some(i) = v.weekdays.iter().position(|x| x == d) {
                            v.weekdays.remove(i);
                        } else {
                            v.weekdays.push(*d);
                        }
                    }));
                    days = days.child(Button::new(SharedString::from(format!("wd-{d}"))).size(ButtonSize::Sm).when(!on, |b| b.outline()).label(&name[..3]).on_click(move |_, _, cx| f(cx)));
                }
                body = body.child(div().flex().flex_col().gap(px(6.)).child(label("Days")).child(days));
            }
            if v.frequency == "monthly" {
                let dom: Vec<_> = (1..=31).map(|d| SelectOption::new(d.to_string(), d.to_string()).into()).collect();
                let td = this.clone();
                body = body.child(div().flex().flex_col().gap(px(6.)).child(label("Day of month")).child(Select::new("sch-dom").entries(dom).value(Some(v.day_of_month.to_string())).on_change(move |val, _, cx| {
                    td.update(cx, |this, cx| {
                        if let Some(v) = this.schedule.as_mut() {
                            v.day_of_month = val.parse().unwrap_or(1);
                        }
                        cx.notify();
                    })
                    .ok();
                })));
            }
        }
        body = body.child(div().rounded(px(6.)).bg(with_alpha(t.muted, 0.5)).px_3().py_2().tw_text_xs().text_color(t.muted_foreground).child(describe(&v)));
        let (cancel, save, disable) = (this.clone(), this.clone(), this.clone());
        let dialog = Dialog::new()
            .title("Schedule workflow")
            .description("Apply your changes here, then save the workflow to update its schedule.")
            .max_w(448.)
            .child(body)
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when(self.schedule_enabled, |d| d.child(Button::new("sch-disable").ghost().size(ButtonSize::Sm)
                        .label("Disable schedule").on_click(move |_, _, cx| {
                            disable.update(cx, |this, cx| {
                                this.schedule_enabled = false;
                                this.schedule = None;
                                cx.notify();
                            }).ok();
                        })))
                    .child(Button::new("sch-cancel").ghost().size(ButtonSize::Sm).label("Cancel").on_click(move |_, _, cx| {
                        cancel
                            .update(cx, |this, cx| {
                                this.schedule = None;
                                cx.notify();
                            })
                            .ok();
                    }))
                    .child(Button::new("sch-save").size(ButtonSize::Sm).child(div().flex().items_center().gap(px(6.)).child(icon("icons/clock.svg", 14., gpui::white())).child("Apply schedule")).on_click(move |_, _, cx| {
                        save.update(cx, |this, cx| {
                            let Some(v) = this.schedule.clone() else { return };
                            let err = if v.frequency == "once" && v.datetime.trim().is_empty() { Some("Pick a date and time") } else if v.frequency == "weekly" && v.weekdays.is_empty() { Some("Pick at least one weekday") } else { None };
                            if let Some(e) = err {
                                Toast::error(e).show(cx);
                                return;
                            }
                            let (ty, val) = to_stored(&v);
                            this.schedule_type = ty;
                            this.schedule_value = val;
                            this.schedule_enabled = true;
                            this.schedule = None;
                            cx.notify();
                        })
                        .ok();
                    })),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().bg(gpui::hsla(0., 0., 0., 0.5)).occlude().child(dialog).into_any_element())
    }
}

impl gpui::Render for WorkflowEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let this = cx.entity().downgrade();
        if self.row.is_none() {
            let open = this.clone();
            return div()
                .relative()
                .size_full()
                .bg(t.studio_bg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .text_color(t.muted_foreground)
                .child(icon("icons/workflow.svg", 40., with_alpha(t.muted_foreground, 0.4)))
                .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child("Workflow not found"))
                .child(Button::new("wf-create").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("Create New Workflow").on_click(move |_, window, cx| {
                    open.update(cx, |this, cx| {
                        let n = cx.new(|cx| InputState::new(window, cx).placeholder("My Workflow"));
                        let d = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 6).placeholder("Describe what this workflow does..."));
                        cx.subscribe(&n, |_, _, _: &InputEvent, cx| cx.notify()).detach();
                        this.create = Some((n, d));
                        cx.notify();
                    })
                    .ok();
                }))
                .children(self.create.clone().map(|(n, d)| {
                    let (cancel, create) = (this.clone(), this.clone());
                    let empty = n.read(cx).value().trim().is_empty();
                    rexa_ui::Sheet::new()
                        .title("Create New Workflow")
                        .description("Create a new workflow to automate database tasks and processes.")
                        .child(div().flex().flex_col().gap_4().py_4().child(div().flex().flex_col().gap_2().child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("Workflow Name")).child(TextInput::new(&n))).child(div().flex().flex_col().gap_2().child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("Description (optional)")).child(TextArea::new(&d))))
                        .footer(
                            div()
                                .flex()
                                .gap_2()
                                .child(Button::new("wf-c-cancel").outline().label("Cancel").on_click(move |_, _, cx| {
                                    cancel
                                        .update(cx, |this, cx| {
                                            this.create = None;
                                            cx.notify();
                                        })
                                        .ok();
                                }))
                                .child(Button::new("wf-c-create").label("Create Workflow").disabled(empty).on_click(move |_, _, cx| {
                                    create
                                        .update(cx, |this, cx| {
                                            let Some((n, d)) = this.create.take() else { return };
                                            let id = format!("wf_{}_{}", timestamp(), rand6());
                                            let now = timestamp();
                                            let ok = open_db().and_then(|db| db.execute("INSERT INTO workflows(id, connection_id, name, description, nodes_json, edges_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, '[]', '[]', ?5, ?5)", (&id, this.connection_id, n.read(cx).value().trim(), d.read(cx).value().to_string(), now))).is_ok();
                                            if ok {
                                                if let Some(r) = load_row(&id) {
                                                    this.load(r);
                                                }
                                                rexa_core::emit_studio(StudioEvent::WorkflowsChanged { connection_id: this.connection_id }, cx);
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                })),
                        )
                })
                .map(|s| div().absolute().top_0().right_0().bottom_0().child(s)))
                .into_any_element();
        }

        // Keep the graph mounted when inspecting historical runs.
        let dock = || div().flex().items_center().gap_1().p(px(4.)).occlude()
            .rounded_full().border_1().border_color(t.border).bg(t.card).shadow_md();
        let compact = !self.nodes.is_empty() && self.viewport.get().size.width < px(450.);
        let history = self.history_open;
        let mut recent = div().flex().items_center().gap(px(3.)).ml_1();
        // Left to right, oldest to newest. The full history includes text labels.
        for run in self.runs.iter().take(8).rev() {
            let color = match run.status.as_str() {
                "success" => tw("green-600"),
                "error" | "failed" => t.destructive,
                _ => t.muted_foreground,
            };
            recent = recent.child(div().w(px(4.)).h(px(15.)).rounded_full().bg(color));
        }
        let navigation = dock().absolute().left_4().top_4().child(
            div().id("wf-navigator").flex().items_center().gap_2().px_2().h(px(30.))
                .rounded_full().cursor_pointer().hover(|style| style.bg(t.muted))
                .tw_text_xs().font_weight(FontWeight::MEDIUM)
                .child(icon(if history { "icons/arrow-left.svg" } else { "icons/history.svg" }, 15., t.foreground))
                .child(if history { "Canvas" } else { "History" })
                .when(!history && !compact && !self.runs.is_empty(), |d| d.child(recent))
                .when(!history, |d| d.child(icon("icons/chevron-down.svg", 12., t.muted_foreground)))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.history_open {
                        this.history_open = false;
                        cx.notify();
                    } else {
                        this.show_history(cx);
                    }
                })),
        );
        let schedule_hint = if self.schedule_enabled {
            describe(&parse_schedule(Some(&self.schedule_type), Some(&self.schedule_value)))
        } else {
            "Schedule workflow".to_string()
        };
        let schedule = Button::new("schedule-label").pill().ghost().size(ButtonSize::Sm).aria_label("Schedule workflow")
            .child(div().flex().items_center().gap_2()
                .child(icon("icons/calendar-clock.svg", 15., if self.schedule_enabled { t.primary } else { t.foreground }))
                .when(!compact, |d| d.child(if self.schedule_enabled { "Scheduled" } else { "Schedule" })
                    .child(icon("icons/chevron-down.svg", 12., t.muted_foreground))))
            .on_click(cx.listener(|this, _, _, cx| {
                this.schedule = Some(parse_schedule(Some(&this.schedule_type), Some(&this.schedule_value)));
                cx.notify();
            }));
        let actions = dock()
            .child(rexa_ui::Tooltip::studio(schedule_hint).id("wf-schedule-hint").child(schedule))
            .child(div().w(px(1.)).h_4().bg(t.border))
            .child(Button::new("wf-save").pill().ghost().size(ButtonSize::Sm).disabled(self.saving)
                .child(div().flex().items_center().gap_2().child(icon("icons/save.svg", 14., t.foreground))
                    .child(if self.saving { "Saving…" } else { "Save" }))
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))))
            .child(Button::new("wf-run").pill().size(ButtonSize::Sm).disabled(self.running || self.nodes.is_empty())
                .child(div().flex().items_center().gap_2()
                    .child(icon(if self.running { "icons/loader-circle.svg" } else { "icons/play.svg" }, 14.,
                        t.var_or("--primary-foreground", gpui::white())))
                    .child(if self.running { "Running…" } else { "Run" }))
                .on_click(cx.listener(|this, _, _, cx| this.run(cx))));
        let action_bar = div().absolute().left(if compact && !history { px(44.) } else { px(0.) }).right_0().bottom_4().flex().justify_center().child(actions);
        let content = {
            let main = if self.nodes.is_empty() {
                let add = this.clone();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(div().rounded_full().bg(t.muted).p_4().child(icon("icons/play.svg", 32., t.muted_foreground)))
                    .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child("No nodes yet"))
                    .child(div().tw_text_xs().text_color(t.muted_foreground).child("Add nodes to build your workflow"))
                    .child(Button::new("wf-first").pill().size(ButtonSize::Sm).label("Add First Node").on_click(move |_, window, cx| {
                        add.update(cx, |this, cx| this.open_palette(window, cx)).ok();
                    }))
                    .into_any_element()
            } else {
                self.render_canvas(window, cx)
            };
            let workspace = div().relative().flex_1().min_w_0().h_full().overflow_hidden()
                .child(main)
                .child(navigation)
                .when(self.history_open, |d| d.child(self.render_history(cx)))
                .child(action_bar);
            div().flex().flex_1().min_h_0().overflow_hidden().child(workspace)
                .when(!self.history_open, |d| d.children(self.render_panel(cx))).into_any_element()
        };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_up))
            .child(content)
            .children(self.render_schedule(cx))
            .children(self.render_palette(cx))
            .into_any_element()
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-workflows", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        if view != "workflow" {
            return None;
        }
        let params = params.clone();
        Some(Into::<AnyView>::into(cx.new(|cx| WorkflowEditor::new(&params, session, window, cx))))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_loads() {
        assert!(registry().nodes.len() > 100);
        assert_eq!(s(node_def("db-query").unwrap(), "name"), "SQL Query");
        assert_eq!(lucide_path("BarChart2"), "icons/chart-no-axes-column.svg");
        assert_eq!(lucide_path("FileSpreadsheet"), "icons/file-spreadsheet.svg");
        assert_eq!(lucide_path("Code2"), "icons/code-xml.svg");
    }
    #[test]
    fn input_references_fill_the_query() {
        let rows = json!([{"name":"Neon","n":3},{"name":"Exa"}]);
        assert_eq!(fill_input("news about $input.name.", &rows).unwrap(), "news about Neon.");
        assert_eq!(fill_input("$input[1].name vs $input[0].n", &rows).unwrap(), "Exa vs 3");
        assert_eq!(fill_input("$input", &json!("postgres")).unwrap(), "postgres");
        assert_eq!(fill_input("no refs, $inputs", &Value::Null).unwrap(), "no refs, $inputs");
        assert!(fill_input("$input.missing", &rows).is_err());
        assert!(fill_input("$input[9].name", &rows).is_err());
        assert!(fill_input("$input.name", &json!([])).is_err());
        let node = node_def("http-web-search").unwrap();
        assert_eq!(node["implemented"], true);
        assert_eq!(default_config("http-web-search"), json!({"numResults": 5}));
    }
    #[test]
    fn schedule_roundtrip() {
        let v = parse_schedule(Some("cron"), Some("15 9 * * 1,3"));
        assert_eq!(v.frequency, "weekly");
        assert_eq!(to_stored(&v).1, "15 9 * * 1,3");
        assert_eq!(describe(&parse_schedule(Some("cron"), Some("0 * * * *"))), "Every hour");
        assert_eq!(describe(&parse_schedule(Some("cron"), Some("30 8 * * *"))), "Every day at 08:30");
    }
    #[test]
    fn empty_saved_edges_chain_legacy_nodes() {
        let nodes = vec![json!({"id":"a"}), json!({"id":"b"}), json!({"id":"c"})];
        let chained = parse_edges("[]", &nodes);
        assert_eq!(chained.len(), 2);
        assert_eq!((s(&chained[1], "source"), s(&chained[1], "target")), ("b", "c"));
        assert_eq!(parse_edges("not json", &nodes).len(), 2);
        let saved = parse_edges(r#"[{"id":"e","source":"a","target":"c"}]"#, &nodes);
        assert_eq!(saved.len(), 1);
        assert!(parse_edges("[]", &nodes[..1]).is_empty());
    }
    #[test]
    fn run_selection_prefers_failure_unless_explicit() {
        let steps = [json!({"nodeId":"start"}), json!({"nodeId":"sql","error":"missing connection"})];
        assert_eq!(selected_step(&steps, None), Some(&steps[1]));
        assert_eq!(selected_step(&steps, Some("old")), Some(&steps[1]));
        assert_eq!(selected_step(&steps, Some("start")), Some(&steps[0]));
        assert_eq!(selected_step(&[], None), None);
        assert_eq!(elapsed(0), "<1 ms");
        assert_eq!(elapsed(65000), "1m 5s");
    }
    #[test]
    fn once_schedule_is_editable() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 2).unwrap().and_hms_opt(14, 37, 12).unwrap();
        assert_eq!(default_datetime(now), "2026-12-02T15:00");
        let mut v = parse_schedule(None, None);
        assert!(parse_datetime(&v.datetime).is_some(), "a new schedule starts with a valid date");
        v.frequency = "once".into();
        v.datetime = "2026-12-02T15:00".into();
        v.set_once_date(chrono::NaiveDate::from_ymd_opt(2027, 1, 3).unwrap());
        assert_eq!(v.datetime, "2027-01-03T15:00");
        v.set_once_time(8, 45);
        assert_eq!(v.datetime, "2027-01-03T08:45");
        assert_eq!(to_stored(&v), ("datetime".to_string(), "2027-01-03T08:45".to_string()));
        assert_eq!(parse_schedule(Some("datetime"), Some("2027-01-03T08:45")).datetime, "2027-01-03T08:45");
        assert_eq!(format_ppp(chrono::NaiveDate::from_ymd_opt(2026, 4, 1).unwrap()), "April 1st, 2026");
        assert_eq!(format_ppp(chrono::NaiveDate::from_ymd_opt(2026, 4, 12).unwrap()), "April 12th, 2026");
    }
    #[test]
    fn layout() {
        let nodes = vec![json!({"id":"a","type":"trigger-manual","config":{}}), json!({"id":"b","type":"db-query","config":{"sql":"x"}})];
        let edges = vec![json!({"id":"e","source":"a","target":"b"})];
        let t = tidy(&nodes, &edges).unwrap();
        assert_eq!(pos(&t[1]).unwrap().0, SPACING_X);
        assert!(sensitive("apiKey"));
        assert!(!sensitive("sql"));
    }
}
