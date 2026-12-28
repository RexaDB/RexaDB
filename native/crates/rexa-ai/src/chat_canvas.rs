//! Studio-only creation tools. Drafts are local and never execute a workflow or DDL.
use crate::llm::ToolSpec;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use uuid::Uuid;

pub fn tools() -> Vec<ToolSpec> {
    let dashboard = crate::chat_dashboard::tool();
    let string = json!({"type":"string"});
    vec![
        ToolSpec{name:"create_dashboard",description:"Save a new local dashboard only when requested. Inspect the schema first. Use read-only queries. Metrics return one number, bars and pies return label and number, areas return ascending time label and numeric series. Fix any validation errors and retry.",input_schema:dashboard["inputSchema"].clone()},
        ToolSpec{name:"create_workflow",description:"Save a new unscheduled workflow only when requested. Starts manually with one read-only SQL query. Optional sequential processing steps use field for sorting/deduplication, limit for data-limit. Never runs it.",input_schema:json!({"type":"object","required":["name","sql"],"properties":{"name":string,"sql":string,"steps":{"type":"array","items":{"type":"object","required":["type"],"properties":{"type":{"type":"string","enum":["data-sort","data-limit","data-deduplicate"]},"field":string,"direction":{"type":"string","enum":["asc","desc"]},"limit":{"type":"integer"}}}}}})},
        ToolSpec{name:"create_erd",description:"Save a new local ERD only when requested. Use simple identifiers and SQL types. References point to a table and column in this design. Never applies SQL.",input_schema:json!({"type":"object","required":["name","schema","tables"],"properties":{"name":string,"schema":string,"tables":{"type":"array","items":{"type":"object","required":["name","columns"],"properties":{"name":string,"columns":{"type":"array","items":{"type":"object","required":["name","type"],"properties":{"name":string,"type":string,"isPrimary":{"type":"boolean"},"isNullable":{"type":"boolean"},"references":{"type":"object","required":["table","column"],"properties":{"table":string,"column":string}}}}}}}}}})}
    ]
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {key}"))
}
fn ident<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    let s = text(v, key)?;
    ensure!(
        s.chars().all(|c| c.is_alphanumeric() || c == '_'),
        "Invalid identifier {s}"
    );
    Ok(s)
}
fn diagram(args: &Value) -> Result<Value> {
    let schema = ident(args, "schema")?;
    let mut tables = json!({});
    let mut keys = std::collections::HashSet::new();
    let mut refs = vec![];
    let input = args["tables"].as_array().context("Expected tables")?;
    ensure!((1..=100).contains(&input.len()), "Expected 1–100 tables");
    for t in input {
        let name = ident(t, "name")?;
        let key = format!("{schema}.{name}");
        ensure!(tables.get(&key).is_none(), "Duplicate table {name}");
        let mut cols = vec![];
        for c in t["columns"].as_array().context("Expected columns")? {
            let col = ident(c, "name")?;
            ensure!(keys.insert((name, col)), "Duplicate column {name}.{col}");
            let ty = text(c, "type")?;
            ensure!(
                ty.chars()
                    .all(|c| c.is_alphanumeric() || " _(),[]".contains(c)),
                "Invalid column type"
            );
            let mut reference = Value::Null;
            if !c["references"].is_null() {
                let r = &c["references"];
                let pair = (ident(r, "table")?, ident(r, "column")?);
                refs.push(pair);
                reference = json!({"schema":schema,"table":pair.0,"column":pair.1});
            }
            let primary = c["isPrimary"].as_bool().unwrap_or(false);
            cols.push(json!({"name":col,"type":ty,"isPrimary":primary,"isNullable":!primary && c["isNullable"].as_bool().unwrap_or(false),"references":reference}));
        }
        ensure!(!cols.is_empty(), "Missing columns for {name}");
        tables[key] = json!({"schema":schema,"name":name,"columns":cols});
    }
    for pair in refs {
        ensure!(
            keys.contains(&pair),
            "Unknown reference {}.{}",
            pair.0,
            pair.1
        );
    }
    Ok(tables)
}

fn workflow(args: &Value) -> Result<(Vec<Value>, Vec<Value>)> {
    let sql = text(args, "sql")?;
    crate::sql_guards::ensure_read_only_sql(sql)?;
    let mut nodes = vec![
        json!({"id":"n0","type":"trigger-manual","name":"Manual Trigger","config":{}}),
        json!({"id":"n1","type":"db-query","name":"SQL Query","config":{"sql":sql}}),
    ];
    if let Some(steps) = args.get("steps") {
        for step in steps.as_array().context("Expected steps")? {
            let ty = text(step, "type")?;
            let (name, config) = match ty {
                "data-sort" => (
                    "Sort",
                    json!({"field":text(step,"field")?,"direction":if step["direction"]=="desc" {"desc"}else{"asc"}}),
                ),
                "data-limit" => (
                    "Limit",
                    json!({"limit":step["limit"].as_u64().context("Expected limit")?,"offset":0}),
                ),
                "data-deduplicate" => ("Remove duplicates", json!({"key":text(step,"field")?})),
                _ => anyhow::bail!("Unsupported step {ty}"),
            };
            nodes.push(
                json!({"id":format!("n{}",nodes.len()),"type":ty,"name":name,"config":config}),
            );
        }
    }
    let edges = (1..nodes.len())
        .map(|i| json!({"id":format!("e{i}"),"source":format!("n{}",i-1),"target":format!("n{i}")}))
        .collect();
    Ok((nodes, edges))
}

pub fn save(tool: &str, connection: i64, db_type: &str, args: &Value) -> Result<Value> {
    let name = text(args, "name")?;
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now();
    match tool {
        "create_erd" => {
            let tables = diagram(args)?;
            let stamp = now.to_rfc3339();
            rexa_store::Store::open()?.append_diagram(connection,json!({"id":id,"name":name,"dbType":db_type,"schemaName":ident(args,"schema")?,"tables":tables,"createdAt":stamp,"updatedAt":stamp}))?;
        }
        "create_workflow" => {
            let (nodes, edges) = workflow(args)?;
            rexa_store::canvas::open_workflow_db()?.execute("INSERT INTO workflows(id,connection_id,name,description,nodes_json,edges_json,created_at,updated_at,schedule_enabled) VALUES(?1,?2,?3,'',?4,?5,?6,?6,0)",(&id,connection,name,serde_json::to_string(&nodes)?,serde_json::to_string(&edges)?,now.timestamp_millis()))?;
        }
        _ => anyhow::bail!("Unknown tool"),
    }
    Ok(json!({"saved":true,"name":name,"id":id,"executed":false}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_chain() {
        let (nodes, edges) =
            workflow(&json!({"sql":"SELECT 1","steps":[{"type":"data-limit","limit":5}]})).unwrap();
        assert_eq!(nodes[0]["type"], "trigger-manual");
        assert_eq!(edges[1]["target"], nodes[2]["id"]);
        assert!(workflow(&json!({"sql":"DELETE FROM customers"})).is_err());
    }
    #[test]
    fn check_links() {
        let mut args = json!({"schema":"public","tables":[{"name":"people","columns":[{"name":"id","type":"int"},{"name":"parent","type":"int","references":{"table":"people","column":"id"}}]}]});
        assert_eq!(
            diagram(&args).unwrap()["public.people"]["columns"][1]["references"]["schema"],
            "public"
        );
        args["tables"][0]["columns"][1]["references"]["column"] = json!("absent");
        assert!(diagram(&args).is_err());
    }
}
