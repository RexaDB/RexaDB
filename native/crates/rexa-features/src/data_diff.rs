//! Data diff: compare a table's *rows* across two connections (staging vs.
//! prod, a Neon branch vs. main) or two tables, keyed by primary key, and
//! generate the SQL that makes the target match the source.
//!
//! Rows are joined in memory by key (not by sort order, which differs between
//! engines and collations). Values are compared after light normalisation so
//! `1.50` = `1.5`, `t` = `true` = `1` and `2024-01-01 00:00:00+00` =
//! `2024-01-01T00:00:00Z` don't show up as changes.

use anyhow::{bail, Result};
use rexa_drivers::{Dialect, Driver, TableRef};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

pub type Row = Vec<Option<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    /// Only in the source → INSERT into the target.
    Added,
    /// Only in the target → DELETE from the target.
    Removed,
    /// In both with different values → UPDATE the target.
    Changed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowDiff {
    pub kind: DiffKind,
    pub key: Vec<Option<String>>,
    pub source: Option<Row>,
    pub target: Option<Row>,
    /// Column names that differ (Changed only).
    pub changed: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiffReport {
    pub columns: Vec<String>,
    pub key_columns: Vec<String>,
    pub source_rows: usize,
    pub target_rows: usize,
    pub same: usize,
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub diffs: Vec<RowDiff>,
    /// A side hit the row limit; the diff covers a prefix only.
    pub truncated: bool,
    /// Columns only on one side (not compared).
    pub source_only_columns: Vec<String>,
    pub target_only_columns: Vec<String>,
}

impl DiffReport {
    pub fn is_identical(&self) -> bool {
        self.added == 0 && self.removed == 0 && self.changed == 0
    }
}

/// Normalise a value for comparison.
pub fn normalize(v: &str) -> String {
    let t = v.trim();
    match t {
        "t" | "true" | "TRUE" | "True" => return "true".into(),
        "f" | "false" | "FALSE" | "False" => return "false".into(),
        _ => {}
    }
    if let Ok(f) = t.parse::<f64>() {
        if f.is_finite() && t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E')) {
            return if f.fract() == 0. && f.abs() < 1e15 { format!("{}", f as i64) } else { format!("{f}") };
        }
    }
    // Timestamps: `T`/space, trailing `Z`/`+00`/`+00:00`, `.000` fractions.
    if t.len() >= 19 && t.as_bytes().get(4) == Some(&b'-') && matches!(t.as_bytes().get(10), Some(b'T') | Some(b' ')) {
        let mut s = t.replacen('T', " ", 1);
        for suffix in ["Z", "+00:00", "+00"] {
            if let Some(x) = s.strip_suffix(suffix) {
                s = x.to_string();
                break;
            }
        }
        if let Some(dot) = s.find('.') {
            let frac = s[dot + 1..].trim_end_matches('0').to_string();
            s = if frac.is_empty() { s[..dot].to_string() } else { format!("{}.{frac}", &s[..dot]) };
        }
        return s;
    }
    t.to_string()
}

fn same_value(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a == b || normalize(a) == normalize(b),
        _ => false,
    }
}

fn key_of(row: &Row, idx: &[usize]) -> String {
    idx.iter().map(|&i| row.get(i).cloned().flatten().map(|v| normalize(&v)).unwrap_or_else(|| "\u{0}NULL".into())).collect::<Vec<_>>().join("\u{1f}")
}

