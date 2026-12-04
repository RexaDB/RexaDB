//! Parsing half of components/studio/agents/agent-markdown.tsx (react-markdown
//! + remark-gfm subset the Agents chat uses: headings, paragraphs, ordered /
//! unordered lists, fenced code, GFM tables, blockquotes, rules, inline code /
//! bold / italic / links) and lib/ai/chat-blocks.ts (`parseSchemaPlanJson`,
//! `looksLikeSchemaPlan`). Rendering lives in [`crate::agents_chat_messages`].

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum MdBlock {
    Heading(u8, String),
    Paragraph(String),
    List { ordered: bool, start: u32, items: Vec<String> },
    Code { language: String, code: String },
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    Quote(String),
    Rule,
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    let cells: Vec<&str> = t.split('|').collect();
    !cells.is_empty()
        && cells.iter().all(|c| {
            let c = c.trim().trim_start_matches(':').trim_end_matches(':');
            !c.is_empty() && c.chars().all(|ch| ch == '-')
        })
}

fn split_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().to_string()).collect()
}

fn bullet(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let rest = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ "))?;
    Some(rest.trim_start())
}

fn ordered(line: &str) -> Option<(u32, &str)> {
    let t = line.trim_start();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    let rest = &t[digits.len()..];
    let rest = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    Some((digits.parse().ok()?, rest.trim_start()))
}

fn heading(line: &str) -> Option<(u8, &str)> {
    let t = line.trim_start();
    let n = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&n) && t[n..].starts_with(' ') {
        Some((n as u8, t[n..].trim().trim_end_matches('#').trim()))
    } else {
        None
    }
}

fn is_rule(line: &str) -> bool {
    let t: String = line.trim().chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

fn starts_block(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with('>') || heading(line).is_some() || bullet(line).is_some() || ordered(line).is_some() || is_rule(line)
}

pub fn parse_md(source: &str) -> Vec<MdBlock> {
    let src = source.replace("\r\n", "\n");
    let lines: Vec<&str> = src.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            i += 1;
            continue;
        }
        if let Some(lang) = t.strip_prefix("```") {
            let language = lang.trim().split_whitespace().next().unwrap_or("").to_string();
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code.push(lines[i]);
                i += 1;
            }
            i += 1;
            out.push(MdBlock::Code { language, code: code.join("\n") });
            continue;
        }
        if let Some((level, text)) = heading(line) {
            out.push(MdBlock::Heading(level, text.to_string()));
            i += 1;
            continue;
        }
        if is_rule(line) {
            out.push(MdBlock::Rule);
            i += 1;
            continue;
        }
        if t.starts_with('>') {
            let mut q = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                q.push(lines[i].trim().trim_start_matches('>').trim_start().to_string());
                i += 1;
            }
            out.push(MdBlock::Quote(q.join(" ")));
            continue;
        }
        if t.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let headers = split_row(t);
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                rows.push(split_row(lines[i]));
                i += 1;
            }
            out.push(MdBlock::Table { headers, rows });
            continue;
        }
        if bullet(line).is_some() || ordered(line).is_some() {
            let is_ordered = bullet(line).is_none();
            let start = ordered(line).map_or(1, |(n, _)| n);
            let mut items: Vec<String> = Vec::new();
            while i < lines.len() {
                let l = lines[i];
                let item = if is_ordered { ordered(l).map(|(_, r)| r) } else { bullet(l) };
                match item {
                    Some(r) => items.push(r.to_string()),
                    None if !l.trim().is_empty() && l.starts_with(char::is_whitespace) && !items.is_empty() => {
                        let last = items.last_mut().unwrap();
                        last.push(' ');
                        last.push_str(l.trim());
                    }
                    None => break,
                }
                i += 1;
            }
            out.push(MdBlock::List { ordered: is_ordered, start, items });
            continue;
        }
        let mut para = vec![t.to_string()];
        i += 1;
        while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(lines[i]) && !(lines[i].contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1])) {
            para.push(lines[i].trim().to_string());
            i += 1;
        }
        out.push(MdBlock::Paragraph(para.join("\n")));
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Code(String),
    Bold(String),
    Italic(String),
    Link { text: String, url: String },
}

