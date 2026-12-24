#!/usr/bin/env bash
# Run from any directory. The test only writes to a new disposable MongoDB.
set -euo pipefail
cd "$(dirname "$0")/.."
container=$(docker run --rm -d -p 127.0.0.1::27017 mongo:8.0 --setParameter enableTestCommands=1)
trap 'docker stop "$container" >/dev/null' EXIT
address=$(docker port "$container" 27017/tcp)
export REXA_MONGO_TEST_STALL=1
export REXA_MONGO_TEST_PORT="${address##*:}"
cargo test --locked -p rexa-drivers --test mongo_export -- --ignored --nocapture
