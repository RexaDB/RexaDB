//! Binary table formats for import/export: Excel (`.xlsx`) and Apache Parquet.
//!
//! Every RexaDB result is text cells (`Option<String>`, `None` = SQL NULL), so
//! this crate works on that shape. Column types are inferred from the values
//! (or given by the caller) so numbers and booleans land in Excel / Parquet as
//! real numbers and booleans instead of strings.

use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;

/// A rectangular text table. `None` cells are SQL NULL.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
}

/// Storage type for one column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColKind {
    Int,
    Float,
    Bool,
    Text,
}

/// Formats this crate can read and write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xlsx,
    Parquet,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Xlsx => "xlsx",
            Format::Parquet => "parquet",
        }
    }

    /// `xlsx` / `parquet` (also accepts `xls`, `ods`, `pq` and a leading dot).
    pub fn from_name(name: &str) -> Option<Format> {
        match name.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "xlsx" | "xls" | "xlsm" | "ods" | "excel" => Some(Format::Xlsx),
            "parquet" | "pq" => Some(Format::Parquet),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Format> {
        path.extension().and_then(|e| e.to_str()).and_then(Format::from_name)
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "t" | "true" | "TRUE" | "True" => Some(true),
        "f" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

fn is_int(s: &str) -> bool {
    // Leading zeros ("007", zip codes) are identifiers, not numbers.
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && !(digits.len() > 1 && digits.starts_with('0')) && s.parse::<i64>().is_ok()
}

fn is_float(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    let lead_zero = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
    !lead_zero && s.parse::<f64>().is_ok_and(f64::is_finite) && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'e' | b'E' | b'+'))
}

/// Infer each column's kind: a column is numeric/boolean only when every
/// non-NULL value parses as one. All-NULL columns are text.
pub fn infer_kinds(t: &Table) -> Vec<ColKind> {
    (0..t.columns.len())
        .map(|i| {
            let values: Vec<&str> = t.rows.iter().filter_map(|r| r.get(i).and_then(|c| c.as_deref())).collect();
            if values.is_empty() {
                ColKind::Text
            } else if values.iter().all(|v| is_int(v)) {
                ColKind::Int
            } else if values.iter().all(|v| is_float(v)) {
                ColKind::Float
            } else if values.iter().all(|v| parse_bool(v).is_some()) {
                ColKind::Bool
            } else {
                ColKind::Text
            }
        })
        .collect()
}

fn kinds_for(t: &Table, kinds: Option<&[ColKind]>) -> Vec<ColKind> {
    match kinds {
        Some(k) if k.len() == t.columns.len() => k.to_vec(),
        _ => infer_kinds(t),
    }
}

// ── Excel ───────────────────────────────────────────────────────────────────

/// Excel caps a cell at 32,767 characters.
const XLSX_MAX_CELL: usize = 32_767;

fn sheet_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\')).take(31).collect();
    let cleaned = cleaned.trim_matches('\'').trim().to_string();
    if cleaned.is_empty() {
        "Sheet1".into()
    } else {
        cleaned
    }
}

/// Write `t` as a one-sheet workbook (bold, frozen header row).
pub fn write_xlsx_bytes(t: &Table, sheet: &str, kinds: Option<&[ColKind]>) -> Result<Vec<u8>> {
    use rust_xlsxwriter::{Format as XFormat, Workbook};
    if t.rows.len() + 1 > 1_048_576 {
        bail!("Excel sheets hold at most 1,048,575 rows; this result has {}.", t.rows.len());
    }
    if t.columns.len() > 16_384 {
        bail!("Excel sheets hold at most 16,384 columns.");
    }
    let kinds = kinds_for(t, kinds);
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(sheet_name(sheet))?;
    let bold = XFormat::new().set_bold();
    for (c, name) in t.columns.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, name, &bold)?;
    }
    ws.set_freeze_panes(1, 0)?;
    for (r, row) in t.rows.iter().enumerate() {
        let r = (r + 1) as u32;
        for (c, cell) in row.iter().enumerate() {
            let Some(v) = cell else { continue };
            let c16 = c as u16;
            match kinds.get(c).copied().unwrap_or(ColKind::Text) {
                ColKind::Int | ColKind::Float if v.parse::<f64>().is_ok() => {
                    ws.write_number(r, c16, v.parse::<f64>().unwrap_or_default())?;
                }
                ColKind::Bool if parse_bool(v).is_some() => {
                    ws.write_boolean(r, c16, parse_bool(v).unwrap_or_default())?;
                }
                _ => {
                    let text: String = if v.chars().count() > XLSX_MAX_CELL { v.chars().take(XLSX_MAX_CELL).collect() } else { v.clone() };
                    ws.write_string(r, c16, text)?;
                }
            }
        }
    }
    // Reasonable widths from the header and the first rows.
    for c in 0..t.columns.len() {
        let longest = std::iter::once(t.columns[c].chars().count())
            .chain(t.rows.iter().take(200).map(|r| r.get(c).and_then(|v| v.as_ref()).map_or(4, |v| v.chars().count())))
            .max()
            .unwrap_or(8);
        ws.set_column_width(c as u16, (longest as f64 + 2.).clamp(8., 60.))?;
    }
    Ok(wb.save_to_buffer()?)
}

