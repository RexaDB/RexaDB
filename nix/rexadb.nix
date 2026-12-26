{ pkgs, lib, src, version, oracle_bridge, java_bridge }:

# RexaDB desktop app (Rust / GPUI, Linux). Same build as
# `native/tools/bundle-linux.sh`, laid out for the store instead of an AppImage.
#
# DuckDB: release builds embed it (the `duckdb` cargo feature compiles it from
# C++ source). Here the app uses the nixpkgs `duckdb` CLI instead.
let
  # Loaded with dlopen, so they never show up in the binary's RPATH.
  runtimeLibs = with pkgs; [
    libxkbcommon
    vulkan-loader
    wayland
  ];
in
pkgs.rustPlatform.buildRustPackage {
  pname = "rexadb";
  inherit version src;
  cargoRoot = "native";
  buildAndTestSubdir = "native";
  cargoLock.lockFile = ../native/Cargo.lock;
  cargoBuildFlags = [ "-p" "rexa-app" ];
  # Tests run in .github/workflows/native-build.yml.
  doCheck = false;

  nativeBuildInputs = with pkgs; [
    cmake
    makeWrapper
    perl
    pkg-config
    python3
    rustPlatform.bindgenHook
  ];
  # cmake is only for crates that call it; there is no top-level CMake project.
  dontUseCmakeConfigure = true;

  # Mirrors the apt list in native-build.yml.
  buildInputs = with pkgs; [
    dbus
    fontconfig
    freetype
    openssl
    xorg.libX11
    xorg.libxcb
    zstd
  ] ++ runtimeLibs;

  postInstall = ''
    mkdir -p $out/share/rexadb/oracle-bridge $out/share/applications $out/share/icons/hicolor/256x256/apps
    ln -s ${java_bridge}/share/rexadb/bridge.jar $out/share/rexadb/bridge.jar
    ln -s ${java_bridge}/share/rexadb/jre $out/share/rexadb/jre
    ln -s ${oracle_bridge}/bin/rexadb-oracle-bridge $out/share/rexadb/oracle-bridge/rexadb-oracle-bridge
    cp native/packaging/icons/128x128@2x.png $out/share/icons/hicolor/256x256/apps/rexadb.png
    cat > $out/share/applications/rexadb.desktop <<DESK
    [Desktop Entry]
    Type=Application
    Name=RexaDB
    Exec=rexadb %u
    Icon=rexadb
    Categories=Development;Database;
    DESK
    wrapProgram $out/bin/rexadb \
      --set RESOURCEDIR $out/share/rexadb \
      --set REXADB_INSTALL_KIND nix \
      --set-default REXADB_DUCKDB_CLI ${lib.getExe pkgs.duckdb} \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath runtimeLibs}
  '';

  meta = {
    description = "RexaDB — modern desktop database studio";
    homepage = "https://www.rexadb.app";
    license = lib.licenses.gpl3Plus;
    platforms = lib.platforms.linux;
    mainProgram = "rexadb";
  };
}
