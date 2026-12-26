# Nix flake for RexaDB (see `nix/` for the derivations).
#
# Quick start:
#   nix develop          # toolchain (rust, jdk21, bun)
#   nix build .#rexadb   # desktop app (Linux)
#   nix run .            # launch the desktop app (Linux)
{
  description = "RexaDB — modern database studio (Nix flake)";

  # Prebuilt release binaries. Replace PASTE_PUBLIC_KEY with the key shown
  # on https://app.cachix.org/cache/rexadb after creating the cache —
  # until then, remove the extra-trusted-public-keys line (nix falls back
  # to building from source).
  nixConfig = {
    extra-substituters = [ "https://rexadb.cachix.org" ];
    extra-trusted-public-keys = [ "rexadb.cachix.org-1:PASTE_PUBLIC_KEY" ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
  };

  outputs = inputs@{ self, nixpkgs, flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      perSystem = { system, ... }:
        let
          pkgs = import nixpkgs { inherit system; };
          lib = pkgs.lib;
          version = (lib.importJSON ./native/release.json).version;
          isLinux = pkgs.stdenv.hostPlatform.isLinux;

          oracle_bridge = pkgs.callPackage ./nix/oracle-bridge.nix { src = self; };
          java_bridge = pkgs.callPackage ./nix/java-bridge.nix { inherit version; src = self; };
          rexadb = pkgs.callPackage ./nix/rexadb.nix {
            inherit version oracle_bridge java_bridge;
            src = self;
          };
        in
        {
          formatter = pkgs.nixpkgs-fmt;

          devShells.default = pkgs.callPackage ./nix/devshell.nix { };

          packages =
            {
              rexadb-oracle-bridge = oracle_bridge;
              java-bridge = java_bridge;
            }
            // lib.optionalAttrs isLinux {
              inherit rexadb;
              default = rexadb;
            };

          apps = lib.optionalAttrs isLinux {
            default = {
              type = "app";
              program = lib.getExe rexadb;
            };
          };
        };

      flake = {
        homeManagerModules.default = import ./nix/home-manager-module.nix;
      };
    };
}
