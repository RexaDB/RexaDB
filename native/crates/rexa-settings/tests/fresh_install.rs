//! A brand-new install (empty data folder) must be able to finish onboarding:
//! "Continue Free" / "Continue Locally" used to fail with
//! "no such table: app_settings" because only the old Electron app created it.

use rexa_settings::{cloud_auth, persist, profile};

#[test]
fn fresh_install_profile_and_sign_in() {
    let dir = std::env::temp_dir().join(format!("rexa-fresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Not created on purpose: the store must create the folder itself.
    std::env::set_var("REXADB_DATA_DIR", &dir);

    // Continue Free with a name.
    profile::activate_local("Ada Lovelace").expect("continue locally on a fresh install");
    assert_eq!(profile::local_display_name(), "Ada Lovelace");
    assert_eq!(persist::local_get(profile::LOCAL_MODE_KEY).as_deref(), Some("1"));
    let store = rexa_store::Store::open().unwrap();
    assert_eq!(store.stored_user_profile().unwrap(), Some((Some("Ada Lovelace".into()), None)));

    // Email sign-in completes: session saved, account becomes the profile, local mode cleared.
    let session = serde_json::json!({
        "access_token": "a", "refresh_token": "r", "expires_in": 3600,
        "user": {"id": "11111111-2222-3333-4444-555555555555", "email": "ada@example.com", "user_metadata": {"name": "Ada"}}
    });
    let user = cloud_auth::CloudUser { id: "11111111-2222-3333-4444-555555555555".into(), email: Some("ada@example.com".into()), name: Some("Ada".into()) };
    assert_eq!(cloud_auth::complete_sign_in(&session, &user).unwrap(), "Ada");
    assert_eq!(cloud_auth::signed_in_user().unwrap().email.as_deref(), Some("ada@example.com"));
    assert_eq!(store.stored_user_profile().unwrap(), Some((Some("Ada".into()), Some("ada@example.com".into()))));
    assert_eq!(persist::local_get(profile::LOCAL_MODE_KEY), None);

    // Sign out forgets the session (the revoke call to the backend is best effort).
    tokio::runtime::Runtime::new().unwrap().block_on(cloud_auth::sign_out()).unwrap();
    assert!(cloud_auth::signed_in_user().is_none());

    std::fs::remove_dir_all(&dir).ok();
}
