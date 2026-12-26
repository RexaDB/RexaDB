//! The `create_dashboard` agent tool: validates every widget by running it the
//! way the dashboard will, lays the widgets out, then saves the dashboard.

use anyhow::{bail, ensure, Context, Result};
use rexa_drivers::{Cell, Driver, QueryResult, DEFAULT_ROW_LIMIT};
use serde_json::{json, Value};
use uuid::Uuid;

const TYPES: [&str; 5] = ["metric", "table", "bar-chart", "area-chart", "pie-chart"];
const LIMIT: usize = 24;
const MAX_BARS: usize = 12;
const MAX_SLICES: usize = 8;
const MAX_POINTS: usize = 120;
const MAX_SERIES: usize = 3;

pub fn tool() -> Value {
    json!({
        "name":"create_dashboard",
        "description":format!("Save a new dashboard in the active RexaDB connection. Only call when requested. Every query is executed and checked first; if any widget fails, nothing is saved and all problems are returned, so fix them and call again. Layout is automatic: metrics on top, then charts, then tables, each in the order given (with an odd number of charts the first one is full width, so put the most important chart first). Prefer 3-4 metrics, 2-4 charts and at most 1-2 tables, each answering a different question. Query result shapes: metric = one row with the current value, plus optionally the previous period's value as a second column to show a % change. bar-chart = label, number; at most {MAX_BARS} rows, for comparing categories. pie-chart = label, positive number; at most {MAX_SLICES} rows, for shares of a whole. area-chart = time label, then 1-{MAX_SERIES} numbers; 2-{MAX_POINTS} rows sorted oldest first, for trends. table = only the useful columns, with a LIMIT. Always put the label column first and format it short (e.g. 'Jan 05'). This saves the layout locally without changing the source database."),
        "inputSchema":{"type":"object","required":["name","widgets"],"properties":{
            "name":{"type":"string"},
            "widgets":{"type":"array","minItems":1,"maxItems":LIMIT,"items":{
                "type":"object","required":["title","widgetType","query"],"properties":{
                    "title":{"type":"string","description":"Short human-readable title"},
                    "widgetType":{"type":"string","enum":TYPES},
                    "query":{"type":"string","description":"One read-only SQL statement"},
                    "allowEmpty":{"type":"boolean","description":"Accept a query that has no data yet. Only set when the user explicitly wants this widget anyway."}
                }
            }}
        }},
        "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false}
    })
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key}"))
}

/// Which columns a chart plots: the label column and the numeric value columns.
/// A column is numeric when all of its non-blank cells are numbers. When every
/// column is numeric (`SELECT year, count(*)`), the first one is the label; a
/// lone numeric column has no label.
pub fn chart_columns(r: &QueryResult) -> (Option<usize>, Vec<usize>) {
    let is_numeric = |c: usize| {
        let mut cells = r.rows.iter().filter_map(|row| row.get(c)?.as_str()).map(str::trim).filter(|s| !s.is_empty()).peekable();
        cells.peek().is_some() && cells.all(|s| s.parse::<f64>().is_ok())
    };
    let mut numeric: Vec<usize> = (0..r.columns.len()).filter(|&c| is_numeric(c)).collect();
    let label = match (0..r.columns.len()).find(|c| !numeric.contains(c)) {
        Some(c) => Some(c),
        None if numeric.len() > 1 => Some(numeric.remove(0)),
        None => None,
    };
    (label, numeric)
}

/// Whether the dashboard can draw `r` as a `kind` widget.
fn check_result(kind: &str, r: &QueryResult, allow_empty: bool) -> Result<()> {
    let (rows, cols) = (r.rows.len(), r.columns.len());
    if rows == 0 {
        ensure!(allow_empty, "the query returned no rows. Use data that exists, or drop this widget");
        return Ok(());
    }
    match kind {
        "table" => return Ok(()),
        "metric" => {
            ensure!(rows == 1 && cols <= 2, "a metric needs one row with the value and optionally the previous value, got {rows} rows and {cols} columns");
            ensure!(allow_empty || !r.rows[0].first().is_none_or(Cell::is_null), "the value is NULL. Use data that exists, COALESCE it, or drop this widget");
            return Ok(());
        }
        _ => {}
    }
    let (label, values) = chart_columns(r);
    ensure!(
        label == Some(0) && !values.is_empty() && values.len() + 1 == cols,
        "a {kind} needs a label column first and only numeric columns after it, got: {}",
        r.columns.join(", ")
    );
    let max_series = if kind == "area-chart" { MAX_SERIES } else { 1 };
    ensure!(values.len() <= max_series, "a {kind} shows at most {max_series} numeric column(s), got {}", values.len());
    match kind {
        "area-chart" => {
            ensure!(rows >= 2 || allow_empty, "an area-chart needs at least 2 rows to draw a line. Use a finer time bucket or a metric");
            ensure!(rows <= MAX_POINTS, "an area-chart shows at most {MAX_POINTS} rows, got {rows}. Use a coarser time bucket");
        }
        "bar-chart" => ensure!(rows <= MAX_BARS, "a bar-chart shows at most {MAX_BARS} rows, got {rows}. Keep the top ones, or use an area-chart for a time series"),
        "pie-chart" => {
            ensure!(rows <= MAX_SLICES, "a pie-chart shows at most {MAX_SLICES} rows, got {rows}. Group the rest as 'Other' or use a bar-chart");
            let positive = |row: &Vec<Cell>| row[values[0]].as_str().and_then(|s| s.trim().parse::<f64>().ok()).is_some_and(|v| v.is_finite() && v > 0.);
            ensure!(r.rows.iter().all(positive), "every pie-chart value must be greater than 0");
        }
        _ => {}
    }
    Ok(())
}

