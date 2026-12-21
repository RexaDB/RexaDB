use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use uuid::Uuid;

const TYPES: [&str; 5] = ["metric", "table", "bar-chart", "area-chart", "pie-chart"];
const LIMIT: usize = 24;

pub fn tool() -> Value {
    json!({
        "name":"create_dashboard",
        "description":"Save a new dashboard in the active RexaDB connection. Only call when requested. Use tested read-only SQL. Metrics return one value, charts return a text label and a number. This saves the layout locally without changing the source database.",
        "inputSchema":{"type":"object","required":["name","widgets"],"properties":{
            "name":{"type":"string"},
            "widgets":{"type":"array","minItems":1,"maxItems":LIMIT,"items":{
                "type":"object","required":["title","widgetType","query"],"properties":{
                    "title":{"type":"string"},"widgetType":{"type":"string","enum":TYPES},"query":{"type":"string"}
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

fn definition(args: &Value) -> Result<Value> {
    let name = text(args, "name")?;
    let input = args["widgets"].as_array().context("Expected widgets")?;
    ensure!(
        (1..=LIMIT).contains(&input.len()),
        "Expected 1 to {LIMIT} widgets"
    );
    let mut widgets = Vec::new();
    for w in input {
        let kind = text(w, "widgetType")?;
        ensure!(TYPES.contains(&kind), "Unsupported widget type");
        let sql = text(w, "query")?.trim_end_matches(';').trim();
        ensure!(!sql.contains(';'), "Use one statement per widget");
        crate::sql_guards::ensure_read_only_sql(sql)?;
        // The dashboard loader supplies the standard two-column layout.
        widgets.push(
            json!({"id":Uuid::new_v4().to_string(),"title":text(w,"title")?,
            "widgetType":kind,"query":sql,"content":"","conditions":[]}),
        );
    }
    Ok(
        json!({"id":Uuid::new_v4().to_string(),"name":name,"folderId":null,"isShared":false,"widgets":widgets}),
    )
}

pub fn create(connection: i64, args: &Value) -> Result<Value> {
    let d = definition(args)?;
    let result = json!({"id":d["id"],"name":d["name"],"saved":true});
    rexa_store::Store::open()?.append_dashboard(connection, d)?;
    Ok(result)
}

#[test]
fn validate_before_saving() {
    let mut args = json!({"name":"Usage","widgets":[{"title":"Sessions","widgetType":"metric","query":"SELECT count(*) FROM sessions;"}]});
    assert_eq!(
        definition(&args).unwrap()["widgets"][0]["widgetType"],
        "metric"
    );
    for sql in ["DELETE FROM sessions", "SELECT 1; DROP TABLE sessions", ""] {
        args["widgets"][0]["query"] = json!(sql);
        assert!(definition(&args).is_err());
    }
}
