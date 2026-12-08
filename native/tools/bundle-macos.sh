#!/bin/zsh
# tools/bundle-macos.sh — package the native app as RexaDB.app + DMG + updater artifacts.
#
#   tools/bundle-macos.sh [--arch aarch64|x86_64] [--no-duckdb] [--dev] [--notarize] [--no-sign]
#
# Output in native/dist/<arch>/:
#   RexaDB.app, RexaDB_<ver>_<arch>.dmg,
#   RexaDB_<ver>_<arch>.app.tar.gz (+ .sig when TAURI_SIGNING_PRIVATE_KEY[_PATH] is set),
#   latest-darwin-<arch>.json (the platform snippet for latest-native.json)
#
# Same formats as the Tauri release (scripts/release-macos.sh), so the native
# app is delivered through the same updater feed. Nothing is uploaded.
#
# Signing identity: $APPLE_SIGNING_IDENTITY, else bundle.macOS.signingIdentity from tauri.conf.json.
# Notarization (--notarize): $NOTARY_PROFILE (xcrun notarytool keychain profile),
#   or $APPLE_ID + $APPLE_PASSWORD + $APPLE_TEAM_ID.
# --dev reuses the debug build (fast smoke test of the packaging; never ship it).
set -euo pipefail
here=${0:A:h}; native=${here:h}; repo=${native:h}
conf=$repo/src-tauri/tauri.conf.json

arch=$(uname -m | sed 's/arm64/aarch64/'); duckdb=1; dev=0; notarize=0; sign=1
while (( $# )); do
  case $1 in
    --arch) arch=$2; shift ;;
    --no-duckdb) duckdb=0 ;;
    --dev) dev=1 ;;
    --notarize) notarize=1 ;;
    --no-sign) sign=0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

json() { /usr/bin/python3 -c "import json,sys; d=json.load(open('$conf')); print(eval(sys.argv[1]))" "$1"; }
version=$(json "d['version']")
identifier=$(json "d['identifier']")
identity=${APPLE_SIGNING_IDENTITY:-$(json "d['bundle']['macOS']['signingIdentity']")}
triple=$arch-apple-darwin
out=$native/dist/$arch
target=${CARGO_TARGET_DIR:-/Volumes/Flaxo/rexadb-native-target/target}
export CARGO_TARGET_DIR=$target

echo "==> RexaDB $version ($triple)"
features=(); (( duckdb )) && features=(--features duckdb)
# Host arch builds into the normal target dir (no second build tree); cross builds use --target.
host=$(uname -m | sed 's/arm64/aarch64/')
tgt=(); sub=""; [[ $arch != $host ]] && { tgt=(--target $triple); sub=$triple/; }
profile=(--release); pdir=release; (( dev )) && { profile=(); pdir=debug; }
cargo build $profile -p rexa-app --manifest-path $native/Cargo.toml $tgt $features
bin=$target/${sub}$pdir/rexadb

rm -rf $out; mkdir -p $out
app=$out/RexaDB.app
mkdir -p $app/Contents/{MacOS,Resources}
cp $bin $app/Contents/MacOS/rexadb
sed -e "s/@VERSION@/$version/g" -e "s/@IDENTIFIER@/$identifier/g" $native/packaging/macos/Info.plist > $app/Contents/Info.plist
cp $repo/src-tauri/icons/icon.icns $app/Contents/Resources/icon.icns
printf 'APPL????' > $app/Contents/PkgInfo

# The resources tauri.conf.json bundles (JDBC bridge + JRE, Oracle bridge), when built.
res=$app/Contents/Resources
[[ -f $repo/resources/java-bridge/dist/bridge.jar ]] && cp $repo/resources/java-bridge/dist/bridge.jar $res/
[[ -d $repo/resources/java-bridge/dist/jre ]] && cp -a $repo/resources/java-bridge/dist/jre $res/jre
[[ -d $repo/resources/oracle-bridge ]] && cp -a $repo/resources/oracle-bridge $res/oracle-bridge

