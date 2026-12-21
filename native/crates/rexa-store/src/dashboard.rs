use crate::Store;
use anyhow::Result;
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde_json::Value;

impl Store {
    pub fn dashboard_names(&self, connection: i64) -> Result<Vec<(String, String)>> {
        let mut stmt = self.db.prepare(
            "SELECT json_extract(value,'$.id'), json_extract(value,'$.name')
             FROM dashboard_state, json_each(dashboards_json) WHERE connection_id=?1"
        )?;
        let rows = stmt.query_map([connection], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }


    /// Append without replacing dashboards saved by another window or changing folders.
    pub fn append_dashboard(&mut self, connection: i64, dashboard: Value) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS dashboard_state (connection_id INTEGER PRIMARY KEY, dashboards_json TEXT NOT NULL DEFAULT '[]', folders_json TEXT NOT NULL DEFAULT '[]', updated_at INTEGER NOT NULL DEFAULT 0)")?;
        let raw: Option<String> = tx
            .query_row(
                "SELECT dashboards_json FROM dashboard_state WHERE connection_id=?1",
                [connection],
                |r| r.get(0),
            )
            .optional()?;
        let mut items: Vec<Value> = serde_json::from_str(raw.as_deref().unwrap_or("[]"))?;
        items.push(dashboard);
        tx.execute("INSERT INTO dashboard_state(connection_id,dashboards_json,folders_json,updated_at) VALUES(?1,?2,'[]',?3) ON CONFLICT(connection_id) DO UPDATE SET dashboards_json=excluded.dashboards_json,updated_at=excluded.updated_at",
            (connection, serde_json::to_string(&items)?, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64))?;
        tx.commit()?;
        Ok(())
    }
}