async fn widget(driver: &dyn Driver, w: &Value) -> Result<Value> {
    let title = text(w, "title")?;
    let kind = text(w, "widgetType")?;
    ensure!(TYPES.contains(&kind), "unsupported widgetType {kind}. Use one of: {}", TYPES.join(", "));
    let sql = text(w, "query")?.trim_end_matches(';').trim();
    crate::sql_guards::ensure_read_only_sql(sql)?;
    crate::sql_guards::ensure_single_statement(sql, driver.dialect())?;
    // The same call the dashboard makes when it opens.
    let result = driver.execute_readonly(sql, DEFAULT_ROW_LIMIT).await?;
    check_result(kind, &result, w["allowEmpty"].as_bool().unwrap_or(false))?;
    Ok(json!({"id":Uuid::new_v4().to_string(),"title":title,"widgetType":kind,"query":sql,"content":"","conditions":[]}))
}

/// Place widgets in aligned rows on the dashboard's 40px grid: metrics (up to 4
/// per row), charts (2 per row, an odd first one full width), then the rest full
/// width. The list is reordered to match what is on screen.
pub fn layout(widgets: &mut Vec<Value>) {
    const ORIGIN: usize = 40;
    // Divisible by 1, 2, 3 and 4 columns that are each a multiple of 40.
    const WIDTH: usize = 960;
    let group = |w: &Value| match w["widgetType"].as_str().unwrap_or("") {
        "metric" => 0,
        "sparkline" | "pie-chart" => 1,
        k if k.contains("chart") => 1,
        _ => 2,
    };
    widgets.sort_by_key(group);
    let count = |g| widgets.iter().filter(|w| group(w) == g).count();
    let (metrics, charts, rest) = (count(0), count(1), count(2));

    let mut rows: Vec<(usize, usize)> = Vec::new(); // (columns, height)
    let metric_rows = metrics.div_ceil(4);
    rows.extend((0..metric_rows).map(|i| (metrics / metric_rows + usize::from(i < metrics % metric_rows), 160)));
    rows.extend((charts % 2 == 1).then_some((1, 320)));
    rows.extend((0..charts / 2).map(|_| (2, 320)));
    rows.extend((0..rest).map(|_| (1, 320)));

    let (mut y, mut items) = (ORIGIN, widgets.iter_mut());
    for (columns, height) in rows {
        let width = WIDTH / columns;
        for (i, w) in items.by_ref().take(columns).enumerate() {
            w["x"] = json!(ORIGIN + i * width);
            w["y"] = json!(y);
            w["width"] = json!(width);
            w["height"] = json!(height);
        }
        y += height;
    }
}

async fn definition(driver: &dyn Driver, args: &Value) -> Result<Value> {
    let name = text(args, "name")?;
    let input = args["widgets"].as_array().context("Expected widgets")?;
    ensure!(
        (1..=LIMIT).contains(&input.len()),
        "Expected 1 to {LIMIT} widgets"
    );
    let (mut widgets, mut problems) = (Vec::new(), Vec::new());
    for (i, w) in input.iter().enumerate() {
        match widget(driver, w).await {
            Ok(w) => widgets.push(w),
            Err(e) => problems.push(format!("- Widget {} \"{}\": {e:#}", i + 1, w["title"].as_str().unwrap_or(""))),
        }
    }
    if !problems.is_empty() {
        bail!("Dashboard not saved. Fix these widgets and call create_dashboard again with the full list:\n{}", problems.join("\n"));
    }
    layout(&mut widgets);
    Ok(
        json!({"id":Uuid::new_v4().to_string(),"name":name,"folderId":null,"isShared":false,"widgets":widgets}),
    )
}

