#!/usr/bin/env bash
# Feature Lab (command line): run the data-tools end-to-end suite and/or set up
# a local PostgreSQL sandbox to try the features by hand in the app.
#
#   tools/feature-lab.sh test      # run the e2e suite (SQLite always, Postgres if reachable)
#   tools/feature-lab.sh sandbox   # create db rexa_lab_test + schema rexa_lab with fake data, print the URL
#   tools/feature-lab.sh drop      # drop the sandbox schema
#
# Env: REXA_TEST_PG (default postgres://$USER@localhost/rexa_lab_test), REXA_TEST_MYSQL (optional).
set -euo pipefail
cd "$(dirname "$0")/.."

PG_URL="${REXA_TEST_PG:-postgres://${USER}@localhost/rexa_lab_test}"
export REXA_TEST_PG="$PG_URL"
# Incremental caches are large; the build drive is tight on space.
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"

ensure_db() {
  local db="${PG_URL##*/}"; db="${db%%\?*}"
  if command -v psql >/dev/null && ! psql "$PG_URL" -c 'SELECT 1' >/dev/null 2>&1; then
    echo "Creating database $db…"
    createdb "$db" 2>/dev/null || true
  fi
}

case "${1:-test}" in
  test)
    ensure_db
    cargo test -p rexa-features --test data_tools_e2e -- --nocapture --test-threads=1
    ;;
  sandbox)
    ensure_db
    REXA_LAB_KEEP=1 cargo test -p rexa-features --test data_tools_e2e postgres_sandbox -- --nocapture --ignored
    echo
    echo "Sandbox ready. Add this connection in RexaDB, then open Command menu → Feature Lab:"
    echo "  $PG_URL   (schema rexa_lab: lab_customers, lab_products, lab_orders)"
    ;;
  drop)
    psql "$PG_URL" -c 'DROP SCHEMA IF EXISTS rexa_lab CASCADE'
    ;;
  *)
    sed -n '2,10p' "$0"; exit 1 ;;
esac
