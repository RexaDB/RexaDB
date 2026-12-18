//! RexaDB account sign-in (email one-time code), the native port of
//! components/auth-page.tsx `signInWithOtp` / `verifyOtp` against the app
//! backend (Supabase Auth REST: `/auth/v1/otp`, `/auth/v1/verify`).
//!
//! The session is stored like the Tauri app did: `auth-storage.json` in the
//! app data dir, key `rexa-db-auth`, value = the session JSON as a string.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

/// Backend URL and *publishable* key (safe to ship; the web app bundles them
/// too). Override at build time with REXA_SUPABASE_URL / REXA_SUPABASE_KEY.
pub fn backend() -> (&'static str, &'static str) {
    (
        option_env!("REXA_SUPABASE_URL").unwrap_or("https://yjdsrmnpbhgfqrubvicz.supabase.co"),
        option_env!("REXA_SUPABASE_KEY").unwrap_or("sb_publishable_Bpqjkz8yQceSmfhDN6HEtA_RaXvjt6I"),
    )
}

const STORAGE_KEY: &str = "rexa-db-auth";

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("RexaDB").build()?)
}

/// GoTrue error bodies: `{msg}`, `{message}`, `{error_description}` or `{error}`.
fn error_message(status: reqwest::StatusCode, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = ["msg", "message", "error_description", "error"].iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(str::to_string);
    match (status.as_u16(), msg) {
        (429, _) => "Too many attempts. Wait a minute and try again.".into(),
        (_, Some(m)) if m.contains("Signups not allowed") || m.contains("not found") => "No account for this email. Use Sign Up to create one.".into(),
        (_, Some(m)) => m,
        (code, None) => format!("Sign-in failed (HTTP {code})."),
    }
}

async fn post(path: &str, body: Value) -> Result<Value> {
    let (url, key) = backend();
    let res = client()?
        .post(format!("{url}/auth/v1/{path}"))
        .header("apikey", key)
        .header("Authorization", format!("Bearer {key}"))
        .json(&body)
        .send()
        .await
        .context("Could not reach the RexaDB sign-in service. Check your internet connection.")?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!(error_message(status, &text));
    }
    Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text)? })
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn valid_email(email: &str) -> bool {
    let Some((user, domain)) = email.split_once('@') else { return false };
    !user.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !email.contains(char::is_whitespace)
}

pub fn valid_code(code: &str) -> bool {
    (4..=10).contains(&code.len()) && code.chars().all(|c| c.is_ascii_digit())
}

/// Email a sign-in code. `sign_up` creates the account (with `name`).
pub async fn request_code(email: &str, sign_up: bool, name: Option<&str>) -> Result<()> {
    let mut body = json!({ "email": normalize_email(email), "create_user": sign_up });
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        body["data"] = json!({ "name": n, "full_name": n });
    }
    post("otp", body).await.map(|_| ())
}

#[derive(Debug, Clone)]
pub struct CloudUser {
    pub id: String,
    pub email: Option<String>,
    pub name: Option<String>,
}

/// Exchange the emailed code for a session.
pub async fn verify_code(email: &str, code: &str, sign_up: bool) -> Result<(Value, CloudUser)> {
    let email = normalize_email(email);
    let mut session = post("verify", json!({ "email": email, "token": code.trim(), "type": if sign_up { "signup" } else { "email" } })).await;
    // A code from a sign-up email for an existing account (or vice versa) is
    // still valid under the other type.
    if session.is_err() {
        if let Ok(s) = post("verify", json!({ "email": email, "token": code.trim(), "type": if sign_up { "email" } else { "signup" } })).await {
            session = Ok(s);
        }
    }
    let mut session = session?;
    if session.get("access_token").is_none() {
        bail!("Authentication succeeded, but no session was returned.");
    }
    if session.get("expires_at").is_none() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let ttl = session.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
        session["expires_at"] = json!(now + ttl);
    }
    let user = user_of(&session).ok_or_else(|| anyhow!("Authentication succeeded, but no user was returned."))?;
    Ok((session, user))
}