/// Inline spans: `code`, **bold** / __bold__, *italic* / _italic_, [text](url).
pub fn parse_inline(text: &str) -> Vec<Inline> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<Inline> = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    let find = |from: usize, pat: &[char]| -> Option<usize> { (from..chars.len().saturating_sub(pat.len() - 1)).find(|&k| chars[k..k + pat.len()] == *pat) };
    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            if let Some(end) = find(i + 1, &['`']) {
                flush(&mut buf, &mut out);
                out.push(Inline::Code(chars[i + 1..end].iter().collect()));
                i = end + 1;
                continue;
            }
        }
        if (c == '*' || c == '_') && chars.get(i + 1) == Some(&c) {
            if let Some(end) = find(i + 2, &[c, c]).filter(|e| *e > i + 2) {
                flush(&mut buf, &mut out);
                out.push(Inline::Bold(chars[i + 2..end].iter().collect()));
                i = end + 2;
                continue;
            }
        }
        if (c == '*' || c == '_') && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) && (c == '*' || i == 0 || !chars[i - 1].is_alphanumeric()) {
            if let Some(end) = find(i + 1, &[c]).filter(|e| *e > i + 1 && !chars[*e - 1].is_whitespace()) {
                flush(&mut buf, &mut out);
                out.push(Inline::Italic(chars[i + 1..end].iter().collect()));
                i = end + 1;
                continue;
            }
        }
        if c == '[' {
            if let Some(close) = find(i + 1, &[']']) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(paren) = find(close + 2, &[')']) {
                        flush(&mut buf, &mut out);
                        out.push(Inline::Link { text: chars[i + 1..close].iter().collect(), url: chars[close + 2..paren].iter().collect() });
                        i = paren + 1;
                        continue;
                    }
                }
            }
        }
        buf.push(c);
        i += 1;
    }
    flush(&mut buf, &mut out);
    out
}

// ---- schema plans --------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct SchemaPlanColumn {
    pub name: String,
    pub kind: String,
    /// added | removed | unchanged | modified
    pub change: String,
    pub previous_type: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SchemaPlanTable {
    pub schema: String,
    pub table: String,
    pub action: String,
    pub columns: Vec<SchemaPlanColumn>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SchemaPlan {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub mode: String,
    pub tables: Vec<SchemaPlanTable>,
    pub notes: Vec<String>,
    pub apply_sql: Option<String>,
}

fn change_of(v: &Value) -> Option<String> {
    let c = v.as_str()?.trim().to_lowercase();
    ["added", "removed", "unchanged", "modified"].contains(&c.as_str()).then_some(c)
}

fn type_of(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Null => String::new(),
        o => o.to_string(),
    };
    if s.is_empty() {
        "—".into()
    } else {
        s
    }
}

fn normalize_columns(raw: &Value) -> Vec<SchemaPlanColumn> {
    if let Some(arr) = raw.as_array() {
        return arr
            .iter()
            .filter_map(|c| {
                let name = c["name"].as_str().map(str::trim).filter(|n| !n.is_empty())?.to_string();
                Some(SchemaPlanColumn { name, kind: type_of(&c["type"]), change: change_of(&c["change"])?, previous_type: c["previousType"].as_str().map(str::to_string) })
            })
            .collect();
    }
    if let Some(map) = raw.as_object() {
        return map
            .iter()
            .filter_map(|(name, v)| {
                if name == "*" {
                    return Some(SchemaPlanColumn { name: "(all columns)".into(), kind: "—".into(), change: change_of(v).unwrap_or_else(|| "unchanged".into()), previous_type: None });
                }
                if v.is_string() {
                    return Some(SchemaPlanColumn { name: name.clone(), kind: "—".into(), change: change_of(v)?, previous_type: None });
                }
                if v.is_object() {
                    let change = change_of(&v["change"]).or_else(|| change_of(&v["status"]))?;
                    return Some(SchemaPlanColumn { name: name.clone(), kind: type_of(&v["type"]), change, previous_type: v["previousType"].as_str().map(str::to_string) });
                }
                None
            })
            .collect();
    }
    Vec::new()
}

