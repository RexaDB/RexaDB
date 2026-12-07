//! Port of the download / install half of hooks/use-app-update.ts (the Tauri
//! updater plugin's `update.download()` + `update.install()` + `relaunch()`).
//!
//! Native builds are published by `.github/workflows/native-build.yml` as
//! `latest-native.json` (with `native-*` platform keys) on a rolling
//! `native-latest` release. The artifact formats are the same ones the Tauri
//! build uses:
//! - `native-darwin-aarch64` / `native-darwin-x86_64`: `RexaDB.app.tar.gz` —
//!   the running `.app` bundle is swapped in place.
//! - `native-linux-x86_64`: an AppImage — replaces the file at `$APPIMAGE`.
//! - `native-windows-x86_64`: the NSIS setup — run passively (`/P /R`), then exit.
//!   Only the installed copy (`%LOCALAPPDATA%\RexaDB`) self-updates; a portable
//!   zip gets a clear error instead of silently installing a second copy.
//!
//! Every artifact must carry a minisign signature that verifies against the
//! updater public key from `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`);
//! unsigned or tampered downloads are rejected before anything is touched.

use anyhow::{anyhow, bail, Context as _, Result};
use gpui::App;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Manifest requests must answer quickly; the asset download itself keeps the
/// long client timeout.
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);

/// `plugins.updater.pubkey` (base64 of the minisign public key file).
pub fn updater_pubkey() -> String {
    let conf: serde_json::Value = serde_json::from_str(include_str!("../../../../src-tauri/tauri.conf.json")).unwrap_or_default();
    conf.pointer("/plugins/updater/pubkey").and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

/// The native build's platform key in the native manifest: `native-{os}-{arch}`.
/// Deliberately NOT Tauri's `{os}-{arch}`: the shared feed also lists the Tauri
/// app's artifacts, which must never be installed over the native app.
pub fn platform_key() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "native-darwin-aarch64",
        ("macos", _) => "native-darwin-x86_64",
        ("windows", "aarch64") => "native-windows-aarch64",
        ("windows", _) => "native-windows-x86_64",
        ("linux", "aarch64") => "native-linux-aarch64",
        _ => "native-linux-x86_64",
    }
}

#[derive(serde::Deserialize, Clone, Debug)]
pub struct PlatformAsset {
    pub url: String,
    pub signature: String,
}

/// The parts of the native manifest the installer needs.
#[derive(serde::Deserialize, Clone, Debug)]
pub struct FullManifest {
    pub version: String,
    #[serde(default)]
    pub platforms: std::collections::HashMap<String, PlatformAsset>,
}

fn b64_text(s: &str) -> Result<String> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD.decode(s.trim()).context("invalid base64")?;
    String::from_utf8(raw).context("invalid utf-8")
}

/// Verify `data` against a Tauri-style signature (base64 of the minisign `.sig` file).
pub fn verify_signature(data: &[u8], signature_b64: &str, pubkey_b64: &str) -> Result<()> {
    let pk = minisign_verify::PublicKey::decode(&b64_text(pubkey_b64).context("updater public key")?)
        .map_err(|e| anyhow!("Invalid updater public key: {e}"))?;
    let sig = minisign_verify::Signature::decode(&b64_text(signature_b64).context("update signature")?)
        .map_err(|e| anyhow!("Invalid update signature: {e}"))?;
    pk.verify(data, &sig, false).map_err(|_| anyhow!("The update's signature does not match. The download was rejected."))
}

/// What a finished download staged, applied by `relaunch`.
#[derive(Clone, Debug)]
pub enum Staged {
    /// macOS: the new bundle is already in place.
    MacBundle(PathBuf),
    /// Linux: the AppImage was replaced.
    AppImage(PathBuf),
    /// Windows: run this installer, then exit.
    WindowsInstaller(PathBuf),
}

fn staged() -> &'static Mutex<Option<Staged>> {
    static S: std::sync::OnceLock<Mutex<Option<Staged>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// The `.app` bundle containing the running executable.
fn current_bundle() -> Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("Updates can only be installed into a packaged RexaDB.app."))
}

fn install_mac(archive: &[u8]) -> Result<Staged> {
    let bundle = current_bundle()?;
    let parent = bundle.parent().ok_or_else(|| anyhow!("bundle has no parent directory"))?;
    // Extract next to the bundle so the final swap is a same-volume rename.
    let work = parent.join(format!(".rexadb-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).with_context(|| format!("Cannot write to {} (is the app on a read-only volume?)", parent.display()))?;
    let result = (|| -> Result<Staged> {
        tar::Archive::new(flate2::read::GzDecoder::new(archive)).unpack(&work).context("extracting the update")?;
        let new_app = std::fs::read_dir(&work)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or_else(|| anyhow!("The update archive contains no .app bundle."))?;
        let old = work.join("previous.app");
        std::fs::rename(&bundle, &old).context("moving the current app aside")?;
        if let Err(e) = std::fs::rename(&new_app, &bundle) {
            // Put the running app back before reporting.
            let _ = std::fs::rename(&old, &bundle);
            return Err(e).context("moving the new app into place");
        }
        Ok(Staged::MacBundle(bundle.clone()))
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn install_appimage(data: &[u8]) -> Result<Staged> {
    let target = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("Updates can only be installed into the AppImage build."))?;
    let tmp = target.with_extension("update-tmp");
    std::fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, &target).context("replacing the AppImage")?;
    Ok(Staged::AppImage(target))
}

fn install_windows(data: &[u8], url: &str) -> Result<Staged> {
    let name = url.rsplit('/').next().filter(|n| n.ends_with(".exe")).unwrap_or("RexaDB-setup.exe");
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, data).with_context(|| format!("writing {}", path.display()))?;
    Ok(Staged::WindowsInstaller(path))
}

/// The installer always targets `%LOCALAPPDATA%\RexaDB`. A portable zip can live
/// anywhere (possibly read-only), and installing a second copy elsewhere would
/// leave the running one stale, so refuse to self-update it.
#[cfg(windows)]
fn ensure_installed_copy() -> Result<()> {
    let exe = std::env::current_exe().context("locating the running executable")?;
    let dir = exe.parent().context("locating the running executable")?;
    let expected = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("RexaDB"));
    let installed = expected.as_deref().is_some_and(|p| same_dir(dir, p));
    if !installed {
        bail!(
            "This portable copy cannot update itself. Install RexaDB with the setup .exe to enable \
             automatic updates."
        );
    }
    Ok(())
}

#[cfg(windows)]
fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy()),
    }
}

