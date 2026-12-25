//! Neon branch resources for `neon-cli://` (Neon account) connections: port of
//! lib/neon-oauth/api.ts (`listFunctions`, `listBuckets`, `createBucket`),
//! lib/transfer/neon-storage.ts (`listNeonObjects`, through the `neon` CLI),
//! lib/studio/neon-management.ts and lib/studio/neon-bucket-validation.ts.
//!
//! As in the original since "use Neon data in shared Studio resource views",
//! these feed the shared Storage (files / bucket) and Edge Functions views
//! instead of a separate Neon screen: `storage.rs` and `edge.rs` branch on
//! [`pointer`]. components/studio/neon/* (NeonResourcesView / Panel / Row /
//! CreateBucketDialog) are no longer mounted by the original app, so they have
//! no native counterpart beyond this data layer.
//!
//! The OAuth token is read from the saved Neon account exactly like
//! `rexa_drivers::neon_oauth` does (that helper is private to the driver crate).

use anyhow::{bail, Context, Result};
use rexa_core::Session;
use rexa_drivers::neon_oauth::{parse_pointer, NeonPointer};
use serde::Deserialize;
use serde_json::Value;

const ACCOUNTS_KEY: &str = "rexadb-neon-cli-profiles";
const NEON_API: &str = "https://console.neon.tech/api/v2";

/// `getNeonManagementPointer` for `isNeonManagementConnection(type, cs)`.
pub fn pointer(session: &Session) -> Option<NeonPointer> {
    if !session.connection.kind.eq_ignore_ascii_case("neon") {
        return None;
    }
    parse_pointer(&session.connection.connection_string)
}

/// `NeonBucket`
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct NeonBucket {
    pub name: String,
    #[serde(default)]
    pub access_level: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// `NeonFunction`
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct NeonFunction {
    pub slug: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub invocation_url: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// `validateNeonBucketName`
pub fn validate_bucket_name(name: &str) -> Option<&'static str> {
    const MSG: &str = "Use 3–63 lowercase letters, numbers, dots, or hyphens; labels must not start or end with a hyphen.";
    let v = name.trim();
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-';
    let edge_ok = |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let re_ok = (3..=63).contains(&v.len()) && v.chars().all(allowed) && edge_ok(v.chars().next()) && edge_ok(v.chars().last());
    let bad_label = v.split('.').any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-'));
    let parts: Vec<&str> = v.split('.').collect();
    let ipv4 = parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()));
    (!re_ok || bad_label || ipv4).then_some(MSG)
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20")
}

fn branch_path(p: &NeonPointer, suffix: &str) -> String {
    format!("{NEON_API}/projects/{}/branches/{}/{suffix}", enc(&p.project_id), enc(&p.branch_id))
}

/// `neonFetch`
async fn neon_request(profile: &str, url: &str, body: Option<Value>) -> Result<String> {
    let token = profile_access_token(profile).await?;
    let client = reqwest::Client::new();
    let req = match &body {
        Some(_) => client.post(url),
        None => client.get(url),
    };
    let req = req.bearer_auth(&token).header("Accept", "application/json");
    let req = match body {
        Some(b) => req.header("Content-Type", "application/json").json(&b),
        None => req,
    };
    let res = req.send().await?;
    let status = res.status();
    let text = res.text().await?;
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text).ok().and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string)).unwrap_or_else(|| text.chars().take(300).collect());
        bail!("Neon API request failed ({status}): {detail}");
    }
    Ok(text)
}

/// `{ key?: T[] } | T[]`
fn list_of<T: for<'de> Deserialize<'de>>(text: &str, key: &str) -> Result<Vec<T>> {
    let v: Value = serde_json::from_str(text).context("Neon returned an invalid response")?;
    let arr = if v.is_array() { v } else { v.get(key).cloned().unwrap_or(Value::Array(vec![])) };
    Ok(serde_json::from_value(arr)?)
}

/// `listBuckets`
pub async fn list_buckets(p: &NeonPointer) -> Result<Vec<NeonBucket>> {
    list_of(&neon_request(&p.profile, &branch_path(p, "buckets"), None).await?, "buckets")
}

/// `listFunctions`
pub async fn list_functions(p: &NeonPointer) -> Result<Vec<NeonFunction>> {
    list_of(&neon_request(&p.profile, &branch_path(p, "functions"), None).await?, "functions")
}

/// `createBucket`
pub async fn create_bucket(p: &NeonPointer, name: &str, public_read: bool) -> Result<()> {
    if !is_api_bucket_name(name) {
        bail!("Bucket names must be 3–63 lowercase letters, numbers, dots, or hyphens.");
    }
    let body = serde_json::json!({ "name": name, "access_level": if public_read { "public_read" } else { "private" } });
    neon_request(&p.profile, &branch_path(p, "buckets"), Some(body)).await?;
    Ok(())
}

