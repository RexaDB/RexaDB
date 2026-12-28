use rexa_local_studio::Manager;
use serde_json::{json, Value};
#[tokio::test]
async fn local_lifecycle() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let m = Manager::default();
    let email = "admin@example.test";
    let password = "isolated-test-only";
    assert!(m
        .create(root.path(), "Test".into(), email.into(), "short".into())
        .await
        .is_err());
    assert_eq!(root.path().read_dir()?.count(), 0);
    let s = m
        .create(root.path(), "Test".into(), email.into(), password.into())
        .await?;
    assert!(s.url.starts_with("http://127.0.0.1:"));
    assert!(m
        .create(root.path(), "test".into(), email.into(), password.into())
        .await
        .is_err());
    let client = reqwest::Client::builder().no_proxy().build()?;
    let api = format!("{}/studio-api/api", s.url);
    let read = |p: &str| client.get(format!("{api}/{p}")).bearer_auth(&s.token);
    for path in [
        "users",
        "roles",
        "connections",
        "permissions",
        "invites",
        "audit-logs",
        "query-logs",
    ] {
        read(path).send().await?.error_for_status()?;
    }
    let me = read("auth/me")
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(me["data"]["id"], s.user);
    assert_eq!(me["data"]["role"]["name"], "admin");
    assert_eq!(
        read("studio").send().await?.json::<Value>().await?["data"]["name"],
        "Test"
    );
    let other = m
        .create(root.path(), "Second".into(), email.into(), password.into())
        .await?;
    assert_ne!(s.url, other.url);
    assert_eq!(
        client
            .get(format!("{}/studio-api/api/auth/me", other.url))
            .bearer_auth(&s.token)
            .send()
            .await?
            .status(),
        401
    );
    m.set_running(&s.url, false).await?;
    assert!(reqwest::Client::new()
        .get(format!("{api}/roles"))
        .send()
        .await
        .is_err());
    m.set_running(&other.url, false).await?;
    drop(m);
    let restarted = Manager::default();
    restarted.restore(root.path()).await?;
    assert_eq!(restarted.list().len(), 2);
    assert!(restarted.list().iter().all(|(_, running)| !*running));
    restarted.set_running(&s.url, true).await?;
    read("roles").send().await?.error_for_status()?;
    let res = client
        .post(format!("{api}/auth/login"))
        .json(&json!({"email":email,"password":password}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert!(res["data"]["studioToken"].is_string());
    Ok(())
}

#[tokio::test]
async fn restore_enabled_workspace_and_verify_invites() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let manager = Manager::default();
    let session = manager
        .create(
            root.path(),
            "Design".into(),
            "owner@example.test".into(),
            "isolated-test-only".into(),
        )
        .await?;
    drop(manager);
    // Allow the aborted listener to release the port on this single-thread runtime.
    tokio::task::yield_now().await;
    let restored = Manager::default();
    restored.restore(root.path()).await?;
    assert!(restored.list()[0].1);
    let api = format!("{}/studio-api/api", session.url);
    let client = reqwest::Client::builder().no_proxy().build()?;
    assert_eq!(
        client
            .post(format!("{api}/local/setup"))
            .send()
            .await?
            .status(),
        404
    );
    let invite = client
        .post(format!("{api}/invites"))
        .bearer_auth(&session.token)
        .json(&json!({"email":"guest@example.test"}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let token = invite["data"]["token"].as_str().expect("invitation token");
    let accept = || {
        client
            .post(format!("{api}/invites/accept"))
            .json(&json!({"email":"guest@example.test","name":"Guest","token":token}))
    };
    let joined = accept()
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert!(joined["data"]["studioToken"].is_string());
    assert!(accept().send().await?.status().is_client_error());
    Ok(())
}