# Apple occasionally fails to return a timestamp. Preserve secure timestamps
# and retry only timestamp service errors, leaving other signing failures visible.
sign_macos() {
  local attempt output
  for attempt in 1 2 3 4; do
    if output=$(codesign "$@" 2>&1); then
      [[ -z $output ]] || print -r -- "$output"
      return 0
    fi
    print -ru2 -- "$output"
    if (( attempt == 4 )) || [[ $output != *"A timestamp was expected but was not found"* &&
                              $output != *"The timestamp service is not available"* ]]; then
      return 1
    fi
    print -ru2 -- "Retrying Apple timestamp in $((attempt * 10)) seconds"
    sleep $((attempt * 10))
  done
}

if (( sign )); then
  echo "==> Signing with: $identity"
  ts=(--timestamp); (( dev )) && ts=(--timestamp=none)
  # Inner Mach-O files first (deepest first), then the bundle. The JRE needs JIT entitlements.
  find $res -type f -print0 | while IFS= read -r -d '' f; do
    if file -b "$f" | grep -q Mach-O; then
      ent=(); [[ $f == $res/jre/* ]] && ent=(--entitlements $native/packaging/macos/jre.entitlements)
      sign_macos --force --options runtime $ts $ent --sign "$identity" "$f"
    fi
  done
  sign_macos --force --options runtime $ts --sign "$identity" $app
  codesign --verify --strict --verbose=2 $app
fi

dmg=$out/RexaDB_${version}_${arch}.dmg
echo "==> DMG"
stage=$(mktemp -d); cp -a $app $stage/; ln -s /Applications $stage/Applications
hdiutil create -quiet -volname RexaDB -srcfolder $stage -ov -format UDZO $dmg
rm -rf $stage
(( sign )) && sign_macos --force $ts --sign "$identity" $dmg

if (( notarize )); then
  echo "==> Notarizing"
  # Same keychain items scripts/build-release-macos.sh saves ("RexaDB Apple ID").
  : ${APPLE_ID:=$(security find-generic-password -l "RexaDB Apple ID" -a APPLE_ID -w 2>/dev/null || true)}
  : ${APPLE_PASSWORD:=$(security find-generic-password -l "RexaDB Apple ID" -a APPLE_PASSWORD -w 2>/dev/null || true)}
  : ${APPLE_TEAM_ID:=B5UL5U45T7}
  if [[ -n ${NOTARY_PROFILE:-} ]]; then
    xcrun notarytool submit $dmg --keychain-profile $NOTARY_PROFILE --wait
  else
    xcrun notarytool submit $dmg --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
  fi
  xcrun stapler staple $app
  xcrun stapler staple $dmg
fi

# Updater artifact: the .app as tar.gz, minisign-signed with the Tauri updater key.
updater=$out/RexaDB_${version}_${arch}.app.tar.gz
tar -C $out -czf $updater RexaDB.app
signature=""
# Local key (scripts/release-macos.sh): ~/.tauri/rexadb-updater.key + TAURI_KEY_PASSWORD.
if [[ -z ${TAURI_SIGNING_PRIVATE_KEY:-}${TAURI_SIGNING_PRIVATE_KEY_PATH:-} && -f ~/.tauri/rexadb-updater.key && -n ${TAURI_KEY_PASSWORD:-} ]]; then
  export TAURI_SIGNING_PRIVATE_KEY_PATH=~/.tauri/rexadb-updater.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=$TAURI_KEY_PASSWORD
fi
if [[ -n ${TAURI_SIGNING_PRIVATE_KEY:-}${TAURI_SIGNING_PRIVATE_KEY_PATH:-} ]]; then
  echo "==> Signing updater bundle"
  $repo/node_modules/.bin/tauri signer sign -p "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" $updater
  signature=$(cat $updater.sig)
else
  echo "    (TAURI_SIGNING_PRIVATE_KEY not set: updater bundle left unsigned — the app will refuse it)"
fi
cat > $out/latest-darwin-$arch.json <<JSON
{
  "version": "$version",
  "platforms": {
    "native-darwin-$arch": {
      "url": "https://github.com/RexaDB/RexaDB/releases/download/${RELEASE_TAG:-native-v$version}/${updater:t}",
      "signature": "$signature"
    }
  }
}
JSON
echo "==> Done: $out"
ls -lh $out
