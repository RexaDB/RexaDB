//! Puts the icon into the Windows executable. Without it the Start menu, the
//! taskbar and the installer's shortcuts show a blank one.

use std::path::PathBuf;

fn main() {
    let icon = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../packaging/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = icon.canonicalize().expect("native/packaging/icons/icon.ico is missing");
    // The resource compiler rejects the `\\?\` prefix canonicalize adds.
    let icon = icon.display().to_string().trim_start_matches(r"\\?\").replace('\\', "/");
    let path = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("rexadb.rc");
    // GPUI loads resource 1 as the window's own icon.
    std::fs::write(&path, format!("1 ICON \"{icon}\"\n")).unwrap();
    embed_resource::compile(&path, embed_resource::NONE).manifest_required().unwrap();
}