/// Compare two row sets that share `columns` (same order), keyed by `key_idx`.
pub fn diff_rows(columns: &[String], key_idx: &[usize], source: &[Row], target: &[Row]) -> DiffReport {
    let mut report = DiffReport {
        columns: columns.to_vec(),
        key_columns: key_idx.iter().map(|&i| columns[i].clone()).collect(),
        source_rows: source.len(),
        target_rows: target.len(),
        ..Default::default()
    };
    let target_by_key: HashMap<String, &Row> = target.iter().map(|r| (key_of(r, key_idx), r)).collect();
    let mut seen = std::collections::HashSet::new();
    for s in source {
        let k = key_of(s, key_idx);
        seen.insert(k.clone());
        let key: Vec<Option<String>> = key_idx.iter().map(|&i| s.get(i).cloned().flatten()).collect();
        match target_by_key.get(&k) {
            None => {
                report.added += 1;
                report.diffs.push(RowDiff { kind: DiffKind::Added, key, source: Some(s.clone()), target: None, changed: vec![] });
            }
            Some(t) => {
                let changed: Vec<String> = (0..columns.len()).filter(|i| !same_value(&s.get(*i).cloned().flatten(), &t.get(*i).cloned().flatten())).map(|i| columns[i].clone()).collect();
                if changed.is_empty() {
                    report.same += 1;
                } else {
                    report.changed += 1;
                    report.diffs.push(RowDiff { kind: DiffKind::Changed, key, source: Some(s.clone()), target: Some((*t).clone()), changed });
                }
            }
        }
    }
    for t in target {
        if !seen.contains(&key_of(t, key_idx)) {
            report.removed += 1;
            let key = key_idx.iter().map(|&i| t.get(i).cloned().flatten()).collect();
            report.diffs.push(RowDiff { kind: DiffKind::Removed, key, source: None, target: Some(t.clone()), changed: vec![] });
        }
    }
    report
}

fn lit(dialect: Dialect, v: &Option<String>) -> String {
    match v {
        None => "NULL".into(),
        Some(s) => dialect.quote_str(s),
    }
}

