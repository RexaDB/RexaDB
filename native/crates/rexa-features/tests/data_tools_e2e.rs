//! End-to-end checks for the data tools (fake data, query parameters, pivot,
//! data diff, visual EXPLAIN, activity monitor, PII masking, Excel/Parquet,
//! notebooks, migrations) against real databases — the same suite the
//! in-app Feature Lab runs.
//!
//! * SQLite: always (temporary file).
//! * PostgreSQL: `REXA_TEST_PG`, default `postgres://$USER@localhost/rexa_lab_test`
//!   (`createdb rexa_lab_test`); skipped when unreachable. Uses schema `rexa_lab`.
//! * MySQL: only when `REXA_TEST_MYSQL` is set.
//!
//! Run: `cargo test -p rexa-features --test data_tools_e2e -- --nocapture`

use rexa_drivers::{connect, Kind};
use rexa_features::lab::{self, Status};

async fn run(name: &str, kind: Kind, cs: &str) {
    let driver = match connect(kind, cs).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("skipping {name}: {e:#}");
            return;
        }
    };
    let scratch = std::env::temp_dir().join(format!("rexa-e2e-{name}-{}", std::process::id()));
    let results = lab::run_all(&driver, &scratch).await;
    let _ = std::fs::remove_dir_all(&scratch);
    eprintln!("\n── {name} ──");
    for r in &results {
        eprintln!("{:<5} {:<18} {:>6} ms  {}", format!("{:?}", r.status).to_uppercase(), r.feature, r.ms, r.detail);
    }
    lab::reset_sandbox(&driver).await.ok();
    assert_eq!(results.len(), 10, "{name}: suite stopped early: {results:#?}");
    let failed: Vec<_> = results.iter().filter(|r| r.status == Status::Fail).collect();
    assert!(failed.is_empty(), "{name}: failed checks: {failed:#?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite() {
    let path = std::env::temp_dir().join(format!("rexa-e2e-{}.db", std::process::id()));
    run("sqlite", Kind::Sqlite, &path.display().to_string()).await;
    let _ = std::fs::remove_file(path);
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres() {
    let cs = std::env::var("REXA_TEST_PG").unwrap_or_else(|_| format!("postgres://{}@localhost/rexa_lab_test", std::env::var("USER").unwrap_or_default()));
    run("postgres", Kind::Postgres, &cs).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mysql() {
    let Ok(cs) = std::env::var("REXA_TEST_MYSQL") else { return };
    run("mysql", Kind::MySql, &cs).await;
}

/// `tools/feature-lab.sh sandbox`: build the Postgres sandbox and keep it.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn postgres_sandbox() {
    let cs = std::env::var("REXA_TEST_PG").unwrap_or_else(|_| format!("postgres://{}@localhost/rexa_lab_test", std::env::var("USER").unwrap_or_default()));
    let driver = connect(Kind::Postgres, &cs).await.expect("connect to REXA_TEST_PG");
    let schema = lab::seed_sandbox(&driver).await.expect("seed sandbox");
    eprintln!("sandbox ready in schema {schema}");
}
