//! Port of lib/agents/mcp/stdio.ts (`runAgentMcpStdio`): the per-turn RexaDB
//! MCP server a CLI harness spawns as `rexadb --agent-mcp`. Configured only by
//! env (REXADB_CONNECTION_STRING, REXADB_DB_TYPE, REXADB_CONNECTION_NAME,
//! REXADB_ALLOW_SQL_READ, REXADB_ALLOW_SQL_WRITE, REXADB_MODE). stdout carries
//! only JSON-RPC; logs go to stderr. The chat-only studio artifact tools
//! (REXADB_STUDIO_ARTIFACT_FILE) are not registered: the Agents window never
//! sets that variable.

use crate::db_tools::{self, DbCtx};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn env_flag(name: &str, fallback: bool) -> bool {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v == "1" || v.eq_ignore_ascii_case("true") || v == "yes",
        _ => fallback,
    }
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn ro() -> Value {
    json!({"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false})
}

/// The tools registered by `runAgentMcpStdio`.
pub fn tool_list() -> Vec<Value> {
    let ns = json!({"type": "string", "description": "Database or schema name"});
    let schema_ns = json!({"type": "string", "description": "Schema name"});
    let table = json!({"type": "string", "description": "Table or collection name"});
    vec![
        json!({"name": "describe_connection", "description": "Describe the live RexaDB database connection, capabilities, and current agent SQL permissions.", "inputSchema": obj(json!({}), &[]), "annotations": ro()}),
        json!({"name": "list_namespaces", "description": "List databases or schemas on the current RexaDB connection.", "inputSchema": obj(json!({}), &[]), "annotations": ro()}),
        json!({"name": "list_tables", "description": "List tables or collections for a namespace/schema.", "inputSchema": obj(json!({"namespace": ns}), &[]), "annotations": ro()}),
        json!({"name": "get_table_schema", "description": "Get columns and field details for a table or collection.", "inputSchema": obj(json!({"table": table, "namespace": ns}), &["table"]), "annotations": ro()}),
        json!({"name": "get_related_tables", "description": "Get foreign-key style relationships for a table when supported.", "inputSchema": obj(json!({"table": {"type": "string", "description": "Table name"}, "namespace": schema_ns}), &["table"]), "annotations": ro()}),
        json!({"name": "sample_rows", "description": "Fetch a small sample of rows from a table (requires read permission).", "inputSchema": obj(json!({"table": table, "namespace": schema_ns, "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "Max rows (default 20)"}}), &["table"]), "annotations": ro()}),
        json!({"name": "run_sql", "description": "Run SQL (or Mongo/Redis query) against the live RexaDB connection. Writes are blocked in plan/read-only modes.", "inputSchema": obj(json!({"query": {"type": "string", "description": "SQL / Mongo JSON / Redis command"}}), &["query"]), "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": true}}),
        json!({"name": "search_schema", "description": "Fuzzy-search tables and columns by keyword.", "inputSchema": obj(json!({"query": {"type": "string", "description": "Search keyword"}}), &["query"]), "annotations": ro()}),
    ]
}

struct Server {
    connection_string: String,
    db_type: String,
    connection_name: Option<String>,
    allow_read: bool,
    allow_write: bool,
    chat_connection: Option<i64>,
    ctx: Option<DbCtx>,
}

impl Server {
    fn from_env() -> Result<Self> {
        let connection_string = std::env::var("REXADB_CONNECTION_STRING").unwrap_or_default();
        if connection_string.is_empty() {
            bail!("REXADB_CONNECTION_STRING is required for the RexaDB MCP server");
        }
        Ok(Self {
            connection_string,
            db_type: std::env::var("REXADB_DB_TYPE").ok().filter(|s| !s.is_empty() && s != "unknown").unwrap_or_default(),
            connection_name: std::env::var("REXADB_CONNECTION_NAME").ok().filter(|s| !s.is_empty()),
            allow_read: env_flag("REXADB_ALLOW_SQL_READ", true),
            allow_write: env_flag("REXADB_ALLOW_SQL_WRITE", false),
            chat_connection: std::env::var("REXADB_CHAT_CONNECTION_ID").ok().and_then(|v| v.parse().ok()),
            ctx: None,
        })
    }

    async fn ctx(&mut self) -> Result<DbCtx> {
        if let Some(c) = &self.ctx {
            return Ok(c.clone());
        }
        let driver = rexa_drivers::connect_detect(&self.db_type, &self.connection_string).await?;
        let ctx = DbCtx {
            db_type: driver.kind().as_str().to_string(),
            default_namespace: Some(driver.kind().default_schema(&self.connection_string)).filter(|s| !s.is_empty()),
            driver,
            connection_name: self.connection_name.clone(),
            allow_read: self.allow_read,
            allow_write: self.allow_write,
            // The harness passes the connection by name; map it back to its id for masking rules.
            connection_id: self.connection_name.as_deref().and_then(|n| rexa_store::Store::open().ok()?.connections().ok()?.into_iter().find(|c| c.name == n).map(|c| c.id)),
        };
        self.ctx = Some(ctx.clone());
        Ok(ctx)
    }

    fn canvas_target(&self) -> Option<i64> {
        self.chat_connection.filter(|_| self.allow_read && !self.allow_write)
    }

    fn tools(&self) -> Vec<Value> {
        let mut tools = tool_list();
        if self.canvas_target().is_some() {
            tools.push(crate::chat_dashboard::tool());
            tools.extend(crate::chat_canvas::tools().into_iter().filter(|t| t.name != "create_dashboard").map(|t|
                json!({"name":t.name,"description":t.description,"inputSchema":t.input_schema})));
        }
        tools
    }

    async fn call(&mut self, name: &str, args: &Value) -> Result<Value> {
        if matches!(name, "create_workflow" | "create_erd") {
            let Some(connection) = self.canvas_target() else { bail!("Creation unavailable") };
            return crate::chat_canvas::save(name, connection, &self.db_type, args);
        }
        if name == "create_dashboard" {
            let Some(connection) = self.canvas_target() else { bail!("Dashboard creation unavailable") };
            let ctx = self.ctx().await?;
            return crate::chat_dashboard::create(&*ctx.driver, connection, args).await;
        }
        let ctx = self.ctx().await?;
        db_tools::execute_db_tool(name, &ctx, args).await
    }
}

fn tool_text(result: Result<Value>) -> Value {
    match result {
        Ok(v) => json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}]}),
        Err(e) => json!({"content": [{"type": "text", "text": format!("Error: {e:#}")}], "isError": true}),
    }
}

async fn handle(server: &mut Server, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg["method"].as_str().unwrap_or("");
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "rexadb", "version": "1.0.0"},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": server.tools()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if !server.tools().iter().any(|t| t["name"] == name) {
                Err((-32602, format!("Tool {name} not found")))
            } else {
                let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
                Ok(tool_text(server.call(name, &args).await))
            }
        }
        m if m.starts_with("notifications/") => return None,
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    let id = id?;
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