/// The same branch-scoped user creation request used by the Tauri app.
pub async fn create_auth_user(p: &NeonPointer, email: &str, name: &str) -> Result<()> {
    let body = if name.is_empty() {
        serde_json::json!({ "email": email })
    } else {
        serde_json::json!({ "email": email, "name": name })
    };
    neon_request(&p.profile, &branch_path(p, "auth/users"), Some(body)).await?;
    Ok(())
}

/// `/^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/`
fn is_api_bucket_name(name: &str) -> bool {
    let n = name.len();
    let edge = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    (3..=63).contains(&n) && name.chars().all(|c| edge(c) || c == '.' || c == '-') && name.chars().next().is_some_and(edge) && name.chars().last().is_some_and(edge)
}

/// Executable names the `neon` CLI ships under on this platform.
fn neon_cli_names_for(windows: bool) -> &'static [&'static str] {
    if windows {
        &[
            "neon.exe", "neon.cmd", "neon.bat", "neonctl.exe", "neonctl.cmd", "neonctl.bat",
        ]
    } else {
        &["neon", "neonctl"]
    }
}

fn neon_cli_names() -> &'static [&'static str] {
    neon_cli_names_for(cfg!(windows))
}

fn locate_in_dirs(dirs: &[std::path::PathBuf]) -> Option<String> {
    neon_cli_names().iter().find_map(|name| {
        dirs.iter()
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
            .map(|path| path.to_string_lossy().into_owned())
    })
}

/// `locateNeonCliBinary`: search `PATH` (semicolon-separated on Windows via
/// `split_paths`) plus the usual Homebrew/system locations, accepting the
/// platform's executable names (`.exe`/`.cmd`/`.bat` on Windows).
fn locate_neon_cli() -> Option<String> {
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    locate_in_dirs(&dirs)
}

/// `listBucketObjects` → `listNeonObjects`: `neon buckets object list <bucket> --recursive`.
pub async fn list_objects(p: &NeonPointer, bucket: &str) -> Result<Vec<String>> {
    if !is_api_bucket_name(bucket) {
        bail!("Invalid Neon storage request.");
    }
    let bin = locate_neon_cli().context("neon CLI not installed")?;
    let args: Vec<String> = ["buckets", "object", "list", bucket, "--recursive", "--profile", &p.profile, "--project-id", &p.project_id, "--branch", &p.branch_id, "-o", "json"].iter().map(|s| s.to_string()).collect();
    let out = tokio::task::spawn_blocking(move || rexa_store::process::command(bin).args(&args).env("CI", "true").stdin(std::process::Stdio::null()).output()).await??;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let last = stderr.trim().lines().last().unwrap_or("").to_string();
        bail!("{}", if last.is_empty() { format!("exited with code {}", out.status.code().unwrap_or(-1)) } else { last });
    }
    Ok(object_keys(&String::from_utf8_lossy(&out.stdout)))
}

/// `asJsonArray(stdout).map(key|Key|name|path).replace(/^\//, "")`
fn object_keys(stdout: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(stdout) else { return vec![] };
    let arr = v.as_array().cloned().or_else(|| ["data", "buckets", "objects", "Contents"].iter().find_map(|k| v.get(*k).and_then(Value::as_array).cloned())).unwrap_or_default();
    arr.iter()
        .map(|o| o.as_str().map(str::to_string).unwrap_or_else(|| ["key", "Key", "name", "path"].iter().find_map(|k| o.get(*k).and_then(Value::as_str)).unwrap_or("").to_string()))
        .map(|k| k.strip_prefix('/').unwrap_or(&k).to_string())
        .filter(|k| !k.is_empty())
        .collect()
}

// ---- token (mirrors rexa_drivers::neon_oauth::profile_access_token) --------------------

async fn profile_access_token(profile: &str) -> Result<String> {
    let store = rexa_store::Store::open()?;
    let raw = store.setting(ACCOUNTS_KEY)?.ok_or_else(|| anyhow::anyhow!("Neon account was removed. Reconnect it in Connections."))?;
    let mut accounts: Vec<Value> = serde_json::from_str(&raw).context("Saved Neon account list is invalid")?;
    let account = accounts
        .iter_mut()
        .find(|a| a.get("profileName").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case(profile)))
        .ok_or_else(|| anyhow::anyhow!("Neon account '{profile}' was removed. Reconnect it in Connections."))?;
    let credential_ref = account.get("credentialRef").and_then(Value::as_str).map(str::to_string);
    let credential = match &credential_ref {
        Some(r) => rexa_store::read_account_token(r).context("Could not unlock Neon account credentials")?,
        None => account.get("accessToken").and_then(Value::as_str).ok_or_else(|| anyhow::anyhow!("Neon account credentials are missing"))?.to_string(),
    };
    let (token, refreshed) = access_token(&credential).await?;
    if let (Some(bundle), Some(old_ref)) = (refreshed, credential_ref) {
        let new_ref = rexa_store::store_account_token(&bundle)?;
        account.as_object_mut().context("Invalid Neon account entry")?.insert("credentialRef".into(), Value::String(new_ref));
        store.set_setting(ACCOUNTS_KEY, &Value::Array(accounts).to_string())?;
        let _ = rexa_store::delete_credential(&old_ref);
    }
    Ok(token)
}

