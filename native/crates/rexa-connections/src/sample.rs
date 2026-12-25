//! The sample shop: a small SQLite file new users can open from onboarding.
//! Rows are generated from fixed lists, so every install gets the same data.

use anyhow::Result;
use rexa_store::{ConnectionDraft, Store};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

pub const NAME: &str = "Sample shop";

/// (name, city, joined)
const CUSTOMERS: [(&str, &str, &str); 16] = [
    ("Amara Okafor", "Lagos", "2026-11-28"),
    ("Mateo Rivera", "Mexico City", "2026-11-21"),
    ("Ingrid Solberg", "Oslo", "2026-11-09"),
    ("Kenji Watanabe", "Osaka", "2026-10-30"),
    ("Leila Haddad", "Amman", "2026-10-17"),
    ("Tom\u{e1}s Novotn\u{fd}", "Brno", "2026-10-02"),
    ("Priya Raman", "Chennai", "2026-09-24"),
    ("Callum Fraser", "Glasgow", "2026-09-11"),
    ("Sofia Marchetti", "Turin", "2026-08-29"),
    ("Noah Lindqvist", "Malm\u{f6}", "2026-08-15"),
    ("Yara Mansour", "Beirut", "2026-08-03"),
    ("Daniel Mbeki", "Durban", "2026-07-19"),
    ("Hana Kim", "Busan", "2026-07-06"),
    ("Lucas Moreau", "Lyon", "2026-06-22"),
    ("Elif Demir", "Izmir", "2026-06-10"),
    ("Grace Whitlock", "Portland", "2026-05-27"),
];

const PRODUCTS: [(&str, &str, i64); 10] = [
    ("Walnut desk tray", "Office", 4800),
    ("Linen notebook", "Office", 1600),
    ("Brass page marker", "Office", 900),
    ("Stoneware mug", "Kitchen", 2200),
    ("Pour-over stand", "Kitchen", 5400),
    ("Cotton apron", "Kitchen", 3600),
    ("Wool throw", "Home", 8900),
    ("Beeswax candle", "Home", 1800),
    ("Oak picture frame", "Home", 3200),
    ("Canvas tote", "Travel", 2600),
];

const STATUSES: [&str; 5] = ["delivered", "delivered", "shipped", "processing", "refunded"];

/// Create the sample file, or reuse it.
pub fn file() -> Result<PathBuf> {
    let path = rexa_store::app_data_dir().join("sample-shop.db");
    create(&path)?;
    Ok(path)
}

/// Safe to call from several threads (the preview and "Try the sample shop") and
/// from several running copies of the app.
fn create(path: &Path) -> Result<()> {
    static CREATING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = CREATING.lock().unwrap_or_else(|p| p.into_inner());
    if path.exists() {
        return Ok(());
    }
    // Build beside it, so an interrupted write never leaves half a database.
    let partial = path.with_extension(format!("{}.partial", std::process::id()));
    std::fs::remove_file(&partial).ok();
    let result = write(&partial).and_then(|()| Ok(std::fs::rename(&partial, path)?));
    if result.is_err() {
        std::fs::remove_file(&partial).ok();
        // Another copy of the app got there first.
        if path.exists() {
            return Ok(());
        }
    }
    result
}

/// The sample's saved connection, created on first use.
pub fn ensure() -> Result<i64> {
    let target = file()?.to_string_lossy().to_string();
    let store = Store::open()?;
    if let Some(existing) = store.connections()?.into_iter().find(|c| c.connection_string == target) {
        return Ok(existing.id);
    }
    store.create_connection(ConnectionDraft {
        name: Some(NAME.into()),
        connection_string: Some(target),
        connection_type: Some("sqlite".into()),
        ..Default::default()
    })
}

fn write(path: &Path) -> Result<()> {
    let mut db = Connection::open(path)?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL UNIQUE, city TEXT NOT NULL, joined TEXT NOT NULL);
         CREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT NOT NULL, category TEXT NOT NULL, price_cents INTEGER NOT NULL);
         CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id), status TEXT NOT NULL, placed_at TEXT NOT NULL);
         CREATE TABLE order_items (order_id INTEGER NOT NULL REFERENCES orders(id), product_id INTEGER NOT NULL REFERENCES products(id), quantity INTEGER NOT NULL, PRIMARY KEY (order_id, product_id));
         CREATE INDEX orders_by_customer ON orders(customer_id);
         CREATE VIEW customer_totals AS
           SELECT c.id, c.name, count(DISTINCT o.id) AS orders, sum(i.quantity * p.price_cents) AS spent_cents
           FROM customers c JOIN orders o ON o.customer_id = c.id JOIN order_items i ON i.order_id = o.id JOIN products p ON p.id = i.product_id
           GROUP BY c.id;",
    )?;
    for (i, (name, city, joined)) in CUSTOMERS.iter().enumerate() {
        let id = i as i64 + 1;
        tx.execute("INSERT INTO customers VALUES (?1, ?2, ?3, ?4, ?5)", params![id, name, format!("customer{id}@example.com"), city, joined])?;
    }
    for (i, (name, category, price)) in PRODUCTS.iter().enumerate() {
        tx.execute("INSERT INTO products VALUES (?1, ?2, ?3, ?4)", params![i as i64 + 1, name, category, price])?;
    }
    for n in 0..120i64 {
        let id = 1001 + n;
        tx.execute(
            "INSERT INTO orders VALUES (?1, ?2, ?3, date('2026-12-20', ?4))",
            params![id, (n * 7) % 16 + 1, STATUSES[(n * 3 % 5) as usize], format!("-{} days", n * 3 / 2)],
        )?;
        for k in 0..=(n % 3) {
            tx.execute("INSERT INTO order_items VALUES (?1, ?2, ?3)", params![id, (n + k * 3) % 10 + 1, (n + k) % 4 + 1])?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes to the real data directory, so run it alone:
    /// `REXADB_DATA_DIR=<empty dir> cargo test -p rexa-connections ensure_ -- --ignored`
    #[test]
    #[ignore]
    fn ensure_reuses_the_saved_connection() {
        assert!(std::env::var("REXADB_DATA_DIR").is_ok(), "set REXADB_DATA_DIR to a throwaway directory");
        let id = ensure().unwrap();
        assert_eq!(ensure().unwrap(), id);
        let saved = Store::open().unwrap().connections().unwrap();
        assert_eq!(saved.iter().filter(|c| c.name == NAME && c.kind == "sqlite").count(), 1);
    }

    #[test]
    fn concurrent_callers_share_one_file() {
        let dir = std::env::temp_dir().join(format!("rexa-sample-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("sample-shop.db");
        std::thread::scope(|s| {
            let callers: Vec<_> = (0..8).map(|_| s.spawn(|| create(&path))).collect();
            for c in callers {
                c.join().unwrap().unwrap();
            }
        });
        let customers = Connection::open(&path).unwrap().query_row("SELECT count(*) FROM customers", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(customers, 16);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no partial files left behind");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn sample_is_complete_and_consistent() {
        let path = std::env::temp_dir().join(format!("rexa-sample-{}.db", uuid::Uuid::new_v4()));
        write(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM customers"), 16);
        assert_eq!(count("SELECT count(*) FROM orders"), 120);
        assert_eq!(count("SELECT count(*) FROM customer_totals"), 16);
        assert_eq!(count("SELECT count(*) FROM pragma_foreign_key_check"), 0);
        assert_eq!(count("SELECT count(*) FROM orders o LEFT JOIN order_items i ON i.order_id = o.id WHERE i.order_id IS NULL"), 0);
        drop(db);
        std::fs::remove_file(path).ok();
    }
}
