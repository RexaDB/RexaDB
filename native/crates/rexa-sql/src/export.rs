//! Port of `formatResultsContent` (components/studio/sql-editor.tsx) and
//! lib/studio/clipboard-utils.ts: results as CSV / JSON / SQL INSERTs, plus a
//! Markdown table, and binary Excel / Parquet files (via `rexa-formats`).
//!
//! The original's rows are node-pg / driver JS values; ours are text cells,
//! so values are re-typed from the column type the way node-pg would hand
//! them over (int2/int4/float → numbers, bool → booleans, json → objects;
//! int8/numeric stay strings).

use rexa_drivers::{Cell, ColumnMeta, QueryResult, TypeCategory};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
    Sql,
    Markdown,
    /// Binary: use [`export_bytes`].
    Xlsx,
    /// Binary: use [`export_bytes`].
    Parquet,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => ".csv",
            ExportFormat::Json => ".json",
            ExportFormat::Sql => ".sql",
            ExportFormat::Markdown => ".md",
            ExportFormat::Xlsx => ".xlsx",
            ExportFormat::Parquet => ".parquet",
        }
    }

    pub fn is_binary(self) -> bool {
        matches!(self, ExportFormat::Xlsx | ExportFormat::Parquet)
    }
}

/// Column storage kinds for Excel / Parquet from the result's type metadata.
/// Arbitrary-precision numerics stay text so no digits are lost.
pub fn column_kinds(r: &QueryResult) -> Vec<rexa_formats::ColKind> {
    use rexa_formats::ColKind;
    (0..r.columns.len())
        .map(|i| {
            let m = r.column_type(i);
            let t = m.type_name.to_ascii_lowercase();
            match m.category {
                TypeCategory::Integer => ColKind::Int,
                TypeCategory::Decimal if t.contains("float") || t.contains("double") || t.contains("real") => ColKind::Float,
                TypeCategory::Boolean => ColKind::Bool,
                TypeCategory::Other if m.type_name.is_empty() || t == "unknown" => {
                    // No type info (e.g. SQLite expressions): infer from the values.
                    let one = rexa_formats::Table { columns: vec![r.columns[i].clone()], rows: r.rows.iter().map(|row| vec![row.get(i).and_then(|c| c.as_str()).map(str::to_string)]).collect() };
                    rexa_formats::infer_kinds(&one)[0]
                }
                _ => ColKind::Text,
            }
        })
        .collect()
}

/// The result as a `rexa-formats` table.
pub fn to_table(r: &QueryResult) -> rexa_formats::Table {
    rexa_formats::Table { columns: r.columns.clone(), rows: r.text_rows() }
}

/// File bytes for any format (text formats are UTF-8).
pub fn export_bytes(format: ExportFormat, r: &QueryResult) -> anyhow::Result<Vec<u8>> {
    let kinds = column_kinds(r);
    match format {
        ExportFormat::Xlsx => rexa_formats::write_xlsx_bytes(&to_table(r), "Results", Some(&kinds)),
        ExportFormat::Parquet => rexa_formats::write_parquet_bytes(&to_table(r), Some(&kinds)),
        text => Ok(format_results(text, r).into_bytes()),
    }
}

/// The JS value a driver would return for this cell.
pub fn cell_value(cell: &Cell, meta: &ColumnMeta) -> Value {
    let Cell::Text(s) = cell else { return Value::Null };
    let t = meta.type_name.to_ascii_lowercase();
    match meta.category {
        TypeCategory::Integer if !(t.contains("int8") || t.contains("bigint") || t.contains("int64")) => {
            s.parse::<i64>().map(Value::from).unwrap_or_else(|_| Value::String(s.clone()))
        }
        TypeCategory::Decimal if t.contains("float") || t.contains("double") || t.contains("real") => {
            s.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number).unwrap_or_else(|| Value::String(s.clone()))
        }
        TypeCategory::Boolean => match s.as_str() {
            "t" | "true" | "1" | "TRUE" => Value::Bool(true),
            "f" | "false" | "0" | "FALSE" => Value::Bool(false),
            _ => Value::String(s.clone()),
        },
        TypeCategory::Json => serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone())),
        _ => Value::String(s.clone()),
    }
}

/// `stableStringify`
fn stable_stringify(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// `formatDelimitedValue`
pub fn format_delimited_value(v: &Value, delimiter: &str) -> String {
    let raw = stable_stringify(v);
    if raw.is_empty() {
        return raw;
    }
    if raw.contains(['"', '\n', '\r']) || raw.contains(delimiter) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw
    }
}

/// `formatSqlLiteral`
pub fn format_sql_literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        other => format!("'{}'", stable_stringify(other).replace('\'', "''")),
    }
}

fn rows_as_values(r: &QueryResult) -> Vec<Vec<Value>> {
    let metas: Vec<ColumnMeta> = (0..r.columns.len()).map(|i| r.column_type(i)).collect();
    r.rows.iter().map(|row| row.iter().zip(&metas).map(|(c, m)| cell_value(c, m)).collect()).collect()
}

fn row_objects(r: &QueryResult, rows: Vec<Vec<Value>>) -> Vec<Value> {
    rows.into_iter()
        .map(|row| {
            let mut m = Map::new();
            for (k, v) in r.columns.iter().zip(row) {
                m.insert(k.clone(), v);
            }
            Value::Object(m)
        })
        .collect()
}

