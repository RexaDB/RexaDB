//! Port of hooks/use-app-update.ts + components/providers/app-update-context.tsx
//! (read-only part): ask the native update manifest for the latest release and
//! publish the result as the `rexa_core::update::UpdateState` global (read by
//! the connections-home update pill and Settings → Advanced).
//!
//! Native builds are published by `.github/workflows/native-build.yml` as
//! `latest-native.json` on GitHub’s latest versioned release. The shared
//! `latest.json` (which old Tauri installs poll to update into this app) is
//! used as a fallback, but a release without native entries is never treated
//! as an update (see `check_for_updates`).
//! Downloading / installing lives in `update_install.rs`.

use gpui::App;
use rexa_core::update::UpdateState;
use std::time::Duration;

/// The manifest old Tauri installs read; the fallback here.
pub const UPDATE_ENDPOINT: &str = "https://github.com/RexaDB/RexaDB/releases/latest/download/latest.json";
/// Native-only manifest (published by the GPUI/native release workflow). Checked
/// in addition to the shared manifest so native releases can ship without
/// overwriting the Tauri updater keys.
pub const NATIVE_UPDATE_ENDPOINT: &str = "https://github.com/RexaDB/RexaDB/releases/latest/download/latest-native.json";
/// The bound on every check (CHECK_TIMEOUT_MS). Two endpoints are tried (native
/// first, Tauri as a fallback), so keep the total above two attempt timeouts.
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// Per-endpoint budget: a hung native feed must not eat the fallback's time.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(8);
pub const DISMISSED_KEY: &str = "rexa-db-dismissed-update";

/// The app's version, from native/release.json.
pub fn app_version() -> String {
    let conf: serde_json::Value = serde_json::from_str(include_str!("../../../release.json")).unwrap_or_default();
    conf.get("version").and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

/// Semver-ish comparison of dotted numeric versions (pre-release suffixes ignored).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v').split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    };
    let (a, b) = (parse(latest), parse(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn dismissed_version() -> Option<String> {
    let raw = crate::persist::local_get(DISMISSED_KEY)?;
    match serde_json::from_str::<serde_json::Value>(&raw).ok()? {
        serde_json::Value::String(s) => Some(s),
        _ => None,
    }
}

/// isUpdateDismissed.
fn refresh_dismissed(state: &mut UpdateState) {
    state.dismissed = matches!((dismissed_version(), &state.latest_version), (Some(d), Some(l)) if &d == l);
}

pub fn state(cx: &App) -> UpdateState {
    cx.try_global::<UpdateState>().cloned().unwrap_or_default()
}

fn set_state(cx: &mut App, f: impl FnOnce(&mut UpdateState)) {
    let mut s = state(cx);
    f(&mut s);
    refresh_dismissed(&mut s);
    cx.set_global(s);
    cx.refresh_windows();
}

/// The provider's mount: version, then an automatic check unless the user
/// turned "Check for Updates Automatically" off.
pub fn init(cx: &mut App) {
    cx.set_global(rexa_core::update::UpdateActions { download: download_update, install: install_update });
    let version = app_version();
    // Set by the Nix package (nix/rexadb.nix): its store path is read-only.
    let nix = std::env::var("REXADB_INSTALL_KIND").is_ok_and(|v| v == "nix");
    set_state(cx, |s| {
        s.current_version = version;
        s.nix = nix;
    });
    if crate::persist::read_switch(crate::model::AUTO_UPDATE_CHECKS_STORAGE_KEY, true)
        && std::env::var("REXA_NO_UPDATE_CHECK").is_err()
    {
        check_for_updates(cx);
    }
}

#[derive(serde::Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: std::collections::HashMap<String, serde_json::Value>,
}

async fn fetch_one(client: &reqwest::Client, endpoint: &str) -> anyhow::Result<Manifest> {
    let resp = client.get(endpoint).send().await?.error_for_status()?;
    Ok(resp.json::<Manifest>().await?)
}

async fn fetch_manifest() -> anyhow::Result<Manifest> {
    let client = reqwest::Client::builder().timeout(CHECK_TIMEOUT).user_agent("RexaDB").build()?;
    let mut last_err: Option<anyhow::Error> = None;
    let mut fallback: Option<Manifest> = None;
    let platform = crate::update_install::platform_key();
    for endpoint in [NATIVE_UPDATE_ENDPOINT, UPDATE_ENDPOINT] {
        match tokio::time::timeout(ATTEMPT_TIMEOUT, fetch_one(&client, endpoint)).await {
            Ok(Ok(m)) => {
                if m.platforms.contains_key(platform) {
                    return Ok(m);
                }
                if fallback.is_none() {
                    fallback = Some(m);
                }
            }
            Ok(Err(e)) => last_err = Some(e),
            Err(_) => last_err = Some(anyhow::anyhow!("Update check timed out")),
        }
    }
    fallback.ok_or_else(|| last_err.unwrap_or_else(|| anyhow::anyhow!("Update check failed")))
}

/// checkForUpdates.
pub fn check_for_updates(cx: &mut App) {
    set_state(cx, |s| {
        s.checking = true;
        s.error = None;
    });
    let task = rexa_core::runtime::spawn(async move {
        tokio::time::timeout(CHECK_TIMEOUT, fetch_manifest())
            .await
            .map_err(|_| anyhow::anyhow!("Update check timed out"))?
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            set_state(cx, |s| {
                s.enabled = true;
                s.checking = false;
                match result {
                    Ok(m) => {
                        let latest = m.version.trim_start_matches('v').to_string();
                        // Only a release that ships a native artifact for this platform counts;
                        // Tauri-only releases in the shared feed are not updates for this app.
                        let has_native = m.platforms.contains_key(crate::update_install::platform_key());
                        s.update_available = has_native && is_newer(&latest, &s.current_version);
                        s.update_downloaded = false;
                        if s.update_available {
                            s.latest_version = Some(latest);
                            s.release_date = m.pub_date;
                        }
                    }
                    Err(e) => s.error = Some(e.to_string()),
                }
            })
        });
    })
    .detach();
}