pub fn write_xlsx(t: &Table, sheet: &str, kinds: Option<&[ColKind]>, path: &Path) -> Result<()> {
    std::fs::write(path, write_xlsx_bytes(t, sheet, kinds)?).with_context(|| format!("Could not write {}", path.display()))
}

fn number_text(f: f64) -> String {
    if f.fract() == 0. && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

/// Read the first sheet (or `sheet` by name). The first row is the header;
/// blank header cells become `column_N`.
pub fn read_xlsx(path: &Path, sheet: Option<&str>) -> Result<Table> {
    use calamine::{open_workbook_auto, Data, Reader};
    let mut wb = open_workbook_auto(path).with_context(|| format!("Could not open {}", path.display()))?;
    let range = match sheet {
        Some(name) => wb.worksheet_range(name).map_err(|e| anyhow!("{e}"))?,
        None => wb.worksheet_range_at(0).ok_or_else(|| anyhow!("The workbook has no sheets."))?.map_err(|e| anyhow!("{e}"))?,
    };
    let cell = |d: &Data| -> Option<String> {
        match d {
            Data::Empty => None,
            Data::String(s) => Some(s.clone()),
            Data::Int(i) => Some(i.to_string()),
            Data::Float(f) => Some(number_text(*f)),
            Data::Bool(b) => Some(b.to_string()),
            other => Some(other.to_string()),
        }
    };
    let mut rows = range.rows();
    let header = rows.next().ok_or_else(|| anyhow!("The sheet is empty."))?;
    let columns: Vec<String> =
        header.iter().enumerate().map(|(i, d)| cell(d).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("column_{}", i + 1))).collect();
    let rows = rows
        .map(|r| (0..columns.len()).map(|i| r.get(i).and_then(cell)).collect::<Vec<_>>())
        .filter(|r: &Vec<Option<String>>| r.iter().any(Option::is_some))
        .collect();
    Ok(Table { columns, rows })
}

// ── Parquet ─────────────────────────────────────────────────────────────────

const PARQUET_ROW_GROUP: usize = 64 * 1024;