/// Statements that make `target_table` match the source. `deletes` = also
/// remove rows that only exist in the target.
pub fn sync_sql(report: &DiffReport, dialect: Dialect, target_table: &str, deletes: bool) -> Vec<String> {
    let q = |c: &str| dialect.quote_ident(c);
    let where_key = |key: &[Option<String>]| {
        report
            .key_columns
            .iter()
            .zip(key)
            .map(|(c, v)| match v {
                None => format!("{} IS NULL", q(c)),
                Some(_) => format!("{} = {}", q(c), lit(dialect, v)),
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let cols = report.columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    for d in &report.diffs {
        match d.kind {
            DiffKind::Added => {
                let row = d.source.as_ref().map(|r| r.iter().map(|v| lit(dialect, v)).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                out.push(format!("INSERT INTO {target_table} ({cols}) VALUES ({row});"));
            }
            DiffKind::Changed => {
                let Some(src) = &d.source else { continue };
                let sets = d
                    .changed
                    .iter()
                    .filter_map(|c| report.columns.iter().position(|x| x == c).map(|i| format!("{} = {}", q(c), lit(dialect, &src[i]))))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push(format!("UPDATE {target_table} SET {sets} WHERE {};", where_key(&d.key)));
            }
            DiffKind::Removed if deletes => out.push(format!("DELETE FROM {target_table} WHERE {};", where_key(&d.key))),
            DiffKind::Removed => {}
        }
    }
    out
}

/// One side of a comparison.
#[derive(Clone)]
pub struct Side {
    pub driver: Arc<dyn Driver>,
    pub schema: String,
    pub table: String,
}

async fn column_names(side: &Side) -> Result<Vec<String>> {
    Ok(side.driver.table_structure(&TableRef::new(&side.schema, &side.table)).await?.into_iter().map(|c| c.column_name).collect())
}

async fn fetch(side: &Side, columns: &[String], key: &[String], limit: usize) -> Result<(Vec<Row>, bool)> {
    let d = side.driver.dialect();
    let sql = format!(
        "SELECT {} FROM {} ORDER BY {}",
        columns.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", "),
        d.table_ref(&side.schema, &side.table),
        key.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")
    );
    let r = match side.driver.execute_readonly(&sql, limit).await {
        Ok(r) => r,
        Err(_) => side.driver.execute(&sql, limit).await?,
    };
    Ok((r.text_rows(), r.truncated || r.rows.len() >= limit))
}

/// Diff `source` against `target` (at most `limit` rows per side). The key is
/// the source's primary key; tables without one are compared as row sets.
pub async fn diff_tables(source: &Side, target: &Side, limit: usize) -> Result<DiffReport> {
    let src_cols = column_names(source).await?;
    let dst_cols = column_names(target).await?;
    if src_cols.is_empty() {
        bail!("Source table {}.{} not found.", source.schema, source.table);
    }
    if dst_cols.is_empty() {
        bail!("Target table {}.{} not found.", target.schema, target.table);
    }
    let dst_set: BTreeSet<&String> = dst_cols.iter().collect();
    let common: Vec<String> = src_cols.iter().filter(|c| dst_set.contains(c)).cloned().collect();
    if common.is_empty() {
        bail!("The tables have no columns in common.");
    }
    let mut key = source.driver.primary_key(&TableRef::new(&source.schema, &source.table)).await.unwrap_or_default();
    key.retain(|k| common.contains(k));
    if key.is_empty() {
        key = common.clone();
    }
    let key_idx: Vec<usize> = key.iter().filter_map(|k| common.iter().position(|c| c == k)).collect();
    let (src_rows, t1) = fetch(source, &common, &key, limit).await?;
    let (dst_rows, t2) = fetch(target, &common, &key, limit).await?;
    let mut report = diff_rows(&common, &key_idx, &src_rows, &dst_rows);
    report.truncated = t1 || t2;
    report.source_only_columns = src_cols.iter().filter(|c| !common.contains(c)).cloned().collect();
    report.target_only_columns = dst_cols.iter().filter(|c| !common.contains(c)).cloned().collect();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(v: &[Option<&str>]) -> Row {
        v.iter().map(|x| x.map(str::to_string)).collect()
    }

    #[test]
    fn normalizes() {
        assert_eq!(normalize("1.50"), "1.5");
        assert_eq!(normalize("10.0"), "10");
        assert_eq!(normalize("t"), normalize("true"));
        assert_eq!(normalize("2024-01-01 10:00:00+00"), normalize("2024-01-01T10:00:00Z"));
        assert_eq!(normalize("2024-01-01 10:00:00.000"), "2024-01-01 10:00:00");
        assert_eq!(normalize("007"), "7"); // numeric text compares numerically
    }

    #[test]
    fn diffs_and_syncs() {
        let cols = vec!["id".to_string(), "name".to_string(), "price".to_string()];
        let src = vec![r(&[Some("1"), Some("a"), Some("1.50")]), r(&[Some("2"), Some("b"), Some("2")]), r(&[Some("3"), Some("c"), None])];
        let dst = vec![r(&[Some("1"), Some("a"), Some("1.5")]), r(&[Some("2"), Some("B"), Some("2")]), r(&[Some("4"), Some("d"), Some("4")])];
        let rep = diff_rows(&cols, &[0], &src, &dst);
        assert_eq!((rep.same, rep.added, rep.removed, rep.changed), (1, 1, 1, 1));
        let changed = rep.diffs.iter().find(|d| d.kind == DiffKind::Changed).unwrap();
        assert_eq!(changed.changed, vec!["name"]);
        let sql = sync_sql(&rep, Dialect::Postgres, "\"t\"", true);
        assert_eq!(
            sql,
            vec![
                "UPDATE \"t\" SET \"name\" = 'b' WHERE \"id\" = '2';".to_string(),
                "INSERT INTO \"t\" (\"id\", \"name\", \"price\") VALUES ('3', 'c', NULL);".to_string(),
                "DELETE FROM \"t\" WHERE \"id\" = '4';".to_string(),
            ]
        );
        assert_eq!(sync_sql(&rep, Dialect::Postgres, "\"t\"", false).len(), 2);
    }

    #[test]
    fn keyless_tables_compare_as_sets() {
        let cols = vec!["a".to_string()];
        let rep = diff_rows(&cols, &[0], &[r(&[Some("x")])], &[r(&[Some("x")]), r(&[Some("y")])]);
        assert_eq!((rep.same, rep.added, rep.removed), (1, 0, 1));
    }
}
