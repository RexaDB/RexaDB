//! Neon Auth email OTP and session cookies. Never reuse legacy sessions.
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

fn auth_url() -> &'static str {
    option_env!("REXA_NEON_AUTH_URL").unwrap_or(
        "https://ep-bold-shape-b5yqohia.neonauth.c-7.us-east-2.aws.neon.tech/neondb/auth",
    )
}

pub fn backend() -> &'static str {
    option_env!("REXA_NEON_DATA_API_URL").unwrap_or(
        "https://ep-bold-shape-b5yqohia.apirest.c-7.us-east-2.aws.neon.tech/neondb/rest/v1",
    )
}
const STORAGE_KEY: &str = "rexadb-neon-session";

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("RexaDB")
        .build()?)
}

/// Auth error bodies: `{msg}`, `{message}`, `{error_description}` or `{error}`.
fn error_message(status: reqwest::StatusCode, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = ["msg", "message", "error_description", "error"]
        .iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))
        .map(str::to_string);
    match (status.as_u16(), msg) {
        (429, _) => "Too many attempts. Wait a minute and try again.".into(),
        (_, Some(m)) if m.contains("Signups not allowed") || m.contains("not found") => {
            "No account for this email. Use Sign Up to create one.".into()
        }
        (_, Some(m)) => m,
        (code, None) => format!("Sign-in failed (HTTP {code})."),
    }
}

async fn post(path: &str, body: Value) -> Result<Value> {
    let res = client()?
        .post(format!("{}/{path}", auth_url()))
        .header("Origin", "https://www.rexadb.app")
        .json(&body)
        .send()
        .await
        .context("Could not reach the RexaDB sign-in service. Check your internet connection.")?;
    let status = res.status();
    let cookie = res
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|h| h.to_str().ok()?.split(';').next())
        .find(|c| c.starts_with("__Secure-neon-auth.session_token="))
        .map(str::to_owned);
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!(error_message(status, &text));
    }
    let mut result: Value = serde_json::from_str(&text)?;
    if path == "sign-in/email-otp" {
        result["cookie"] = json!(cookie.context("No Neon session returned.")?);
        result.as_object_mut().unwrap().remove("token");
    }
    Ok(result)
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn valid_email(email: &str) -> bool {
    let Some((user, domain)) = email.split_once('@') else {
        return false;
    };
    !user.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email.contains(char::is_whitespace)
}

pub fn valid_code(code: &str) -> bool {
    (4..=10).contains(&code.len()) && code.chars().all(|c| c.is_ascii_digit())
}

pub async fn request_code(email: &str) -> Result<()> {
    post(
        "email-otp/send-verification-otp",
        json!({"email":normalize_email(email),"type":"sign-in"}),
    )
    .await
    .map(|_| ())
}

#[derive(Debug, Clone)]
pub struct CloudUser {
    pub id: String,
    pub email: Option<String>,
    pub name: Option<String>,
}

/// Exchange the emailed code for a session.
pub async fn verify_code(
    email: &str,
    code: &str,
    name: Option<String>,
) -> Result<(Value, CloudUser)> {
    let mut body = json!({"email":normalize_email(email),"otp":code.trim()});
    if let Some(name) = &name {
        body["name"] = json!(name);
    }
    let mut session = post("sign-in/email-otp", body).await?;
    anyhow::ensure!(
        session["user"]["emailVerified"] == true,
        "Verify your email before signing in."
    );
    if let Some(name) = name {
        if save_remote_name(&session, &name).await.is_err() {
            session["profile_sync_failed"] = json!(true);
        }
        session["user"]["name"] = json!(name);
    }
    session["user"]["user_metadata"] =
        json!({"name":session["user"]["name"],"avatar_url":session["user"]["image"]});
    let user = user_of(&session)
        .ok_or_else(|| anyhow!("Authentication succeeded, but no user was returned."))?;
    Ok((session, user))
}

async fn save_remote_name(session: &Value, name: &str) -> Result<()> {
    let cookie = session["cookie"].as_str().context("Sign in again.")?;
    client()?
        .post(format!("{}/update-user", auth_url()))
        .header("Origin", "https://www.rexadb.app")
        .header("Cookie", cookie)
        .json(&json!({"name":name}))
        .send()
        .await?
        .error_for_status()
        .context("Could not save your name in Neon Auth.")?;
    let token = session_token(session).await?;
    let uid = uuid::Uuid::parse_str(session["user"]["id"].as_str().context("Missing account")?)?;
    let updated: Value = client()?
        .patch(format!("{}/profiles?id=eq.{uid}&select=id", backend()))
        .bearer_auth(&token)
        .header("Prefer", "return=representation")
        .json(&json!({"full_name":name}))
        .send()
        .await?
        .error_for_status()
        .context("Could not update your profile.")?
        .json()
        .await?;
    if updated.as_array().is_some_and(Vec::is_empty) {
        client()?
            .post(format!("{}/profiles", backend()))
            .bearer_auth(token)
            .json(&json!({"id":uid,"email":session["user"]["email"],"full_name":name}))
            .send()
            .await?
            .error_for_status()
            .context("Could not create your profile.")?;
    }
    Ok(())
}