/// One statement's outcome for [`all_results_json`].
pub struct StatementResult<'a> {
    pub label: &'a str,
    pub query: &'a str,
    pub result: Option<&'a QueryResult>,
    pub error: Option<&'a str>,
}

/// Every result tab of a run in one JSON document: an array with, per
/// statement, its label and SQL, then its rows (as `Export as JSON` writes
/// them) or its error. `truncated` marks results cut at the row limit.
pub fn all_results_json(statements: &[StatementResult]) -> String {
    let items: Vec<Value> = statements
        .iter()
        .map(|s| {
            let mut m = Map::new();
            m.insert("label".into(), Value::String(s.label.to_string()));
            m.insert("query".into(), Value::String(s.query.to_string()));
            if let Some(e) = s.error {
                m.insert("error".into(), Value::String(e.to_string()));
            } else if let Some(r) = s.result {
                if !r.columns.is_empty() || !r.rows.is_empty() {
                    m.insert("rows".into(), Value::Array(row_objects(r, rows_as_values(r))));
                }
                if let Some(n) = r.affected {
                    m.insert("affectedRows".into(), Value::from(n));
                }
                if r.truncated {
                    m.insert("truncated".into(), Value::Bool(true));
                }
            }
            Value::Object(m)
        })
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_default()
}

pub fn format_results(format: ExportFormat, r: &QueryResult) -> String {
    let rows = rows_as_values(r);
    match format {
        // JSON.stringify(rows, null, 2)
        ExportFormat::Json => serde_json::to_string_pretty(&row_objects(r, rows)).unwrap_or_default(),
        ExportFormat::Csv => {
            let header = r.columns.iter().map(|c| format_delimited_value(&Value::String(c.clone()), ",")).collect::<Vec<_>>().join(",");
            let body = rows
                .iter()
                .map(|row| row.iter().map(|v| format_delimited_value(v, ",")).collect::<Vec<_>>().join(","))
                .collect::<Vec<_>>()
                .join("\n");
            format!("{header}\n{body}")
        }
        ExportFormat::Sql => {
            let cols = r.columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
            rows.iter()
                .map(|row| {
                    let vals = row.iter().map(format_sql_literal).collect::<Vec<_>>().join(", ");
                    format!("INSERT INTO exported_results ({cols}) VALUES ({vals});")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        ExportFormat::Markdown => {
            let esc = |s: String| s.replace('|', "\\|").replace('\n', " ");
            let mut out = format!("| {} |\n", r.columns.iter().map(|c| esc(c.clone())).collect::<Vec<_>>().join(" | "));
            out.push_str(&format!("| {} |\n", r.columns.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")));
            for row in &rows {
                let cells: Vec<String> =
                    row.iter().map(|v| if v.is_null() { "NULL".into() } else { esc(stable_stringify(v)) }).collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
            out
        }
        // Binary formats have no text form.
        ExportFormat::Xlsx | ExportFormat::Parquet => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result() -> QueryResult {
        QueryResult {
            columns: vec!["id".into(), "name".into()],
            rows: vec![
                vec![Cell::Text("1".into()), Cell::Text("a,b".into())],
                vec![Cell::Text("2".into()), Cell::Null],
            ],
            column_types: vec![ColumnMeta::new("id", "int4"), ColumnMeta::new("name", "text")],
            ..Default::default()
        }
    }

    #[test]
    fn formats() {
        let r = result();
        assert_eq!(format_results(ExportFormat::Csv, &r), "id,name\n1,\"a,b\"\n2,");
        assert!(format_results(ExportFormat::Json, &r).contains("\"id\": 1"));
        assert_eq!(
            format_results(ExportFormat::Sql, &r).lines().next().unwrap(),
            "INSERT INTO exported_results (\"id\", \"name\") VALUES (1, 'a,b');"
        );
        assert!(format_results(ExportFormat::Markdown, &r).contains("| 2 | NULL |"));
    }

    #[test]
    fn all_results() {
        let r = result();
        let dml = QueryResult { affected: Some(3), ..Default::default() };
        let json = all_results_json(&[
            StatementResult { label: "Result 1", query: "select 1", result: Some(&r), error: None },
            StatementResult { label: "Result 2", query: "update t set x = 1", result: Some(&dml), error: None },
            StatementResult { label: "Result 3", query: "select nope", result: None, error: Some("no such column") },
        ]);
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v[0]["rows"][1]["id"], 2);
        assert_eq!(v[0]["rows"][0]["name"], "a,b");
        assert!(v[1].get("rows").is_none());
        assert_eq!(v[1]["affectedRows"], 3);
        assert_eq!(v[2]["error"], "no such column");
        assert_eq!(v[2]["query"], "select nope");
    }

    #[test]
    fn binary_formats() {
        let r = result();
        assert_eq!(column_kinds(&r), vec![rexa_formats::ColKind::Int, rexa_formats::ColKind::Text]);
        let x = export_bytes(ExportFormat::Xlsx, &r).unwrap();
        assert!(x.starts_with(b"PK"), "xlsx is a zip");
        let p = export_bytes(ExportFormat::Parquet, &r).unwrap();
        assert!(p.starts_with(b"PAR1") && p.ends_with(b"PAR1"));
        assert_eq!(export_bytes(ExportFormat::Csv, &r).unwrap(), b"id,name\n1,\"a,b\"\n2,");
    }
}