async fn access_token(saved: &str) -> Result<(String, Option<String>)> {
    let Ok(mut c) = serde_json::from_str::<Value>(saved) else { return Ok((saved.to_string(), None)) };
    if c.get("type").and_then(Value::as_str) != Some("oauth") {
        return Ok((saved.to_string(), None));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as u64;
    let expires_at = c.get("expires_at").and_then(Value::as_u64).unwrap_or(0);
    let refreshed = expires_at <= now + 120_000;
    if refreshed {
        let refresh = c.get("refresh_token").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or_else(|| anyhow::anyhow!("Neon sign-in expired. Reconnect this account in Connections."))?.to_string();
        let discovery: Value = reqwest::Client::new().get("https://oauth2.neon.tech/.well-known/openid-configuration").send().await?.error_for_status()?.json().await?;
        let endpoint = discovery.get("token_endpoint").and_then(Value::as_str).filter(|u| u.starts_with("https://")).ok_or_else(|| anyhow::anyhow!("Neon OAuth did not provide a valid token endpoint"))?;
        let res = reqwest::Client::new()
            .post(endpoint)
            .form(&[("grant_type", "refresh_token"), ("refresh_token", refresh.as_str()), ("client_id", "neonctl")])
            .send()
            .await?;
        let status = res.status();
        let body = res.text().await?;
        if !status.is_success() {
            bail!("Neon sign-in expired ({status}). Reconnect this account in Connections.");
        }
        let next: Value = serde_json::from_str(&body).context("Neon returned an invalid token refresh response")?;
        let access = next.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or_else(|| anyhow::anyhow!("Neon token refresh did not return an access token"))?;
        c["access_token"] = Value::String(access.into());
        c["refresh_token"] = next.get("refresh_token").cloned().filter(Value::is_string).unwrap_or(Value::String(refresh));
        c["expires_at"] = Value::from(now + next.get("expires_in").and_then(Value::as_u64).unwrap_or(3600) * 1000);
        for k in ["id_token", "token_type", "scope"] {
            if let Some(v) = next.get(k) {
                c[k] = v.clone();
            }
        }
    }
    let access = c.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()).ok_or_else(|| anyhow::anyhow!("Neon credentials do not include an access token"))?.to_string();
    Ok((access, refreshed.then(|| c.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_names() {
        assert!(validate_bucket_name("my-bucket.v2").is_none());
        assert!(validate_bucket_name("ab").is_some());
        assert!(validate_bucket_name("Bad").is_some());
        assert!(validate_bucket_name("a.-b").is_some());
        assert!(validate_bucket_name("192.168.1.1").is_some());
    }

    #[test]
    fn responses() {
        let b: Vec<NeonBucket> = list_of(r#"{"buckets":[{"name":"a","access_level":"public_read"}]}"#, "buckets").unwrap();
        assert_eq!(b[0].access_level.as_deref(), Some("public_read"));
        let f: Vec<NeonFunction> = list_of(r#"[{"slug":"hello"}]"#, "functions").unwrap();
        assert_eq!(f[0].slug, "hello");
        assert_eq!(object_keys(r#"{"objects":[{"key":"/x/y.png"},"z"]}"#), vec!["x/y.png", "z"]);
    }

    #[test]
    fn finds_neon_cli_by_platform_name() {
        let dir = std::env::temp_dir().join(format!("rexa-neon-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(neon_cli_names()[0]);
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        assert_eq!(locate_in_dirs(&[dir.clone()]), Some(exe.to_string_lossy().into_owned()));
        std::fs::remove_dir_all(&dir).ok();

        let empty = std::env::temp_dir().join(format!("rexa-neon-missing-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(locate_in_dirs(&[empty.clone()]), None);
        std::fs::remove_dir_all(&empty).ok();
    }

    #[test]
    fn resolves_cli_names_per_platform() {
        assert_eq!(neon_cli_names_for(false), ["neon", "neonctl"].as_slice());
        assert_eq!(
            neon_cli_names_for(true),
            [
                "neon.exe", "neon.cmd", "neon.bat", "neonctl.exe", "neonctl.cmd", "neonctl.bat"
            ]
            .as_slice()
        );
    }
}