#[cfg(not(windows))]
fn ensure_installed_copy() -> Result<()> {
    Ok(())
}

/// Download + verify + stage. `progress` receives 0..=100 (or u32::MAX when the size is unknown).
async fn fetch_asset(client: &reqwest::Client) -> Result<PlatformAsset> {
    let mut last_err: Option<anyhow::Error> = None;
    for endpoint in [crate::update::NATIVE_UPDATE_ENDPOINT, crate::update::UPDATE_ENDPOINT] {
        let fetched = tokio::time::timeout(MANIFEST_TIMEOUT, async {
            let resp = client.get(endpoint).send().await?.error_for_status()?;
            Ok::<_, reqwest::Error>(resp.json::<FullManifest>().await?)
        })
        .await;
        match fetched {
            Ok(Ok(manifest)) => {
                if let Some(asset) = manifest.platforms.get(platform_key()).cloned() {
                    return Ok(asset);
                }
                last_err = Some(anyhow!("No update is published for this platform ({}).", platform_key()));
            }
            Ok(Err(e)) => last_err = Some(e.into()),
            Err(_) => last_err = Some(anyhow!("Update check timed out")),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("No update is published for this platform ({}).", platform_key())))
}

pub async fn download_and_install(progress: Arc<AtomicU32>) -> Result<()> {
    // Fail before downloading anything if this copy cannot self-update.
    ensure_installed_copy()?;
    let client = reqwest::Client::builder().user_agent("RexaDB").timeout(Duration::from_secs(15 * 60)).build()?;
    let asset = fetch_asset(&client).await?;
    let mut resp = client.get(&asset.url).send().await?.error_for_status()?;
    let total = resp.content_length().unwrap_or(0);
    let mut data = Vec::with_capacity(total as usize);
    progress.store(if total > 0 { 0 } else { u32::MAX }, Ordering::Relaxed);
    while let Some(chunk) = resp.chunk().await? {
        data.extend_from_slice(&chunk);
        if total > 0 {
            progress.store(((data.len() as u64 * 100) / total).min(100) as u32, Ordering::Relaxed);
        }
    }
    verify_signature(&data, &asset.signature, &updater_pubkey())?;
    let url = asset.url.clone();
    let staged_now = tokio::task::spawn_blocking(move || match std::env::consts::OS {
        "macos" => install_mac(&data),
        "windows" => install_windows(&data, &url),
        "linux" => install_appimage(&data),
        os => bail!("Updates are not supported on {os}."),
    })
    .await??;
    *staged().lock().unwrap() = Some(staged_now);
    Ok(())
}

/// `relaunch()`: start the updated app, then quit this one.
pub fn relaunch(cx: &mut App) -> Result<()> {
    let s = staged().lock().unwrap().clone();
    match s {
        Some(Staged::MacBundle(bundle)) => {
            // `open -n` after we exit, so LaunchServices starts the new bundle.
            std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("sleep 1; /usr/bin/open -n \"$0\"")
                .arg(&bundle)
                .spawn()?;
        }
        Some(Staged::AppImage(path)) => {
            std::process::Command::new(&path).spawn()?;
        }
        Some(Staged::WindowsInstaller(path)) => {
            // Passive NSIS install that relaunches the app when done (Tauri's InstallMode::Passive).
            std::process::Command::new(&path).args(["/P", "/R"]).spawn()?;
        }
        None => bail!("No downloaded update to install."),
    }
    cx.quit();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pubkey_decodes() {
        let pk = b64_text(&updater_pubkey()).unwrap();
        assert!(minisign_verify::PublicKey::decode(&pk).is_ok());
    }

    #[test]
    fn rejects_bad_signature() {
        use base64::Engine;
        // A syntactically valid minisign signature that doesn't match the data.
        let sig = "untrusted comment: signature from tauri secret key\nRUT5buAWJ36Z6vN5o1W4C9Z0lqvW7tG1cH9r4Sxk3oHn0dO5o0w7pZ1JmT7S7bQy0ZqK3R2p0e2Tq4Qm5wJ9b9n1Qe5Wm1yYfA8=\ntrusted comment: timestamp:0\tfile:x\nAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\n";
        let b64 = base64::engine::general_purpose::STANDARD.encode(sig);
        assert!(verify_signature(b"hello", &b64, &updater_pubkey()).is_err());
    }

    #[test]
    fn platform() {
        assert!(platform_key().starts_with("native-"));
    }
}