/// Write `t` as a Parquet file (Snappy, one row group per 64k rows). Text
/// columns are UTF8 `BYTE_ARRAY`, integers `INT64`, floats `DOUBLE`.
pub fn write_parquet_to<W: std::io::Write + Send>(t: &Table, kinds: Option<&[ColKind]>, out: W) -> Result<()> {
    use parquet::basic::{Compression, LogicalType, Repetition, Type as Physical};
    use parquet::data_type::{BoolType, ByteArray, ByteArrayType, DoubleType, Int64Type};
    use parquet::file::properties::WriterProperties;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::types::Type;
    use std::sync::Arc;

    if t.columns.is_empty() {
        bail!("Nothing to export: the result has no columns.");
    }
    let kinds = kinds_for(t, kinds);
    // Parquet column names must be unique.
    let mut seen = std::collections::HashSet::new();
    let mut fields = Vec::new();
    for (i, name) in t.columns.iter().enumerate() {
        let mut n = if name.is_empty() { format!("column_{}", i + 1) } else { name.clone() };
        while !seen.insert(n.clone()) {
            n = format!("{n}_{}", i + 1);
        }
        let b = match kinds[i] {
            ColKind::Int => Type::primitive_type_builder(&n, Physical::INT64),
            ColKind::Float => Type::primitive_type_builder(&n, Physical::DOUBLE),
            ColKind::Bool => Type::primitive_type_builder(&n, Physical::BOOLEAN),
            ColKind::Text => Type::primitive_type_builder(&n, Physical::BYTE_ARRAY).with_logical_type(Some(LogicalType::String)),
        };
        fields.push(Arc::new(b.with_repetition(Repetition::OPTIONAL).build()?));
    }
    let schema = Arc::new(Type::group_type_builder("schema").with_fields(fields).build()?);
    let props = Arc::new(WriterProperties::builder().set_compression(Compression::SNAPPY).build());
    let mut writer = SerializedFileWriter::new(out, schema, props)?;
    let chunks: Vec<&[Vec<Option<String>>]> = if t.rows.is_empty() { vec![&t.rows[..]] } else { t.rows.chunks(PARQUET_ROW_GROUP).collect() };
    for chunk in chunks {
        let mut rg = writer.next_row_group()?;
        let mut c = 0;
        while let Some(mut col) = rg.next_column()? {
            let values = chunk.iter().map(|r| r.get(c).and_then(|v| v.as_deref()));
            let defs: Vec<i16> = values.clone().map(|v| i16::from(v.is_some())).collect();
            match kinds[c] {
                ColKind::Int => {
                    let v: Vec<i64> = values.flatten().map(|s| s.parse().unwrap_or_default()).collect();
                    col.typed::<Int64Type>().write_batch(&v, Some(&defs), None)?;
                }
                ColKind::Float => {
                    let v: Vec<f64> = values.flatten().map(|s| s.parse().unwrap_or_default()).collect();
                    col.typed::<DoubleType>().write_batch(&v, Some(&defs), None)?;
                }
                ColKind::Bool => {
                    let v: Vec<bool> = values.flatten().map(|s| parse_bool(s).unwrap_or_default()).collect();
                    col.typed::<BoolType>().write_batch(&v, Some(&defs), None)?;
                }
                ColKind::Text => {
                    let v: Vec<ByteArray> = values.flatten().map(ByteArray::from).collect();
                    col.typed::<ByteArrayType>().write_batch(&v, Some(&defs), None)?;
                }
            }
            col.close()?;
            c += 1;
        }
        rg.close()?;
    }
    writer.close()?;
    Ok(())
}

pub fn write_parquet_bytes(t: &Table, kinds: Option<&[ColKind]>) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    write_parquet_to(t, kinds, &mut buf)?;
    Ok(buf)
}

pub fn write_parquet(t: &Table, kinds: Option<&[ColKind]>, path: &Path) -> Result<()> {
    let f = std::fs::File::create(path).with_context(|| format!("Could not create {}", path.display()))?;
    write_parquet_to(t, kinds, std::io::BufWriter::new(f))
}

/// Read every row of a Parquet file. Nested values are rendered as text.
pub fn read_parquet(path: &Path) -> Result<Table> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::record::Field;
    let f = std::fs::File::open(path).with_context(|| format!("Could not open {}", path.display()))?;
    let reader = SerializedFileReader::new(f)?;
    let columns: Vec<String> = reader.metadata().file_metadata().schema_descr().root_schema().get_fields().iter().map(|f| f.name().to_string()).collect();
    let mut rows = Vec::new();
    for row in reader.get_row_iter(None)? {
        let row = row?;
        let mut out = vec![None; columns.len()];
        for (name, field) in row.get_column_iter() {
            let Some(i) = columns.iter().position(|c| c == name) else { continue };
            out[i] = match field {
                Field::Null => None,
                Field::Str(s) => Some(s.clone()),
                Field::Double(d) => Some(number_text(*d)),
                other => Some(other.to_string()),
            };
        }
        rows.push(out);
    }
    Ok(Table { columns, rows })
}