fn infer_action(explicit: &Value, cols: &[SchemaPlanColumn]) -> String {
    if let Some(a) = explicit.as_str().filter(|a| ["create", "alter", "drop"].contains(a)) {
        return a.into();
    }
    if !cols.is_empty() && cols.iter().all(|c| c.change == "added") {
        return "create".into();
    }
    if !cols.is_empty() && cols.iter().all(|c| c.change == "removed") {
        return "drop".into();
    }
    "alter".into()
}

/// `looksLikeSchemaPlan`.
pub fn looks_like_schema_plan(v: &Value) -> bool {
    v["tables"].as_array().is_some_and(|t| !t.is_empty() && t.iter().any(|t| t.is_object() && (t["table"].is_string() || t["name"].is_string()) && !t["columns"].is_null()))
}

/// `parseSchemaPlanJson`.
pub fn parse_schema_plan_json(raw: &str) -> Option<SchemaPlan> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    if !looks_like_schema_plan(&parsed) {
        return None;
    }
    let mut table_notes = Vec::new();
    let tables: Vec<SchemaPlanTable> = parsed["tables"]
        .as_array()?
        .iter()
        .filter_map(|t| {
            let name = t["table"].as_str().or(t["name"].as_str()).unwrap_or("").trim().to_string();
            if name.is_empty() {
                return None;
            }
            let columns = normalize_columns(&t["columns"]);
            if let Some(n) = t["note"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
                table_notes.push(format!("{name}: {n}"));
            }
            let schema = t["schema"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("public").to_string();
            Some(SchemaPlanTable { schema, action: infer_action(&t["action"], &columns), table: name, columns })
        })
        .collect();
    if tables.is_empty() {
        return None;
    }
    let mut notes: Vec<String> = parsed["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
    notes.extend(table_notes);
    let apply_sql = match &parsed["applySql"] {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Array(a) => {
            let parts: Vec<&str> = a.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        _ => None,
    };
    Some(SchemaPlan {
        title: parsed["title"].as_str().map(str::to_string),
        summary: parsed["summary"].as_str().map(str::to_string),
        mode: if parsed["mode"] == "build" { "build".into() } else { "plan".into() },
        tables,
        notes,
        apply_sql,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks() {
        let b = parse_md("# Title\n\nSome *text* here\nmore\n\n1. one\n2. two\n\n- a\n- b\n\n> quote\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```sql\nselect 1\n```");
        assert_eq!(b[0], MdBlock::Heading(1, "Title".into()));
        assert_eq!(b[1], MdBlock::Paragraph("Some *text* here\nmore".into()));
        assert!(matches!(&b[2], MdBlock::List { ordered: true, items, .. } if items.len() == 2));
        assert!(matches!(&b[3], MdBlock::List { ordered: false, .. }));
        assert_eq!(b[4], MdBlock::Quote("quote".into()));
        assert_eq!(b[5], MdBlock::Rule);
        assert!(matches!(&b[6], MdBlock::Table { rows, .. } if rows.len() == 1));
        assert!(matches!(&b[7], MdBlock::Code { language, .. } if language == "sql"));
    }

    #[test]
    fn inline() {
        let r = parse_inline("a **b** `c` *d* [e](http://x) snake_case_name");
        assert_eq!(r[1], Inline::Bold("b".into()));
        assert_eq!(r[3], Inline::Code("c".into()));
        assert_eq!(r[5], Inline::Italic("d".into()));
        assert_eq!(r[7], Inline::Link { text: "e".into(), url: "http://x".into() });
        assert_eq!(r[8], Inline::Text(" snake_case_name".into()));
    }

    #[test]
    fn schema_plan() {
        let p = parse_schema_plan_json(r#"{"title":"T","tables":[{"table":"users","columns":[{"name":"id","type":"uuid","change":"unchanged"},{"name":"x","change":"added"}]},{"name":"logs","columns":{"a":"removed"}}],"applySql":["ALTER 1;","ALTER 2;"]}"#).unwrap();
        assert_eq!(p.tables[0].action, "alter");
        assert_eq!(p.tables[0].columns[1].kind, "—");
        assert_eq!(p.tables[1].action, "drop");
        assert_eq!(p.apply_sql.as_deref(), Some("ALTER 1;\nALTER 2;"));
        assert!(parse_schema_plan_json(r#"{"a":1}"#).is_none());
    }
}