/// Entry point for `rexadb --agent-mcp`.
pub fn run_stdio() -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let mut server = Server::from_env()?;
    let mode = std::env::var("REXADB_MODE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "rexadb-plan".into());
    eprintln!(
        "[rexadb-mcp] starting mode={mode} read={} write={} dbType={}",
        server.allow_read,
        server.allow_write,
        if server.db_type.is_empty() { "auto" } else { &server.db_type }
    );
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let mut out = Vec::new();
                for m in &batch {
                    if let Some(r) = rt.block_on(handle(&mut server, m)) {
                        out.push(r);
                    }
                }
                (!out.is_empty()).then_some(Value::Array(out))
            }
            Ok(msg) => rt.block_on(handle(&mut server, &msg)),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}})),
        };
        if let Some(r) = reply {
            writeln!(stdout, "{r}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools() {
        let names: Vec<String> = tool_list().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names.len(), 8);
        assert!(names.contains(&"run_sql".to_string()));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut s = Server { connection_string: "x".into(), db_type: String::new(), connection_name: None, allow_read: true, allow_write: false, chat_connection: None, ctx: None };
        let r = rt.block_on(handle(&mut s, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))).unwrap();
        assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 8);
        s.chat_connection = Some(42);
        assert!(s.tools().iter().any(|t| t["name"] == "create_dashboard"));
        s.allow_read = false;
        assert!(s.canvas_target().is_none());
    }
}