pub async fn rename_profile(owner: &str, name: &str) -> Result<()> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), "Enter your name.");
    let mut session = stored_session().context("Sign in again.")?;
    anyhow::ensure!(
        session["user"]["id"] == owner
            && crate::persist::local_get(crate::profile::LOCAL_MODE_KEY).as_deref() != Some("1"),
        "Account changed. Reopen your profile."
    );
    save_remote_name(&session, name).await?;
    anyhow::ensure!(
        stored_session().as_ref() == Some(&session)
            && crate::persist::local_get(crate::profile::LOCAL_MODE_KEY).as_deref() != Some("1"),
        "Account changed. Reopen your profile."
    );
    session["user"]["name"] = json!(name);
    session["user"]["user_metadata"]["name"] = json!(name);
    session["user"]["user_metadata"]["full_name"] = json!(name);
    let user = user_of(&session).context("Sign in again.")?;
    complete_sign_in(&session, &user)?;
    Ok(())
}

fn user_of(session: &Value) -> Option<CloudUser> {
    let u = session.get("user")?;
    let meta = u.get("user_metadata");
    let name = ["full_name", "name", "display_name"]
        .iter()
        .find_map(|k| meta.and_then(|m| m.get(*k)).and_then(Value::as_str))
        .or_else(|| u["name"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(CloudUser {
        id: u.get("id")?.as_str()?.to_string(),
        email: u.get("email").and_then(Value::as_str).map(str::to_string),
        name,
    })
}

fn storage_path() -> PathBuf {
    rexa_store::app_data_dir().join("auth-storage.json")
}

fn read_storage() -> Value {
    std::fs::read_to_string(storage_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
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
        .or_else(|| {
            user.email
                .as_deref()
                .and_then(|e| e.split('@').next())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "RexaDB user".into());
    crate::persist::local_remove(crate::profile::LOCAL_MODE_KEY).ok();
    crate::persist::local_remove(crate::profile::LOCAL_NAME_KEY).ok();
    crate::persist::local_set(crate::profile::DISPLAY_NAME_KEY, &name)?;
    rexa_store::Store::open()?.upsert_cloud_user(&user.id, user.email.as_deref(), &name)?;
    Ok(name)
}

pub async fn sign_out() -> Result<()> {
    if let Some(s) = stored_session() {
        if let (Ok(c), Some(cookie)) = (client(), s["cookie"].as_str()) {
            let _ = c
                .post(format!("{}/sign-out", auth_url()))
                .header("Origin", "https://www.rexadb.app")
                .header("Cookie", cookie)
                .json(&json!({}))
                .send()
                .await;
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
        assert_eq!(
            (u.id.as_str(), u.email.as_deref(), u.name.as_deref()),
            ("u1", Some("a@b.co"), Some("Ada"))
        );
        let neon = json!({"user":{"id":"u3","email":"prefix@example.com","name":"Chosen name"}});
        assert_eq!(user_of(&neon).unwrap().name.as_deref(),Some("Chosen name"));
        let bare = json!({"user": {"id": "u2"}});
        assert!(user_of(&bare).unwrap().name.is_none());
    }

    #[test]
    fn error_messages_are_readable() {
        assert_eq!(
            error_message(reqwest::StatusCode::TOO_MANY_REQUESTS, "{}"),
            "Too many attempts. Wait a minute and try again."
        );
        assert_eq!(
            error_message(
                reqwest::StatusCode::BAD_REQUEST,
                r#"{"msg":"Token has expired or is invalid"}"#
            ),
            "Token has expired or is invalid"
        );
        assert!(error_message(
            reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            r#"{"msg":"Signups not allowed for otp"}"#
        )
        .contains("Sign Up"));
    }
}

/// Return a live bearer token only for the account that opened the backup page.
pub(crate) async fn backup_token(owner: &str) -> Result<String> {
    let current = || -> Result<Value> {
        let session = stored_session().ok_or_else(|| anyhow::anyhow!("Sign in again."))?;
        anyhow::ensure!(
            user_of(&session).is_some_and(|user| user.id == owner)
                && crate::persist::local_get(crate::profile::LOCAL_MODE_KEY).as_deref()
                    != Some("1"),
            "Account changed. Reopen Cloud sync."
        );
        Ok(session)
    };
    let session = current()?;
    let token = session_token(&session).await?;
    anyhow::ensure!(current()? == session, "Session changed. Reopen Cloud sync.");
    Ok(token)
}

/// A bearer token for RexaDB's own functions. `None` when signed out, in local
/// mode, or when the session can no longer be used.
pub async fn function_token() -> Option<String> {
    if crate::persist::local_get(crate::profile::LOCAL_MODE_KEY).as_deref() == Some("1") {
        return None;
    }
    session_token(&stored_session()?).await.ok()
}

async fn session_token(session: &Value) -> Result<String> {
    let token: Value = client()?
        .get(format!("{}/token", auth_url()))
        .header("Origin", "https://www.rexadb.app")
        .header(
            "Cookie",
            session["cookie"].as_str().context("Sign in again.")?,
        )
        .send()
        .await?
        .error_for_status()
        .context("Sign in again.")?
        .json()
        .await?;
    Ok(token["token"]
        .as_str()
        .context("Sign in again.")?
        .to_owned())
}