fn user_of(session: &Value) -> Option<CloudUser> {
    let u = session.get("user")?;
    let meta = u.get("user_metadata");
    let name = ["full_name", "name", "display_name"]
        .iter()
        .find_map(|k| meta.and_then(|m| m.get(*k)).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(CloudUser { id: u.get("id")?.as_str()?.to_string(), email: u.get("email").and_then(Value::as_str).map(str::to_string), name })
}

fn storage_path() -> PathBuf {
    rexa_store::app_data_dir().join("auth-storage.json")
}

fn read_storage() -> Value {
    std::fs::read_to_string(storage_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn write_storage(v: &Value) -> Result<()> {
    let path = storage_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_vec_pretty(v)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).ok();
    }
    Ok(())
}

/// The stored session, if any (the Tauri app stored it as a JSON string).
pub fn stored_session() -> Option<Value> {
    match read_storage().get(STORAGE_KEY)? {
        Value::String(s) => serde_json::from_str(s).ok(),
        v @ Value::Object(_) => Some(v.clone()),
        _ => None,
    }
}

/// The signed-in account (from the stored session).
pub fn signed_in_user() -> Option<CloudUser> {
    stored_session().as_ref().and_then(user_of)
}

/// Persist the session and make this account the app's user profile
/// (syncAuthenticatedUserProfile: clears local mode, upserts `users`).
pub fn complete_sign_in(session: &Value, user: &CloudUser) -> Result<String> {
    let mut storage = read_storage();
    storage[STORAGE_KEY] = Value::String(session.to_string());
    write_storage(&storage)?;
    let name = user
        .name
        .clone()
        .or_else(|| user.email.as_deref().and_then(|e| e.split('@').next()).map(str::to_string))
        .unwrap_or_else(|| "RexaDB user".into());
    crate::persist::local_remove(crate::profile::LOCAL_MODE_KEY).ok();
    crate::persist::local_remove(crate::profile::LOCAL_NAME_KEY).ok();
    crate::persist::local_set(crate::profile::DISPLAY_NAME_KEY, &name)?;
    rexa_store::Store::open()?.upsert_cloud_user(&user.id, user.email.as_deref(), &name)?;
    Ok(name)
}

/// Sign out: revoke the refresh token (best effort) and forget the session.
pub async fn sign_out() -> Result<()> {
    if let Some(token) = stored_session().and_then(|s| s.get("access_token").and_then(Value::as_str).map(str::to_string)) {
        let (url, key) = backend();
        if let Ok(c) = client() {
            let _ = c.post(format!("{url}/auth/v1/logout")).header("apikey", key).bearer_auth(token).send().await;
        }
    }
    let mut storage = read_storage();
    if let Some(o) = storage.as_object_mut() {
        o.remove(STORAGE_KEY);
    }
    write_storage(&storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_input() {
        assert!(valid_email("a@b.co"));
        assert!(!valid_email("a@b"));
        assert!(!valid_email("@b.co"));
        assert!(!valid_email("a b@c.co"));
        assert!(valid_code("123456"));
        assert!(!valid_code("12a456"));
        assert!(!valid_code("12"));
        assert_eq!(normalize_email("  Foo@Bar.COM "), "foo@bar.com");
    }

    #[test]
    fn reads_user_from_session() {
        let s = json!({"access_token": "x", "user": {"id": "u1", "email": "a@b.co", "user_metadata": {"name": " Ada "}}});
        let u = user_of(&s).unwrap();
        assert_eq!((u.id.as_str(), u.email.as_deref(), u.name.as_deref()), ("u1", Some("a@b.co"), Some("Ada")));
        let bare = json!({"user": {"id": "u2"}});
        assert!(user_of(&bare).unwrap().name.is_none());
    }

    #[test]
    fn error_messages_are_readable() {
        assert_eq!(error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, "{}"), "Too many attempts. Wait a minute and try again.");
        assert_eq!(error_message(reqwest::StatusCode::BAD_REQUEST, r#"{"msg":"Token has expired or is invalid"}"#), "Token has expired or is invalid");
        assert!(error_message(reqwest::StatusCode::UNPROCESSABLE_ENTITY, r#"{"msg":"Signups not allowed for otp"}"#).contains("Sign Up"));
    }
}