/// Write `t` in `format` to bytes.
pub fn write_bytes(format: Format, t: &Table, name: &str, kinds: Option<&[ColKind]>) -> Result<Vec<u8>> {
    match format {
        Format::Xlsx => write_xlsx_bytes(t, name, kinds),
        Format::Parquet => write_parquet_bytes(t, kinds),
    }
}

/// Read a file whose format is taken from its extension.
pub fn read_path(path: &Path) -> Result<Table> {
    match Format::from_path(path) {
        Some(Format::Xlsx) => read_xlsx(path, None),
        Some(Format::Parquet) => read_parquet(path),
        None => bail!("Unsupported file type: {}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Table {
        let s = |v: &str| Some(v.to_string());
        Table {
            columns: vec!["id".into(), "name".into(), "price".into(), "active".into(), "zip".into(), "note".into()],
            rows: vec![
                vec![s("1"), s("Ada"), s("9.5"), s("true"), s("02134"), None],
                vec![s("2"), s("Grace, \"G\""), s("10"), s("false"), s("94107"), s("multi\nline")],
                vec![s("3"), s("Linus"), None, s("t"), s("10001"), s("x")],
            ],
        }
    }

    #[test]
    fn infers_kinds() {
        assert_eq!(infer_kinds(&sample()), vec![ColKind::Int, ColKind::Text, ColKind::Float, ColKind::Bool, ColKind::Text, ColKind::Text]);
    }

    #[test]
    fn format_names() {
        assert_eq!(Format::from_name(".XLSX"), Some(Format::Xlsx));
        assert_eq!(Format::from_name("parquet"), Some(Format::Parquet));
        assert_eq!(Format::from_name("csv"), None);
        assert_eq!(sheet_name("a/b:c*?[x]"), "abcx");
        assert_eq!(sheet_name(""), "Sheet1");
    }

    #[test]
    fn xlsx_round_trip() {
        let dir = std::env::temp_dir().join(format!("rexa-formats-{}.xlsx", std::process::id()));
        write_xlsx(&sample(), "Results", None, &dir).unwrap();
        let back = read_xlsx(&dir, None).unwrap();
        let _ = std::fs::remove_file(&dir);
        assert_eq!(back.columns, sample().columns);
        assert_eq!(back.rows.len(), 3);
        assert_eq!(back.rows[0][0].as_deref(), Some("1"));
        assert_eq!(back.rows[1][1].as_deref(), Some("Grace, \"G\""));
        assert_eq!(back.rows[0][2].as_deref(), Some("9.5"));
        assert_eq!(back.rows[0][3].as_deref(), Some("true"));
        assert_eq!(back.rows[0][4].as_deref(), Some("02134"), "leading zeros stay text");
        assert_eq!(back.rows[0][5], None);
        assert_eq!(back.rows[1][5].as_deref(), Some("multi\nline"));
    }

    #[test]
    fn parquet_round_trip() {
        let dir = std::env::temp_dir().join(format!("rexa-formats-{}.parquet", std::process::id()));
        write_parquet(&sample(), None, &dir).unwrap();
        let back = read_parquet(&dir).unwrap();
        let _ = std::fs::remove_file(&dir);
        assert_eq!(back.columns, sample().columns);
        assert_eq!(back.rows.len(), 3);
        assert_eq!(back.rows[0][0].as_deref(), Some("1"));
        assert_eq!(back.rows[1][1].as_deref(), Some("Grace, \"G\""));
        assert_eq!(back.rows[0][2].as_deref(), Some("9.5"));
        assert_eq!(back.rows[1][2].as_deref(), Some("10"));
        assert_eq!(back.rows[2][2], None);
        assert_eq!(back.rows[0][3].as_deref(), Some("true"));
        assert_eq!(back.rows[2][3].as_deref(), Some("true"));
        assert_eq!(back.rows[0][4].as_deref(), Some("02134"));
        assert_eq!(back.rows[1][5].as_deref(), Some("multi\nline"));
    }

    #[test]
    fn parquet_handles_empty_and_duplicate_columns() {
        let t = Table { columns: vec!["a".into(), "a".into()], rows: vec![] };
        let bytes = write_parquet_bytes(&t, None).unwrap();
        assert!(bytes.starts_with(b"PAR1"));
    }
}
