//! Resolves native `neon-cli://` connection pointers into short-lived DSNs.
//! OAuth refresh tokens stay in the OS keychain with the rest of the account.
//! Also exposes Neon Realtime management APIs used by the studio grid.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

const ACCOUNTS_KEY: &str = "rexadb-neon-cli-profiles";
const NEON_API: &str = "https://console.neon.tech/api/v2";
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Parsed `neon-cli://profile/project/branch/db?role=` pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeonPointer {
    pub profile: String,
    pub project_id: String,
    pub branch_id: String,
    pub database: String,
    pub role: String,
}

/// `NeonRealtimeState` from `lib/neon-oauth/api.ts`.
#[derive(Debug, Clone, Deserialize)]
pub struct NeonRealtimeState {
    pub enabled: bool,
    pub pending: bool,
    #[serde(default)]
    pub invocation_url: Option<String>,
    #[serde(default)]
    pub allowed_origins: Option<Vec<String>>,
}

pub fn is_pointer(connection_string: &str) -> bool {
    connection_string
        .trim()
        .to_ascii_lowercase()
        .starts_with("neon-cli://")
}

/// `parseNeonCliConnectionString`.
pub fn parse_pointer(connection_string: &str) -> Option<NeonPointer> {
    let parsed = Url::parse(connection_string.trim()).ok()?;
    if parsed.scheme() != "neon-cli" {
        return None;
    }
    let mut parts = Vec::new();
    if !parsed.host_str().unwrap_or_default().is_empty() {
        parts.push(percent_decode(parsed.host_str().unwrap_or_default()));
    }
    parts.extend(
        parsed
            .path_segments()
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .map(percent_decode),
    );
    if parts.len() != 4 {
        return None;
    }
    let role = parsed
        .query_pairs()
        .find(|(key, _)| key == "role")
        .map(|(_, value)| value.into_owned())
        .filter(|role| !role.is_empty())?;
    Some(NeonPointer {
        profile: parts[0].clone(),
        project_id: parts[1].clone(),
        branch_id: parts[2].clone(),
        database: parts[3].clone(),
        role,
    })
}

pub async fn resolve_pointer(pointer: &str) -> Result<String> {
    let pointer = parse_pointer(pointer).ok_or_else(|| {
        anyhow::anyhow!(
            "Invalid Neon connection pointer. Reopen Connections and connect to the Neon project again."
        )
    })?;
    let token = profile_access_token(&pointer.profile).await?;

    let endpoint = connection_uri_url(&pointer)?;
    let response = reqwest::Client::new()
        .get(endpoint)
        .timeout(REQUEST_TIMEOUT)
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        bail!(
            "Neon could not resolve this database connection ({status}): {}",
            body.chars().take(300).collect::<String>()
        );
    }
    let result: Value =
        serde_json::from_str(&body).context("Neon returned an invalid connection response")?;
    let dsn = result
        .get("uri")
        .or_else(|| result.get("connection_uri"))
        .and_then(Value::as_str)
        .filter(|uri| uri.starts_with("postgres://") || uri.starts_with("postgresql://"))
        .ok_or_else(|| {
            anyhow::anyhow!("Neon API did not return a valid PostgreSQL connection URI")
        })?;
    Ok(dsn.to_string())
}

fn connection_uri_url(pointer: &NeonPointer) -> Result<Url> {
    let mut endpoint = Url::parse(&format!("{NEON_API}/"))?;
    endpoint
        .path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid Neon API endpoint"))?
        .pop_if_empty()
        .push("projects")
        .push(&pointer.project_id)
        .push("connection_uri");
    endpoint
        .query_pairs_mut()
        .append_pair("database_name", &pointer.database)
        .append_pair("role_name", &pointer.role)
        .append_pair("branch_id", &pointer.branch_id)
        .append_pair("pooled", "true");
    Ok(endpoint)
}

fn realtime_path(project_id: &str, branch_id: &str, suffix: &str) -> String {
    format!(
        "{NEON_API}/projects/{}/branches/{}/realtime{suffix}",
        urlencoding(project_id),
        urlencoding(branch_id),
    )
}

/// `getRealtimeState`.
pub async fn get_realtime_state(
    profile: &str,
    project_id: &str,
    branch_id: &str,
) -> Result<NeonRealtimeState> {
    let text = neon_request(profile, &realtime_path(project_id, branch_id, ""), "GET", None).await?;
    serde_json::from_str(&text).context("Invalid Neon Realtime state response")
}

/// Enabling permanently sets wal_level=logical for the whole project.
pub async fn enable_realtime(
    profile: &str,
    project_id: &str,
    branch_id: &str,
    allowed_origins: Option<&[String]>,
) -> Result<()> {
    let body = match allowed_origins {
        Some(origins) if !origins.is_empty() => {
            Some(serde_json::json!({ "allowed_origins": origins }))
        }
        _ => Some(serde_json::json!({})),
    };
    neon_request(profile, &realtime_path(project_id, branch_id, ""), "POST", body).await?;
    Ok(())
}

