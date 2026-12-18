//! Query parameters / variables.
//!
//! * `:name` — a value; substituted as an SQL literal (numbers, `true`/`false`
//!   and `null` stay bare, everything else is quoted for the dialect).
//! * `{{name}}` — raw text spliced in as-is (identifiers, lists, fragments).
//!
//! Strings (`'…'`, `"…"`, `` `…` ``), comments (`--`, `#` for MySQL, `/* */`),
//! Postgres dollar-quoted bodies, `::` casts and `:=` assignments are skipped,
//! so `'12:30'`, `x::int` and `a[1:2]` are never parameters.

use rexa_drivers::Dialect;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    /// `{{name}}` (raw splice) rather than `:name` (literal).
    pub raw: bool,
}

#[derive(Debug, PartialEq)]
enum Piece<'a> {
    Text(&'a str),
    Param { name: &'a str, raw: bool },
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Split `sql` into text and parameter pieces.
fn scan<'a>(sql: &'a str, dialect: Dialect) -> Vec<Piece<'a>> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut start) = (0, 0);
    let flush = |out: &mut Vec<Piece<'a>>, from: usize, to: usize| {
        if to > from {
            out.push(Piece::Text(&sql[from..to]));
        }
    };
    while i < b.len() {
        let c = b[i];
        match c {
            b'\'' | b'"' | b'`' => {
                let q = c;
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' && dialect == Dialect::MySql && q != b'`' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        if b.get(i + 1) == Some(&q) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'#' if dialect == Dialect::MySql => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'$' if dialect == Dialect::Postgres => {
                // $tag$ … $tag$ (tag may be empty); `$1` placeholders are not quotes.
                let placeholder = b.get(i + 1).is_some_and(u8::is_ascii_digit);
                let mut j = i + 1;
                while !placeholder && j < b.len() && is_ident(b[j]) {
                    j += 1;
                }
                if !placeholder && j < b.len() && b[j] == b'$' {
                    let tag = &sql[i..=j];
                    match sql[j + 1..].find(tag) {
                        Some(end) => i = j + 1 + end + tag.len(),
                        None => i = b.len(),
                    }
                } else {
                    i += 1;
                }
            }
            b'{' if b.get(i + 1) == Some(&b'{') => {
                let inner_start = i + 2;
                let mut j = inner_start;
                while j < b.len() && b[j] == b' ' {
                    j += 1;
                }
                let name_start = j;
                while j < b.len() && is_ident(b[j]) {
                    j += 1;
                }
                let name_end = j;
                while j < b.len() && b[j] == b' ' {
                    j += 1;
                }
                if name_end > name_start && is_ident_start(b[name_start]) && b.get(j) == Some(&b'}') && b.get(j + 1) == Some(&b'}') {
                    flush(&mut out, start, i);
                    out.push(Piece::Param { name: &sql[name_start..name_end], raw: true });
                    i = j + 2;
                    start = i;
                } else {
                    i += 1;
                }
            }
            b':' => {
                let prev = if i == 0 { None } else { Some(b[i - 1]) };
                let next = b.get(i + 1).copied();
                if next == Some(b':') {
                    i += 2; // `::` cast
                    continue;
                }
                let valid = next.is_some_and(is_ident_start) && !prev.is_some_and(|p| is_ident(p) || p == b':' || p == b'[');
                if valid {
                    let mut j = i + 1;
                    while j < b.len() && is_ident(b[j]) {
                        j += 1;
                    }
                    flush(&mut out, start, i);
                    out.push(Piece::Param { name: &sql[i + 1..j], raw: false });
                    i = j;
                    start = i;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    flush(&mut out, start, b.len().min(sql.len()));
    out
}

/// Unique parameters in order of first appearance.
pub fn find_params(sql: &str, dialect: Dialect) -> Vec<Param> {
    let mut out: Vec<Param> = Vec::new();
    for p in scan(sql, dialect) {
        if let Piece::Param { name, raw } = p {
            if !out.iter().any(|x| x.name == name) {
                out.push(Param { name: name.to_string(), raw });
            }
        }
    }
    out
}

fn is_number(v: &str) -> bool {
    let d = v.strip_prefix('-').unwrap_or(v);
    !d.is_empty() && !(d.len() > 1 && d.starts_with('0') && !d.starts_with("0.")) && v.parse::<f64>().is_ok_and(f64::is_finite) && d.bytes().all(|c| c.is_ascii_digit() || c == b'.')
}

/// A typed value as an SQL literal.
pub fn literal(value: &str, dialect: Dialect) -> String {
    let v = value.trim();
    // Already a quoted literal ('x', '') — use as-is.
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v.to_string();
    }
    if is_number(v) {
        return v.to_string();
    }
    match v.to_ascii_lowercase().as_str() {
        "null" => return "NULL".into(),
        "true" | "false" if dialect != Dialect::MsSql => return v.to_ascii_uppercase(),
        _ => {}
    }
    dialect.quote_str(value)
}

/// Replace every parameter. Missing values are reported by name.
pub fn substitute(sql: &str, values: &HashMap<String, String>, dialect: Dialect) -> Result<String, Vec<String>> {
    let mut out = String::with_capacity(sql.len());
    let mut missing: Vec<String> = Vec::new();
    for piece in scan(sql, dialect) {
        match piece {
            Piece::Text(t) => out.push_str(t),
            Piece::Param { name, raw } => match values.get(name) {
                Some(v) if raw => out.push_str(v),
                Some(v) => out.push_str(&literal(v, dialect)),
                None => {
                    if !missing.iter().any(|m| m == name) {
                        missing.push(name.to_string());
                    }
                }
            },
        }
    }
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(sql: &str) -> Vec<String> {
        find_params(sql, Dialect::Postgres).into_iter().map(|p| p.name).collect()
    }

    #[test]
    fn finds_params_and_skips_noise() {
        assert_eq!(names("SELECT * FROM t WHERE id = :id AND org = :org AND id2 = :id"), vec!["id", "org"]);
        assert_eq!(names("SELECT '12:30', x::int, a[1:2], \"col:x\" -- :c\n/* :d */ FROM {{tbl}}"), vec!["tbl"]);
        assert_eq!(names("DO $$ BEGIN x := :y; END $$; SELECT $1, :z"), vec!["z"]);
        assert_eq!(names("SELECT {{ cols }} FROM t"), vec!["cols"]);
        assert!(names("SELECT 1").is_empty());
        let raw = find_params("SELECT {{a}}, :b", Dialect::Postgres);
        assert!(raw[0].raw && !raw[1].raw);
        assert_eq!(find_params("SELECT @x := 1, :p # :q", Dialect::MySql).len(), 1);
    }

    #[test]
    fn literals() {
        assert_eq!(literal("42", Dialect::Postgres), "42");
        assert_eq!(literal("-1.5", Dialect::Postgres), "-1.5");
        assert_eq!(literal("007", Dialect::Postgres), "'007'");
        assert_eq!(literal("null", Dialect::Postgres), "NULL");
        assert_eq!(literal("true", Dialect::Postgres), "TRUE");
        assert_eq!(literal("O'Brien", Dialect::Postgres), "'O''Brien'");
        assert_eq!(literal("''", Dialect::Postgres), "''");
        assert_eq!(literal("'42'", Dialect::Postgres), "'42'");
    }

    #[test]
    fn substitutes() {
        let v: HashMap<String, String> = [("id".to_string(), "7".to_string()), ("name".to_string(), "Ada".to_string()), ("t".to_string(), "public.users".to_string())].into();
        assert_eq!(
            substitute("SELECT * FROM {{t}} WHERE id = :id OR name = :name OR x::text = ':id'", &v, Dialect::Postgres).unwrap(),
            "SELECT * FROM public.users WHERE id = 7 OR name = 'Ada' OR x::text = ':id'"
        );
        assert_eq!(substitute("SELECT :a, :b, :a", &HashMap::new(), Dialect::Postgres).unwrap_err(), vec!["a", "b"]);
        assert_eq!(substitute("SELECT 1", &HashMap::new(), Dialect::Postgres).unwrap(), "SELECT 1");
    }
}