/// `downloadUpdate`: download, verify and stage the update, with progress.
pub fn download_update(cx: &mut App) {
    let s = state(cx);
    if s.downloading || s.update_downloaded || !s.update_available {
        return;
    }
    if s.nix {
        rexa_ui::toast::info("Installed with Nix. Run `nix flake update` and rebuild, or `nix profile upgrade`.", cx);
        return;
    }
    set_state(cx, |s| {
        s.downloading = true;
        s.error = None;
        s.progress_percent = Some(0);
    });
    let progress = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let p2 = progress.clone();
    let done = std::sync::Arc::new(std::sync::Mutex::new(None::<Result<(), String>>));
    let d2 = done.clone();
    let _ = rexa_core::runtime::spawn(async move {
        let r = crate::update_install::download_and_install(p2).await.map_err(|e| format!("{e:#}"));
        *d2.lock().unwrap() = Some(r);
        anyhow::Ok(())
    });
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(Duration::from_millis(200)).await;
        let finished = done.lock().unwrap().take();
        let pct = progress.load(std::sync::atomic::Ordering::Relaxed);
        let stop = cx
            .update(|cx| match finished {
                None => {
                    set_state(cx, |s| s.progress_percent = (pct != u32::MAX).then_some(pct));
                    false
                }
                Some(Ok(())) => {
                    set_state(cx, |s| {
                        s.downloading = false;
                        s.update_downloaded = true;
                        s.progress_percent = Some(100);
                    });
                    true
                }
                Some(Err(e)) => {
                    rexa_ui::toast::error(e.clone(), cx);
                    set_state(cx, |s| {
                        s.downloading = false;
                        s.error = Some(e);
                    });
                    true
                }
            });
        if stop {
            break;
        }
    })
    .detach();
}

/// `handleInstall`: download first if needed, then relaunch into the new version.
pub fn install_update(cx: &mut App) {
    let s = state(cx);
    if !s.update_downloaded {
        download_update(cx);
        return;
    }
    if let Err(e) = crate::update_install::relaunch(cx) {
        let msg = format!("{e:#}");
        rexa_ui::toast::error(msg.clone(), cx);
        set_state(cx, |s| s.error = Some(msg));
    }
}

/// Dismiss the notice for the current latest version (useLocalStorage JSON string).
pub fn dismiss(cx: &mut App) {
    if let Some(v) = state(cx).latest_version {
        crate::persist::local_set(DISMISSED_KEY, &serde_json::Value::from(v).to_string()).ok();
    }
    set_state(cx, |_| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("1.3.36", "1.3.35"));
        assert!(is_newer("v2.0.0", "1.9.9"));
        assert!(!is_newer("1.3.35", "1.3.35"));
        assert!(!is_newer("1.3.4", "1.3.35"));
        assert!(!app_version().is_empty());
    }
}