pub async fn disable_realtime(profile: &str, project_id: &str, branch_id: &str) -> Result<()> {
    neon_request(profile, &realtime_path(project_id, branch_id, ""), "DELETE", None).await?;
    Ok(())
}

pub async fn rotate_realtime_secret(profile: &str, project_id: &str, branch_id: &str) -> Result<()> {
    neon_request(
        profile,
        &realtime_path(project_id, branch_id, "/rotate_secret"),
        "POST",
        None,
    )
    .await?;
    Ok(())
}

/// Server-only Realtime secret used to seal live queries. 404 while disabled.
pub async fn get_realtime_secret(profile: &str, project_id: &str, branch_id: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct SecretBody {
        secret: String,
    }
    let text = neon_request(
        profile,
        &realtime_path(project_id, branch_id, "/secret"),
        "GET",
        None,
    )
    .await?;
    let body: SecretBody =
        serde_json::from_str(&text).context("Invalid Neon Realtime secret response")?;
    Ok(body.secret)
}

async fn neon_request(
    profile: &str,
    path: &str,
    method: &str,
    body: Option<Value>,
) -> Result<String> {
    let token = profile_access_token(profile).await?;
    let client = reqwest::Client::new();
    let request = match method {
        "GET" => client.get(path),
        "POST" => client.post(path),
        "DELETE" => client.delete(path),
        other => bail!("Unsupported Neon API method {other}"),
    };
    let request = request.timeout(REQUEST_TIMEOUT).bearer_auth(&token).header("Accept", "application/json");
    let request = if let Some(body) = body {
        request.header("Content-Type", "application/json").json(&body)
    } else {
        request
    };
    let response = request.send().await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        bail!(
            "Neon API {method} {path} failed ({status}): {}",
            text.chars().take(300).collect::<String>()
        );
    }
    Ok(text)
}

/// Guards every read-modify-write of the saved Neon account list
/// (`rexadb-neon-cli-profiles`): token refreshes here and the Connections
/// account page's add/remove (`rexa-connections::accounts::save_accounts`).
/// Writers must re-read the list while holding it, never save a list they
/// loaded earlier.
pub fn accounts_write_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Serializes OAuth refreshes, so two connections for expired accounts opened
/// at once can't both spend the same refresh token or overwrite each other's
/// saved credentials. The second caller re-reads the list after the first one
/// saved, sees a fresh token and skips the refresh.
fn refresh_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(Default::default)
}

fn find_account<'a>(accounts: &'a mut [Value], profile: &str) -> Option<&'a mut Value> {
    accounts.iter_mut().find(|account| {
        account
            .get("profileName")
            .and_then(Value::as_str)
            .is_some_and(|saved| saved.eq_ignore_ascii_case(profile))
    })
}

/// Point `profile`'s account at `new_ref`, but only if it still holds the
/// credential that was refreshed (`old_ref`, or the plaintext `accessToken`
/// when it had no reference). Other accounts are left exactly as saved.
fn replace_account_credential(accounts: &mut [Value], profile: &str, old_ref: Option<&str>, new_ref: &str) -> bool {
    let Some(object) = find_account(accounts, profile).and_then(Value::as_object_mut) else {
        return false;
    };
    let current = object.get("credentialRef").and_then(Value::as_str);
    if current != old_ref {
        return false;
    }
    object.remove("accessToken");
    object.insert("credentialRef".into(), Value::String(new_ref.to_string()));
    true
}

fn load_saved_accounts(store: &rexa_store::Store) -> Result<Vec<Value>> {
    let raw = store
        .setting(ACCOUNTS_KEY)?
        .ok_or_else(|| anyhow::anyhow!("Neon account was removed. Reconnect it in Connections."))?;
    serde_json::from_str(&raw).context("Saved Neon account list is invalid")
}

/// Access token for a saved Neon account (by `profileName`), refreshing and
/// saving its OAuth credentials when they are about to expire. Always reads
/// the latest saved credentials.
pub async fn profile_access_token(profile: &str) -> Result<String> {
    let _refresh = refresh_lock().lock().await;
    let store = rexa_store::Store::open()?;
    let mut accounts = load_saved_accounts(&store)?;
    let account = find_account(&mut accounts, profile).ok_or_else(|| {
        anyhow::anyhow!("Neon account '{profile}' was removed. Reconnect it in Connections.")
    })?;
    let credential_ref = account
        .get("credentialRef")
        .and_then(Value::as_str)
        .map(str::to_string);
    let credential = if let Some(reference) = &credential_ref {
        rexa_store::read_account_token(reference)
            .context("Could not unlock Neon account credentials")?
    } else {
        account
            .get("accessToken")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Neon account credentials are missing"))?
            .to_string()
    };
    let (token, refreshed_bundle) = access_token(&credential).await?;
    if let Some(bundle) = refreshed_bundle {
        let new_ref = rexa_store::store_account_token(&bundle)?;
        let saved = {
            let _write = accounts_write_lock();
            // Update only this account against the latest saved list.
            let mut latest = load_saved_accounts(&store)?;
            if replace_account_credential(&mut latest, profile, credential_ref.as_deref(), &new_ref) {
                store.set_setting(ACCOUNTS_KEY, &Value::Array(latest).to_string())?;
                true
            } else {
                false
            }
        };
        if saved {
            if let Some(old_ref) = &credential_ref {
                let _ = rexa_store::delete_credential(old_ref);
            }
        } else {
            // The account was removed or re-saved meanwhile: keep what is saved.
            let _ = rexa_store::delete_credential(&new_ref);
        }
    }
    Ok(token)
}

