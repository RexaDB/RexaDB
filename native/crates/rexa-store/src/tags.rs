//! Connection tags (`tags`) and table tags (`table_tags`).
//!
//! Two views cache these lists independently (the studio sidebar and the
//! tables page). Writing them with a full delete-and-replace made whichever
//! view saved last erase the other's changes, so [`apply`] reconciles against
//! the snapshot the caller loaded and only touches the rows that changed.

use rusqlite::params;
use std::collections::HashMap;

type Tags = Vec<(String, String)>;
type TableTags = HashMap<String, Vec<String>>;

fn open() -> Option<rusqlite::Connection> {
    let db = rusqlite::Connection::open(crate::Store::database_path()).ok()?;
    db.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS tags (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER REFERENCES connections(id) ON DELETE CASCADE, name TEXT NOT NULL, color TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS table_tags (id INTEGER PRIMARY KEY AUTOINCREMENT, connection_id INTEGER REFERENCES connections(id) ON DELETE CASCADE, table_name TEXT NOT NULL, tag_name TEXT NOT NULL);",
    )
    .ok()?;
    Some(db)
}

/// Loads the current tag list and `"schema.table"` → tag names for a connection.
pub fn load(connection_id: i64) -> (Tags, TableTags) {
    let mut tags = Vec::new();
    let mut table_tags: TableTags = HashMap::new();
    let Some(db) = open() else { return (tags, table_tags) };
    if let Ok(mut s) = db.prepare("SELECT name, color FROM tags WHERE connection_id = ?1 ORDER BY id") {
        if let Ok(rows) = s.query_map([connection_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            tags = rows.flatten().collect();
        }
    }
    if let Ok(mut s) = db.prepare("SELECT table_name, tag_name FROM table_tags WHERE connection_id = ?1") {
        if let Ok(rows) = s.query_map([connection_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            for (t, n) in rows.flatten() {
                table_tags.entry(t).or_default().push(n);
            }
        }
    }
    (tags, table_tags)
}

/// Applies the difference between `before` (the caller's snapshot) and `after`
/// (its current state). Rows another view added or removed in the meantime are
/// left alone.
pub fn apply(connection_id: i64, before: &(Tags, TableTags), after: &(Tags, TableTags)) -> rusqlite::Result<()> {
    let Some(mut db) = open() else { return Ok(()) };
    let (before_tags, before_table_tags) = before;
    let (tags, table_tags) = after;
    let tx = db.transaction()?;
    for (name, color) in tags {
        match before_tags.iter().find(|(n, _)| n == name) {
            Some((_, old)) if old == color => {}
            Some(_) => {
                tx.execute(
                    "UPDATE tags SET color = ?1 WHERE connection_id = ?2 AND name = ?3",
                    params![color, connection_id, name],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO tags(connection_id, name, color) SELECT ?1, ?2, ?3
                     WHERE NOT EXISTS (SELECT 1 FROM tags WHERE connection_id = ?1 AND name = ?2)",
                    params![connection_id, name, color],
                )?;
            }
        }
    }
    for (name, _) in before_tags {
        if !tags.iter().any(|(n, _)| n == name) {
            tx.execute(
                "DELETE FROM tags WHERE connection_id = ?1 AND name = ?2",
                params![connection_id, name],
            )?;
        }
    }
    for (table, names) in table_tags {
        for name in names {
            if !before_table_tags.get(table).is_some_and(|old| old.contains(name)) {
                tx.execute(
                    "INSERT INTO table_tags(connection_id, table_name, tag_name)
                     SELECT ?1, ?2, ?3
                     WHERE NOT EXISTS (SELECT 1 FROM table_tags WHERE connection_id = ?1 AND table_name = ?2 AND tag_name = ?3)",
                    params![connection_id, table, name],
                )?;
            }
        }
    }
    for (table, names) in before_table_tags {
        for name in names {
            if !table_tags.get(table).is_some_and(|new| new.contains(name)) {
                tx.execute(
                    "DELETE FROM table_tags WHERE connection_id = ?1 AND table_name = ?2 AND tag_name = ?3",
                    params![connection_id, table, name],
                )?;
            }
        }
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_connection() -> i64 {
        // Positive ids are never used by tests elsewhere in this crate.
        -(std::process::id() as i64) - (crate::now_secs() as i64 % 100_000)
    }

    fn temp_data_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rexa-store-tags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("REXADB_DATA_DIR", &dir);
        dir
    }

    #[test]
    fn reconcile_keeps_changes_from_the_other_view() {
        let _dir = temp_data_dir();
        let id = unique_connection();
        open().unwrap().execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS connections (id INTEGER PRIMARY KEY); INSERT OR IGNORE INTO connections VALUES ({id});"
        ))
        .unwrap();

        // Both views start from the same snapshot.
        let shared: (Tags, TableTags) = (vec![("alpha".into(), "#111".into())], HashMap::new());
        apply(id, &(Vec::new(), HashMap::new()), &shared).unwrap();

        // The sidebar adds `second` and saves.
        let mut sidebar = shared.clone();
        sidebar.0.push(("second".into(), "#222".into()));
        sidebar.1.insert("public.users".into(), vec!["second".into()]);
        apply(id, &shared, &sidebar).unwrap();

        // The tables page still holds the old snapshot and adds `third`.
        let mut tables = shared.clone();
        tables.0.push(("third".into(), "#333".into()));
        tables.1.insert("public.orders".into(), vec!["third".into()]);
        apply(id, &shared, &tables).unwrap();

        let (tags, table_tags) = load(id);
        let names: Vec<&str> = tags.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"alpha"));
        assert!(names.contains(&"second"), "sidebar's tag must survive: {names:?}");
        assert!(names.contains(&"third"), "tables page's tag must survive: {names:?}");
        assert_eq!(table_tags.get("public.users"), Some(&vec!["second".to_string()]));
        assert_eq!(table_tags.get("public.orders"), Some(&vec!["third".to_string()]));

        // Deleting still works when the snapshot knows the row.
        let mut after = (tags.clone(), table_tags.clone());
        after.0.retain(|(n, _)| n != "alpha");
        apply(id, &(tags, table_tags), &after).unwrap();
        assert!(!load(id).0.iter().any(|(n, _)| n == "alpha"));
    }
}
