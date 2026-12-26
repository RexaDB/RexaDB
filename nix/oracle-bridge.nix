{ pkgs, lib, src }:

# Native Oracle thin-driver bridge (`native/oracle-bridge`).
# Mirrors `scripts/build-oracle-bridge.mjs` (`cargo build --release`).
pkgs.rustPlatform.buildRustPackage {
  pname = "rexadb-oracle-bridge";
  version = "0.1.0"; # keep in sync with native/oracle-bridge/Cargo.toml
  src = "${src}/native/oracle-bridge";
  cargoLock.lockFile = ../native/oracle-bridge/Cargo.lock;
  # NOTE: no `cargoHash` — current nixpkgs `buildRustPackage` fetches each
  # crate as a fixed-output derivation hashed from Cargo.lock (proven by CI:
  # this package built green with the lockfile alone).
  doCheck = false;

  nativeBuildInputs = [
    pkgs.pkg-config
    pkgs.cmake # aws-lc-sys native build
    pkgs.perl # aws-lc-sys build scripts
  ];

  buildInputs = [ pkgs.openssl ];

  meta = {
    description = "RexaDB native Oracle thin-driver bridge";
    license = lib.licenses.gpl3Plus;
    mainProgram = "rexadb-oracle-bridge";
  };
}