fn urlencoding(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

async fn access_token(saved: &str) -> Result<(String, Option<String>)> {
    let Ok(mut credentials) = serde_json::from_str::<Value>(saved) else {
        return Ok((saved.to_string(), None));
    };
    if credentials.get("type").and_then(Value::as_str) != Some("oauth") {
        return Ok((saved.to_string(), None));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as u64;
    let expires_at = credentials
        .get("expires_at")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let refreshed = if expires_at <= now + 120_000 {
        let refresh = credentials
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("Neon sign-in expired. Reconnect this account in Connections.")
            })?
            .to_string();
        let discovery: Value = reqwest::Client::new()
            .get("https://oauth2.neon.tech/.well-known/openid-configuration")
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let endpoint = discovery
            .get("token_endpoint")
            .and_then(Value::as_str)
            .filter(|url| url.starts_with("https://"))
            .ok_or_else(|| anyhow::anyhow!("Neon OAuth did not provide a valid token endpoint"))?;
        let response = reqwest::Client::new()
            .post(endpoint)
            .timeout(REQUEST_TIMEOUT)
            .header("content-type", "application/x-www-form-urlencoded")
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh.as_str()),
                ("client_id", "neonctl"),
            ])
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            bail!("Neon sign-in expired ({status}). Reconnect this account in Connections.");
        }
        let next: Value = serde_json::from_str(&body)
            .context("Neon returned an invalid token refresh response")?;
        let access = next
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Neon token refresh did not return an access token"))?
            .to_string();
        let expires_in = next
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(3600);
        credentials["access_token"] = Value::String(access);
        credentials["refresh_token"] = next
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(|value| Value::String(value.into()))
            .unwrap_or(Value::String(refresh));
        credentials["expires_at"] = Value::from(now + expires_in * 1000);
        for key in ["id_token", "token_type", "scope"] {
            if let Some(value) = next.get(key) {
                credentials[key] = value.clone();
            }
        }
        true
    } else {
        false
    };
    let access = credentials
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Neon credentials do not include an access token"))?
        .to_string();
    Ok((access, refreshed.then(|| credentials.to_string())))
}

fn percent_decode(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn connection_uri_uses_the_neon_route_and_encodes_query_values() {
        let pointer = parse_pointer("neon-cli://profile/project-id/br-id/db%20name?role=read%2Bwrite").unwrap();
        let endpoint = connection_uri_url(&pointer).unwrap();
        assert_eq!(
            endpoint.as_str(),
            "https://console.neon.tech/api/v2/projects/project-id/connection_uri?database_name=db+name&role_name=read%2Bwrite&branch_id=br-id&pooled=true"
        );
    }

    #[test]
    fn replaces_only_the_matching_account() {
        let mut accounts = vec![
            json!({"profileName": "a", "credentialRef": "ref-a1"}),
            json!({"profileName": "b", "credentialRef": "ref-b2"}),
        ];
        assert!(replace_account_credential(&mut accounts, "A", Some("ref-a1"), "ref-a2"));
        assert_eq!(accounts[0]["credentialRef"], "ref-a2");
        assert_eq!(accounts[1]["credentialRef"], "ref-b2");
    }

    #[test]
    fn keeps_newer_saved_credentials() {
        // Another refresh already replaced b's credential: don't restore the old one.
        let mut accounts = vec![json!({"profileName": "b", "credentialRef": "ref-b2"})];
        assert!(!replace_account_credential(&mut accounts, "b", Some("ref-b1"), "ref-b3"));
        assert_eq!(accounts[0]["credentialRef"], "ref-b2");
        // Removed account: nothing to update.
        assert!(!replace_account_credential(&mut accounts, "gone", Some("x"), "y"));
    }

    #[test]
    fn migrates_plaintext_token_to_reference() {
        let mut accounts = vec![json!({"profileName": "p", "accessToken": "{}"})];
        assert!(replace_account_credential(&mut accounts, "p", None, "ref-new"));
        assert_eq!(accounts[0], json!({"profileName": "p", "credentialRef": "ref-new"}));
    }
}
