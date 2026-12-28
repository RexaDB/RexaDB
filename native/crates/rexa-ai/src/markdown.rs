//! GitHub-flavored Markdown for Studio chat, plus SQL highlighting and RexaDB cards.

use crate::agent::{parse_questions, ApprovalQuestion};
pub use markdown_rs::mdast::Node as Block;
use serde_json::Value;

pub fn parse_blocks(source: &str) -> Vec<Block> {
    match markdown_rs::to_mdast(source, &markdown_rs::ParseOptions::gfm()) {
        Ok(Block::Root(root)) => root.children,
        _ => vec![Block::Text(markdown_rs::mdast::Text { value: source.into(), position: None })],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlToken {
    Plain,
    Comment,
    String,
    Number,
    Keyword,
}

const SQL_KEYWORDS: &[&str] = &[
    "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "join", "left", "right", "inner", "outer", "full", "on", "group",
    "by", "order", "limit", "offset", "having", "as", "and", "or", "not", "null", "is", "in", "exists", "create", "alter", "drop", "table", "view",
    "index", "primary", "key", "foreign", "references", "constraint", "unique", "default", "returning", "with", "union", "all", "distinct", "case",
    "when", "then", "else", "end", "like", "ilike",
];

/// `highlightSql` token ranges (byte offsets).
pub fn sql_tokens(src: &str) -> Vec<(std::ops::Range<usize>, SqlToken)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let kind = if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            SqlToken::Comment
        } else if c == b'\'' || c == b'"' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += 1;
            }
            if i < b.len() {
                i += 1;
                SqlToken::String
            } else {
                i = start + 1;
                SqlToken::Plain
            }
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            SqlToken::Number
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if SQL_KEYWORDS.contains(&src[start..i].to_ascii_lowercase().as_str()) {
                SqlToken::Keyword
            } else {
                SqlToken::Plain
            }
        } else {
            i += src[i..].chars().next().map_or(1, char::len_utf8);
            SqlToken::Plain
        };
        if kind != SqlToken::Plain {
            out.push((start..i, kind));
        }
    }
    out
}

// ---- ```tasks / ```approval -------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub label: String,
    pub amount: Option<String>,
    /// pending | in_progress | completed | failed
    pub status: String,
    pub details: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskBlock {
    pub list: bool,
    pub tasks: Vec<Task>,
}

fn normalize_status(v: &Value) -> String {
    match v.as_str().unwrap_or("").to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
        "in_progress" | "running" | "active" | "doing" => "in_progress".into(),
        "completed" | "complete" | "done" | "success" => "completed".into(),
        "failed" | "error" | "fail" => "failed".into(),
        _ => "pending".into(),
    }
}

/// `parseTaskBlock` (code is the fenced block body).
pub fn parse_task_block(code: &str) -> Option<TaskBlock> {
    let parsed: Value = serde_json::from_str(code).ok()?;
    let arr = parsed.as_array().cloned().or_else(|| parsed["tasks"].as_array().cloned())?;
    let tasks: Vec<Task> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, t)| {
            let label = t["label"].as_str().or(t["title"].as_str()).or(t["name"].as_str())?.trim().to_string();
            if label.is_empty() {
                return None;
            }
            let details = t["details"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| match d {
                    Value::String(s) => Some((s.clone(), String::new())),
                    Value::Object(_) => {
                        let l = d["label"].as_str().or(d["title"].as_str())?.trim().to_string();
                        let meta = match &d["meta"] {
                            Value::Null => String::new(),
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (!l.is_empty()).then_some((l, meta))
                    }
                    _ => None,
                })
                .collect();
            Some(Task {
                id: t["id"].as_str().or(t["key"].as_str()).map(str::to_string).unwrap_or_else(|| format!("task-{idx}")),
                label,
                amount: match &t["amount"] {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    other => Some(other.to_string()),
                },
                status: normalize_status(&t["status"]),
                details,
            })
        })
        .collect();
    if tasks.is_empty() {
        return None;
    }
    Some(TaskBlock { list: matches!(parsed["variant"].as_str(), Some("List" | "list")), tasks })
}

/// `parseApprovalBlock` → (questions, resettable).
pub fn parse_approval_block(code: &str) -> Option<(Vec<ApprovalQuestion>, bool)> {
    let parsed: Value = serde_json::from_str(code).ok()?;
    let qs = parse_questions(&parsed);
    if qs.is_empty() {
        return None;
    }
    Some((qs, parsed["resettable"] != Value::Bool(false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_after_heading_without_blank_line() {
        let blocks = parse_blocks("**Metrics**\n- Sessions\n- Tokens");
        assert!(matches!(&blocks[..], [Block::Paragraph(_), Block::List(l)] if l.children.len() == 2));
    }

    #[test]
    fn blocks() {
        let blocks = parse_blocks("## Metrics\n\n3. Tokens\n4. Calls\n\n> Note\n\n---\n\n~~~sql\nselect 1;\n~~~\n\n| a | b |\n| --- | --- |\n| a\\|b | 2 |");
        assert!(matches!(&blocks[0], Block::Heading(h) if h.depth == 2));
        assert!(matches!(&blocks[1], Block::List(l) if l.start == Some(3)));
        assert!(matches!(&blocks[2], Block::Blockquote(_)));
        assert!(matches!(&blocks[3], Block::ThematicBreak(_)));
        assert!(matches!(&blocks[4], Block::Code(c) if c.lang.as_deref() == Some("sql") && c.value == "select 1;"));
        assert!(matches!(&blocks[5], Block::Table(t) if t.children.len() == 2 && t.children[1].to_string().contains("a|b")));
        assert!(matches!(&parse_blocks("```sql\nselect")[0], Block::Code(c) if c.value == "select"));
    }

    #[test]
    fn inline() {
        let blocks = parse_blocks("Use **`user_id` and *name*** or ~~old~~ [docs](https://example.org)");
        let parts = blocks[0].children().unwrap();
        assert!(matches!(&parts[1], Block::Strong(b) if matches!(b.children[0], Block::InlineCode(_)) && matches!(b.children[2], Block::Emphasis(_))));
        assert!(parts.iter().any(|p| matches!(p, Block::Delete(_))));
        assert!(parts.iter().any(|p| matches!(p, Block::Link(_))));
        assert_eq!(parse_blocks("a ** b")[0].to_string(), "a ** b");
    }

    #[test]
    fn sql() {
        let t = sql_tokens("SELECT 'x', 12 -- hi");
        assert_eq!(t[0].1, SqlToken::Keyword);
        assert_eq!(t[1].1, SqlToken::String);
        assert_eq!(t[2].1, SqlToken::Number);
        assert_eq!(t[3].1, SqlToken::Comment);
    }

    #[test]
    fn task_and_approval() {
        let t = parse_task_block(r#"{"variant":"List","tasks":[{"label":"A","status":"done","details":[{"label":"x","meta":3}]}]}"#).unwrap();
        assert!(t.list);
        assert_eq!(t.tasks[0].status, "completed");
        assert_eq!(t.tasks[0].details[0].1, "3");
        let (q, reset) = parse_approval_block(r#"{"questions":[{"q":"Go?","type":"radio","options":["Yes"]}],"resettable":false}"#).unwrap();
        assert_eq!(q.len(), 1);
        assert!(!reset);
    }
}