pub async fn create(driver: &dyn Driver, connection: i64, args: &Value) -> Result<Value> {
    let d = definition(driver, args).await?;
    let result = json!({"id":d["id"],"name":d["name"],"saved":true});
    rexa_store::Store::open()?.append_dashboard(connection, d)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(columns: &[&str], rows: &[&[&str]]) -> QueryResult {
        QueryResult {
            columns: columns.iter().map(|c| c.to_string()).collect(),
            rows: rows.iter().map(|r| r.iter().map(|c| Cell::Text(c.to_string())).collect()).collect(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn validate_before_saving() {
        let path = std::env::temp_dir().join(format!("rexa-dashboard-{}.db", Uuid::new_v4()));
        let driver = rexa_drivers::connect_detect("sqlite", path.to_str().unwrap()).await.unwrap();
        driver.execute("CREATE TABLE sessions (plan TEXT, seconds INTEGER)", 1).await.unwrap();
        driver.execute("INSERT INTO sessions VALUES ('free', 5), ('pro', 9)", 1).await.unwrap();
        let args = |kind: &str, sql: &str| json!({"name":"Usage","widgets":[{"title":"Sessions","widgetType":kind,"query":sql}]});

        let ok = definition(&*driver, &args("metric", "SELECT count(*) FROM sessions;")).await.unwrap();
        assert_eq!(ok["widgets"][0]["query"], "SELECT count(*) FROM sessions");
        assert_eq!(ok["widgets"][0]["width"], 960);
        assert!(definition(&*driver, &args("table", "SELECT * FROM sessions WHERE plan <> ';'")).await.is_ok());
        for (kind, sql) in [
            ("metric", "DELETE FROM sessions"),
            ("metric", "SELECT 1; DROP TABLE sessions"),
            ("metric", ""),
            ("metric", "SELECT missing FROM sessions"),
            ("metric", "SELECT sum(seconds) FROM sessions WHERE plan = 'none'"),
            ("bar-chart", "SELECT plan FROM sessions"),
            ("table", "SELECT * FROM sessions WHERE plan = 'none'"),
        ] {
            assert!(definition(&*driver, &args(kind, sql)).await.is_err(), "{kind}: {sql}");
        }
        let mut empty = args("table", "SELECT * FROM sessions WHERE plan = 'none'");
        empty["widgets"][0]["allowEmpty"] = json!(true);
        assert!(definition(&*driver, &empty).await.is_ok());

        // Every broken widget is reported at once.
        let mut two = args("metric", "SELECT a FROM sessions");
        two["widgets"].as_array_mut().unwrap().push(json!({"title":"Plans","widgetType":"gauge","query":"SELECT 1"}));
        let error = definition(&*driver, &two).await.unwrap_err().to_string();
        assert!(error.contains("Widget 1 \"Sessions\"") && error.contains("Widget 2 \"Plans\""), "{error}");
        drop(driver);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn picks_chart_columns() {
        assert_eq!(chart_columns(&result(&["year", "n"], &[&["2024", "7"], &["2025", "9"]])), (Some(0), vec![1]));
        assert_eq!(chart_columns(&result(&["name", "n"], &[&["123", "7"], &["bob", "9"]])), (Some(0), vec![1]));
        assert_eq!(chart_columns(&result(&["n", "name"], &[&["7", "bob"]])), (Some(1), vec![0]));
        assert_eq!(chart_columns(&result(&["n"], &[&["7"]])), (None, vec![0]));
    }

    #[test]
    fn checks_result_shapes() {
        let ok = |kind, r: &QueryResult| check_result(kind, r, false).is_ok();
        let pair = result(&["day", "n"], &[&["Mon", "3"], &["Tue", "4"]]);
        assert!(ok("bar-chart", &pair) && ok("area-chart", &pair) && ok("pie-chart", &pair));
        assert!(!ok("metric", &pair));
        assert!(!ok("bar-chart", &result(&["n", "day"], &[&["3", "Mon"]])));
        assert!(!ok("area-chart", &result(&["day", "n"], &[&["Mon", "3"]])));
        assert!(!ok("pie-chart", &result(&["day", "n"], &[&["Mon", "0"]])));
        let many: Vec<&[&str]> = vec![&["a", "1"]; MAX_BARS + 1];
        assert!(!ok("bar-chart", &result(&["day", "n"], &many)));
    }

    #[test]
    fn layout_is_aligned_and_never_overlaps() {
        for (metrics, charts, tables) in [(1, 1, 1), (4, 2, 1), (5, 3, 2), (7, 4, 0), (0, 0, 3), (24, 0, 0)] {
            let mut widgets = Vec::new();
            for (kind, count) in [("table", tables), ("bar-chart", charts), ("metric", metrics)] {
                widgets.extend((0..count).map(|_| json!({"widgetType":kind})));
            }
            layout(&mut widgets);
            let boxes: Vec<[u64; 4]> = widgets.iter().map(|w| ["x", "y", "width", "height"].map(|k| w[k].as_u64().unwrap())).collect();
            for (i, a) in boxes.iter().enumerate() {
                assert!(a.iter().all(|v| v % 40 == 0));
                assert!(a[0] + a[2] <= 1000);
                for b in &boxes[..i] {
                    assert!(a[0] >= b[0] + b[2] || b[0] >= a[0] + a[2] || a[1] >= b[1] + b[3] || b[1] >= a[1] + a[3]);
                }
            }
            // No holes: the widgets cover the full width of every row.
            let area: u64 = boxes.iter().map(|b| b[2] * b[3]).sum();
            let bottom = boxes.iter().map(|b| b[1] + b[3]).max().unwrap();
            assert_eq!(area, 960 * (bottom - 40));
        }
    }
}
