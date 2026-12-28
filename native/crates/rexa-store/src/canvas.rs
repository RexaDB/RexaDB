use crate::Store;
use rusqlite::{Connection, OpenFlags};
use std::time::Duration;

pub fn open_workflow_db() -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        Store::database_path(),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflows (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, description TEXT, nodes_json TEXT NOT NULL DEFAULT '[]',
            schedule_enabled INTEGER DEFAULT 0, schedule_type TEXT, schedule_value TEXT, last_run_at INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
            connection_id INTEGER, edges_json TEXT NOT NULL DEFAULT '[]');
         CREATE TABLE IF NOT EXISTS workflow_runs (id TEXT PRIMARY KEY NOT NULL, workflow_id TEXT NOT NULL, status TEXT NOT NULL, started_at INTEGER NOT NULL,
            finished_at INTEGER, nodes_output_json TEXT, error TEXT, trigger TEXT NOT NULL);",
    )?;
    let columns: Vec<String> = db
        .prepare("PRAGMA table_info(workflows)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    for (name, decl) in [
        ("connection_id", "INTEGER"),
        ("description", "TEXT"),
        ("edges_json", "TEXT NOT NULL DEFAULT '[]'"),
        ("schedule_enabled", "INTEGER DEFAULT 0"),
        ("schedule_type", "TEXT"),
        ("schedule_value", "TEXT"),
        ("last_run_at", "INTEGER"),
    ] {
        if !columns.iter().any(|c| c == name) {
            db.execute_batch(&format!("ALTER TABLE workflows ADD COLUMN {name} {decl}"))?;
        }
    }
    Ok(db)
}

impl Store {
    pub fn append_diagram(
        &self,
        connection: i64,
        project: serde_json::Value,
    ) -> anyhow::Result<()> {
        let key = format!("rexa-db-erd-projects-{connection}");
        self.db.execute("INSERT INTO app_settings(key,value,updated_at) VALUES(?1,json_array(json(?2)),?3)
            ON CONFLICT(key) DO UPDATE SET value=json_insert(app_settings.value,'$[#]',json(?2)),updated_at=?3
            WHERE json_type(app_settings.value)='array'",(key,project.to_string(),crate::now_millis()))?
            .eq(&1).then_some(()).ok_or_else(|| anyhow::anyhow!("Invalid diagram collection"))
    }
}

impl Store {
    pub fn workflow_names(&self, connection: i64) -> anyhow::Result<Vec<(String, String)>> {
        let mut stmt = self
            .db
            .prepare("SELECT id,name FROM workflows WHERE connection_id=?1")?;
        let rows = stmt.query_map([connection], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn diagram_names(&self, connection: i64) -> anyhow::Result<Vec<(String, String)>> {
        let mut stmt=self.db.prepare("SELECT json_extract(j.value,'$.id'),json_extract(j.value,'$.name') FROM app_settings s,json_each(s.value) j WHERE s.key=?1")?;
        let rows = stmt.query_map([format!("rexa-db-erd-projects-{connection}")], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[test]
fn diagrams_append_per_connection() -> anyhow::Result<()> {
    let store = Store {
        db: Connection::open_in_memory()?,
    };
    store.db.execute_batch(
        "CREATE TABLE app_settings(key TEXT PRIMARY KEY,value TEXT,updated_at INTEGER)",
    )?;
    for id in ["a", "b"] {
        store.append_diagram(4, serde_json::json!({"id":id,"name":"Test"}))?;
    }
    assert_eq!(store.diagram_names(4)?.len(), 2);
    assert!(store.diagram_names(5)?.is_empty());
    Ok(())
}
