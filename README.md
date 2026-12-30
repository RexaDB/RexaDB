# RexaDB

> Modern database studio for teams who ship.

[![Website](https://img.shields.io/badge/Website-rexadb.app-black)](https://www.rexadb.app)
[![Download](https://img.shields.io/badge/Download-RexaDB-blue)](https://www.rexadb.app/download)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-green)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2)](https://discord.gg/zPaWuPAwXy)
[![GitHub](https://img.shields.io/github/stars/RexaDB/RexaDB?style=social)](https://github.com/RexaDB/RexaDB)

<a href="https://www.rexadb.app">
  <img src="https://www.rexadb.app/opengraph.png" alt="RexaDB - Modern Desktop Database Studio" width="100%" />
</a>

RexaDB is a modern desktop database studio for PostgreSQL, MySQL, SQLite, MongoDB, and more. Visualize schemas, write SQL, browse data, and let AI handle the heavy lifting — all from one fast, keyboard-friendly app. It is a native app written in Rust and rendered on the GPU with [GPUI](https://www.gpui.rs).

Supports **100+ databases through JDBC** — PostgreSQL, MySQL, SQLite, MongoDB, Redis, MariaDB, ClickHouse, SQL Server, Supabase, Neon, Turso, PlanetScale, Timescale, and more. Sign in with your provider and your databases appear instantly, no saved connections needed.

## Key Features

- **Fast data browsing** — Virtualized grid that handles millions of rows, with filtering and record inspection
- **Lightning queries** — Multi-tab SQL editor with split-view results, autocomplete, formatting, EXPLAIN / profiling, and export to CSV, JSON, or Markdown
- **Schema visualization** — Interactive ER diagrams with real-time updates, relationship explorer, and schema documentation
- **AI Agent** — Generate complex queries, understand schemas, and get results without switching context (Anthropic, Google, OpenAI, and more)
- **Workflow Automation** — Scheduled jobs, chained actions, and one-click runtimes
- **Safe by design** — Read-only mode, transaction safeguards, and connection encryption. Your data never leaves your machine.
- **Team-ready** — Team workspaces, shared connections, role-based access, SSO, query version control, audit logging
- **Native and cross-platform** — GPUI builds for macOS (arm64 / Intel), Windows, and Linux

## Supported Databases

PostgreSQL • MySQL • SQLite • MongoDB • Redis • MariaDB • ClickHouse • SQL Server • Supabase • Neon • Turso • PlanetScale • Timescale • +100 more via JDBC

### Native compatibility presets

Search by name or protocol in **Add Connection** and press Enter to open the first result. These presets use the built-in drivers without Java. A plain URL identifies the protocol, so select the preset before pasting it.

| Native driver | Presets and default ports |
| --- | --- |
| PostgreSQL (`postgresql://`) | Citus, Greenplum, AlloyDB, Aurora PostgreSQL and CrateDB (5432), EDB Postgres Advanced Server (5444), Materialize (6875), RisingWave (4566), QuestDB (8812) |
| MySQL (`mysql://`) | Aurora MySQL (3306), TiDB (4000), SingleStore (3306), OceanBase in MySQL mode (2881), StarRocks (9030), Apache Doris (9030), Vitess (15306) |
| Redis (`redis://` or `rediss://`) | Valkey, KeyDB, Dragonfly (6379) |
| MongoDB (`mongodb://`) | FerretDB (27017) |

Use the port and TLS settings supplied by your server. For password-only Redis authentication, leave the username blank. Server support for catalog queries, schema editing and administrative commands varies. Test Connection checks connectivity with the driver's ping.

### Trino and PrestoDB

Choose the matching coordinator URL so RexaDB sends the correct protocol headers. Both use port 8080 unless specified. Use HTTPS for password authentication. The coordinator must return pagination URLs on the same origin.

- Trino — `trino+https://user@host:8443?catalog=hive&schema=default`
- PrestoDB — `presto+https://user@host:8443?catalog=hive&schema=default`
- For local HTTP servers without passwords, use `trino://` or `presto://`.

## Downloads

Download RexaDB free (no credit card required):

- **Website:** https://www.rexadb.app/download
- **All builds:** [GitHub Releases](https://github.com/RexaDB/RexaDB/releases)

macOS • Windows • Linux

## Getting Started (Development)

The app is a Rust workspace in [`native/`](native). You need [rustup](https://rustup.rs) (the toolchain version is pinned in `native/rust-toolchain.toml`) and your platform's native build tools: Xcode on macOS, Visual Studio Build Tools on Windows, or the packages listed under "Linux dependencies" in [`native-build.yml`](.github/workflows/native-build.yml).

```bash
cd native

# run the app
cargo run -p rexa-app

# run the tests
cargo test --workspace
```

Two optional bridges add more databases. Build them from the repository root:

```bash
# JDBC databases (needs JDK 21)
bash resources/java-bridge/build.sh

# Oracle
cargo build --release --manifest-path native/oracle-bridge/Cargo.toml
```

| Path | Contents |
| --- | --- |
| `native/` | The app, its packaging and the Oracle bridge |
| `native/release.json` | App version, updater key and signing identity |
| `resources/` | JDBC bridge source and extension examples |

## Install with Nix (NixOS / nix)

The flake packages the desktop app for Linux, plus a dev shell that also works on macOS.

```bash
nix run github:RexaDB/RexaDB               # launch RexaDB
nix profile install github:RexaDB/RexaDB   # install into your profile
nix develop                                # dev shell, inside a checkout
```

Home Manager:

```nix
# inputs.rexadb.url = "github:RexaDB/RexaDB";
imports = [ inputs.rexadb.homeManagerModules.default ];

programs.rexadb = {
  enable = true;
  package = inputs.rexadb.packages.${pkgs.system}.rexadb;
};
```

A Nix install can't replace its own files, so the app shows **Update via nix** when a newer version is out. Run `nix flake update` and rebuild your configuration, or `nix profile upgrade` for a profile install.

## Links

- Website: https://www.rexadb.app
- Download: https://www.rexadb.app/download
- Blog: https://www.rexadb.app/blog
- Changelog: https://www.rexadb.app/changelog
- Contact: https://www.rexadb.app/contact
- Sponsor: https://www.rexadb.app/sponsor
- Privacy: https://www.rexadb.app/privacy
- Network activity and opt-outs: [docs/network-activity.md](docs/network-activity.md)
- Discord: https://discord.gg/zPaWuPAwXy
- X: https://x.com/RexaDB
- YouTube: https://www.youtube.com/@RexaDB

## Sponsors

Thank you to our sponsors for supporting RexaDB:

[![Greptile: The War on Bugs](https://www.greptile.com/badge.svg)](https://www.greptile.com/?utm_source=oss_badge&utm_medium=readme&utm_campaign=greptile_for_open_source)

### Sponsored by Neon

<a href="https://neon.com">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://neon.com/brand/neon-logo-dark-color.svg" />
    <img src="https://neon.com/brand/neon-logo-light-color.svg" alt="Sponsored by Neon" width="157" />
  </picture>
</a>

## License

RexaDB is licensed under the [GNU General Public License v3.0](LICENSE) (GPL-3.0-or-later).

## Copyright

© 2026 RexaDB. All rights reserved.

### Testing native compatibility

From `native/`, run `python3 tools/test-native-presets.py` with Rust dependencies cached and PostgreSQL, MariaDB and Redis server tools on PATH. Set `REXA_TEST_TMPDIR` to a directory with at least 1 GiB free if `/tmp` is low on space. The script starts disposable loopback servers and runs driver tests against PostgreSQL, MariaDB, Redis and file-backed SQLite. It also tests Trino and PrestoDB with a local HTTP fixture. The SQL preset checks cover routing, catalog discovery, grid edits and reconnects on the shared protocol servers. They do not certify vendor-specific behavior or exercise the desktop UI.
