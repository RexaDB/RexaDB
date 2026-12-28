#!/usr/bin/env bash
# tools/bundle-linux.sh [--no-duckdb] — package the native app as an AppImage (+ updater .sig).
# Output in native/dist/linux/: RexaDB_<ver>_x86_64.AppImage[.sig], latest-linux-x86_64.json.
# Needs appimagetool on PATH (downloaded automatically when missing). Nothing is uploaded.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); native=$(dirname "$here"); repo=$(dirname "$native")
features="--features duckdb"; [ "${1:-}" = "--no-duckdb" ] && features=""
version=$(python3 -c "import json; print(json.load(open('$native/release.json'))['version'])")
arch=$(uname -m)
target=${CARGO_TARGET_DIR:-$native/target}
cargo build --release -p rexa-app --manifest-path "$native/Cargo.toml" $features

out=$native/dist/linux; app=$out/RexaDB.AppDir
rm -rf "$out"; mkdir -p "$app/usr/bin" "$app/usr/lib/RexaDB"
cp "$target/release/rexadb" "$app/usr/bin/rexadb"
# Resources are looked up in ../lib/RexaDB next to the binary (rexa-drivers bridge::resource_dirs).
[ -f "$repo/resources/java-bridge/dist/bridge.jar" ] && cp "$repo/resources/java-bridge/dist/bridge.jar" "$app/usr/lib/RexaDB/"
[ -d "$repo/resources/java-bridge/dist/jre" ] && cp -a "$repo/resources/java-bridge/dist/jre" "$app/usr/lib/RexaDB/jre"
[ -d "$repo/resources/oracle-bridge" ] && cp -a "$repo/resources/oracle-bridge" "$app/usr/lib/RexaDB/oracle-bridge"
cp "$native/packaging/icons/128x128@2x.png" "$app/rexadb.png"
cat > "$app/rexadb.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=RexaDB
Exec=rexadb
Icon=rexadb
Categories=Development;Database;
DESK
cat > "$app/AppRun" <<'RUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
exec "$here/usr/bin/rexadb" "$@"
RUN
chmod +x "$app/AppRun"

tool=$(command -v appimagetool || true)
if [ -z "$tool" ]; then
  tool=$out/appimagetool
  curl -sSL "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-$arch.AppImage" -o "$tool"
  chmod +x "$tool"
fi
image=$out/RexaDB_${version}_${arch}.AppImage
ARCH=$arch "$tool" "$app" "$image"

signature=""
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]; then
  npx --yes @tauri-apps/cli@2 signer sign -p "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" "$image"
  signature=$(cat "$image.sig")
fi
cat > "$out/latest-linux-$arch.json" <<JSON
{
  "version": "$version",
  "platforms": {
    "native-linux-$arch": {
      "url": "https://github.com/RexaDB/RexaDB/releases/download/${RELEASE_TAG:-native-v$version}/$(basename "$image")",
      "signature": "$signature"
    }
  }
}
JSON
ls -lh "$out"
