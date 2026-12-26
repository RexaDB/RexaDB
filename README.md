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
| `neon/`, `neon.ts` | Backend functions and migrations for accounts and cloud sync |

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
