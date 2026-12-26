{ pkgs, lib, ... }:

# Dev shell for RexaDB: rust for the GPUI app, JDK 21 for the JDBC bridge, and
# bun for `scripts/` and the backend functions in `neon/`.
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [
    bun
    cargo
    cmake
    jdk21
    jq
    nodejs
    perl
    pkg-config
    python3
    rustPlatform.bindgenHook
    rustc
  ];

  buildInputs = with pkgs; [
    openssl
    zstd
  ] ++ lib.optionals stdenv.hostPlatform.isLinux [
    dbus
    fontconfig
    freetype
    libxkbcommon
    vulkan-loader
    wayland
    xorg.libX11
    xorg.libxcb
  ];

  shellHook = lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
    export LD_LIBRARY_PATH="${lib.makeLibraryPath (with pkgs; [ libxkbcommon vulkan-loader wayland ])}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  '';
}
