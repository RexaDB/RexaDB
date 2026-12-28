//! Workspace API and migrations ported from src-tauri/src/rexadb_studio.rs.
//! Only the routes used by the native workspace clients are mounted.

use axum::{
    extract::{Path as AxumPath, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use bcrypt::{hash, verify, DEFAULT_COST};

use hmac::{Hmac, Mac};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Sha1;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0000_shallow_alex_wilder",
        include_str!("../migrations/rexadb-studio/0000_shallow_alex_wilder.sql"),
    ),
    (
        "0001_burly_shiver_man",
        include_str!("../migrations/rexadb-studio/0001_burly_shiver_man.sql"),
    ),
    (
        "0002_vengeful_ben_urich",
        include_str!("../migrations/rexadb-studio/0002_vengeful_ben_urich.sql"),
    ),
    (
        "0003_rapid_sister_grimm",
        include_str!("../migrations/rexadb-studio/0003_rapid_sister_grimm.sql"),
    ),
    (
        "0004_abandoned_electro",
        include_str!("../migrations/rexadb-studio/0004_abandoned_electro.sql"),
    ),
    (
        "0005_white_mantis",
        include_str!("../migrations/rexadb-studio/0005_white_mantis.sql"),
    ),
    (
        "0006_motionless_lenny_balinger",
        include_str!("../migrations/rexadb-studio/0006_motionless_lenny_balinger.sql"),
    ),
    (
        "0007_blue_longshot",
        include_str!("../migrations/rexadb-studio/0007_blue_longshot.sql"),
    ),
    (
        "0008_avatar_store",
        include_str!("../migrations/rexadb-studio/0008_avatar_store.sql"),
    ),
    (
        "0009_connection_user_grant",
        include_str!("../migrations/rexadb-studio/0009_connection_user_grant.sql"),
    ),
];

const PERMISSIONS: &[(&str, &str, &str)] = &[
    (
        "connections.create",
        "Create Connections",
        "Create new database connections",
    ),
    (
        "connections.read",
        "Read Connections",
        "View connection metadata",
    ),
    (
        "connections.update",
        "Update Connections",
        "Edit connection configuration",
    ),
    (
        "connections.delete",
        "Delete Connections",
        "Remove connections",
    ),
    (
        "connections.manage_access",
        "Manage Access",
        "Grant or revoke access to connections",
    ),
    (
        "queries.execute",
        "Execute Queries",
        "Run arbitrary SQL on a connection",
    ),
    (
        "queries.readonly",
        "Read-Only Queries",
        "Run SELECT-only queries",
    ),
    (
        "queries.saved",
        "Saved Queries",
        "Run predefined saved queries",
    ),
    ("users.read", "Read Users", "View user list and details"),
    (
        "users.manage",
        "Manage Users",
        "Invite, update, or remove users",
    ),
    (
        "roles.manage",
        "Manage Roles",
        "Create, edit, or delete custom roles",
    ),
    (
        "roles.assign",
        "Assign Roles",
        "Change role assignments for users",
    ),
    (
        "invites.create",
        "Create Invites",
        "Generate new invitation tokens",
    ),
    ("invites.view", "View Invites", "List invitation records"),
    (
        "invites.revoke",
        "Revoke Invites",
        "Cancel pending invitations",
    ),
    (
        "query_logs.view",
        "View Query Logs",
        "View query audit trail",
    ),
    (
        "audit_logs.view",
        "View Audit Logs",
        "View API request audit logs",
    ),
    (
        "permissions.view",
        "View Permissions",
        "List available permissions",
    ),
    ("teams.create", "Create Teams", "Create new teams"),
    ("teams.read", "Read Teams", "View team details and members"),
    (
        "teams.update",
        "Update Teams",
        "Edit team name and description",
    ),
    ("teams.delete", "Delete Teams", "Remove teams"),
    (
        "teams.manage_members",
        "Manage Members",
        "Add or remove team members",
    ),
    (
        "teams.manage_access",
        "Manage Team Access",
        "Grant or revoke connection access for teams",
    ),
    (
        "queries.approve",
        "Approve Queries",
        "Approve or reject pending queries",
    ),
    (
        "kv_store.create",
        "Create KV Store Entries",
        "Create new key-value entries",
    ),
    (
        "kv_store.manage",
        "Manage KV Store Entries",
        "View, update, or delete any key-value entry",
    ),
];

const ADMIN_EXCLUDED: &[&str] = &[
    "connections.delete",
    "roles.manage",
    "teams.manage_members",
    "teams.manage_access",
];
const DEVELOPER_PERMISSIONS: &[&str] = &[
    "connections.create",
    "connections.read",
    "connections.update",
    "connections.delete",
    "queries.execute",
    "queries.readonly",
    "queries.saved",
    "permissions.view",
    "kv_store.create",
];
const VIEWER_PERMISSIONS: &[&str] = &[
    "connections.read",
    "queries.readonly",
    "permissions.view",
    "kv_store.create",
];

#[derive(Clone)]
pub(super) struct ApiState {
    db: Arc<Mutex<Connection>>,
    jwt_secret: Arc<Vec<u8>>,
    name: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    exp: usize,
    iat: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
}

fn unix_time() -> usize {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as usize
}

fn app_error(status: StatusCode, message: impl Into<String>) -> impl IntoResponse {
    (status, Json(json!({ "error": message.into() })))
}

fn setting_secret(conn: &Connection, key: &str) -> Result<Vec<u8>, String> {
    let existing = conn
        .query_row(
            "SELECT value FROM rexadb_studio_settings WHERE key = ?1",
            [key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match existing {
        Some(value) => hex_decode(&value),
        None => {
            let mut bytes = [0u8; 32];
            rand::thread_rng().fill_bytes(&mut bytes);
            let encoded = hex_encode(&bytes);
            conn.execute(
                "INSERT INTO rexadb_studio_settings (key, value) VALUES (?1, ?2)",
                params![key, encoded],
            )
            .map_err(|e| e.to_string())?;
            Ok(bytes.to_vec())
        }
    }
}

fn init_db(path: &Path) -> Result<(Connection, Vec<u8>, Vec<u8>), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create workspace data directory: {e}"))?;
    }
    let conn =
        Connection::open(path).map_err(|e| format!("Could not open workspace database: {e}"))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS rexadb_studio_settings (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);")
        .map_err(|e| e.to_string())?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS rexadb_studio_migrations (id TEXT PRIMARY KEY NOT NULL);",
    )
    .map_err(|e| e.to_string())?;
    for (id, sql) in MIGRATIONS {
        let applied: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM rexadb_studio_migrations WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !applied {
            conn.execute_batch("BEGIN IMMEDIATE;")
                .map_err(|e| e.to_string())?;
            if let Err(error) = conn.execute_batch(sql) {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(format!("Workspace database migration {id} failed: {error}"));
            }
            conn.execute(
                "INSERT INTO rexadb_studio_migrations (id) VALUES (?1)",
                [id],
            )
            .map_err(|e| e.to_string())?;
            conn.execute_batch("COMMIT;").map_err(|e| e.to_string())?;
        }
    }
    let jwt_secret = setting_secret(&conn, "jwt_secret")?;
    let encryption_key = setting_secret(&conn, "encryption_key")?;
    Ok((conn, jwt_secret, encryption_key))
}

fn seed_defaults(db: &Connection, now: &str) -> Result<(), String> {
    for (code, name, description) in PERMISSIONS {
        db.execute(
            "INSERT INTO permissions (code, name, description, created_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(code) DO NOTHING",
            params![code, name, description, now],
        ).map_err(|e| e.to_string())?;
    }
    let role_specs: &[(&str, &str, bool)] = &[
        (
            "super_admin",
            "Unrestricted access to all resources and settings",
            true,
        ),
        (
            "admin",
            "Full administrative access except destructive actions",
            true,
        ),
        ("developer", "Can manage connections and run queries", true),
        (
            "viewer",
            "Read-only access to connections and queries",
            true,
        ),
    ];
    for (name, description, is_system) in role_specs {
        db.execute(
            "INSERT INTO roles (name, description, is_system, created_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(name) DO NOTHING",
            params![name, description, is_system, now],
        ).map_err(|e| e.to_string())?;
    }
    for (role_name, codes) in [
        ("super_admin", None),
        ("admin", Some("admin")),
        ("developer", Some("developer")),
        ("viewer", Some("viewer")),
    ] {
        let role_id: i64 = db
            .query_row("SELECT id FROM roles WHERE name = ?1", [role_name], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;
        let mut statement = db
            .prepare("SELECT id, code FROM permissions")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for permission in rows {
            let (permission_id, code) = permission.map_err(|e| e.to_string())?;
            let allowed = match codes {
                None => true,
                Some("admin") => !ADMIN_EXCLUDED.contains(&code.as_str()),
                Some("developer") => DEVELOPER_PERMISSIONS.contains(&code.as_str()),
                Some("viewer") => VIEWER_PERMISSIONS.contains(&code.as_str()),
                _ => false,
            };
            if allowed {
                db.execute(
                    "INSERT INTO role_permissions (role_id, permission_id) VALUES (?1, ?2) ON CONFLICT(role_id, permission_id) DO NOTHING",
                    params![role_id, permission_id],
                ).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

pub(super) fn open(path: &Path, name: String) -> anyhow::Result<ApiState> {
    let (db, secret, _) = init_db(path).map_err(anyhow::Error::msg)?;
    Ok(ApiState {
        db: Arc::new(Mutex::new(db)),
        jwt_secret: Arc::new(secret),
        name,
    })
}

pub(super) fn router(state: ApiState) -> Router {
    let routes = Router::new()
        .route("/api/auth/login", post(login))
        .route("/api/auth/login/totp", post(login_totp))
        .route("/api/auth/me", get(auth_me))
        .route("/api/auth", get(auth_me))
        .route("/api/auth/password", post(set_password))
        .route("/api/studio", get(studio_info))
        .route("/api/invites", get(invites_list).post(invite_create))
        .route("/api/invites/accept", post(invite_accept))
        .route("/api/invites/{id}/revoke", post(invite_revoke))
        .route("/api/permissions", get(permissions_list))
        .route("/api/roles", get(roles_list).post(role_create))
        .route(
            "/api/roles/{id}",
            get(role_get).put(role_update).delete(role_delete),
        )
        .route("/api/users", get(users_list))
        .route(
            "/api/users/{id}",
            axum::routing::patch(user_update).delete(user_delete),
        )
        .route(
            "/api/users/{id}/role",
            axum::routing::patch(user_assign_role),
        )
        .route("/api/connections", get(connections_list))
        .route(
            "/api/connections/{id}",
            axum::routing::delete(connection_delete),
        )
        .route("/api/query-logs", get(query_logs_list))
        .route("/api/audit-logs", get(audit_logs_list))
        .with_state(state);
    Router::new().nest("/studio-api", routes)
}

async fn login(State(state): State<ApiState>, Json(input): Json<Value>) -> impl IntoResponse {
    let email = input
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let password = input
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if email.is_empty() || password.is_empty() {
        return app_error(StatusCode::BAD_REQUEST, "Email and password are required.")
            .into_response();
    }
    let user = {
        let db = state.db.lock().unwrap();
        db.query_row(
            "SELECT id, password_hash, is_active, totp_enabled FROM users WHERE lower(email) = ?1",
            [&email],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()
    };
    let user = match user {
        Ok(Some(user)) => user,
        Ok(None) => {
            return app_error(StatusCode::UNAUTHORIZED, "Invalid email or password").into_response()
        }
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    if !user.2
        || !user
            .1
            .as_deref()
            .is_some_and(|hash| verify(&password, hash).unwrap_or(false))
    {
        return app_error(StatusCode::UNAUTHORIZED, "Invalid email or password").into_response();
    }
    let now = unix_time();
    if user.3 {
        let claims = Claims {
            sub: user.0,
            iat: now,
            exp: now + 5 * 60,
            purpose: Some("totp".into()),
        };
        return match encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(&state.jwt_secret),
        ) {
            Ok(temp_token) => (
                StatusCode::OK,
                Json(json!({ "data": { "step": "totp", "tempToken": temp_token } })),
            )
                .into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        };
    }
    let claims = Claims {
        sub: user.0.clone(),
        iat: now,
        exp: now + 60 * 60 * 24 * 30,
        purpose: None,
    };
    match encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(&state.jwt_secret),
    ) {
        Ok(token) => (
            StatusCode::OK,
            Json(json!({ "data": { "studioToken": token } })),
        )
            .into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn login_totp(State(state): State<ApiState>, Json(body): Json<Value>) -> impl IntoResponse {
    let token = body.get("tempToken").and_then(Value::as_str).unwrap_or("");
    let code = body.get("code").and_then(Value::as_str).unwrap_or("");
    let temp = decode::<Claims>(
        token,
        &DecodingKey::from_secret(&state.jwt_secret),
        &Validation::default(),
    );
    let user_id = match temp {
        Ok(temp) if temp.claims.purpose.as_deref() == Some("totp") => temp.claims.sub,
        _ => {
            return app_error(
                StatusCode::UNAUTHORIZED,
                "Invalid or expired sign-in session.",
            )
            .into_response()
        }
    };
    let secret = {
        let db = state.db.lock().unwrap();
        db.query_row(
            "SELECT totp_secret FROM users WHERE id = ?1 AND is_active = 1 AND totp_enabled = 1",
            [&user_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
    };
    let secret = match secret {
        Ok(Some(Some(secret))) => secret,
        Ok(_) => {
            return app_error(
                StatusCode::UNAUTHORIZED,
                "Two-factor authentication is not enabled for this account.",
            )
            .into_response()
        }
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    if !verify_totp(&secret, code) {
        return app_error(StatusCode::UNAUTHORIZED, "Invalid authentication code.").into_response();
    }
    let now = unix_time();
    let claims = Claims {
        sub: user_id,
        iat: now,
        exp: now + 60 * 60 * 24 * 30,
        purpose: None,
    };
    match encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(&state.jwt_secret),
    ) {
        Ok(studio_token) => (
            StatusCode::OK,
            Json(json!({ "data": { "studioToken": studio_token } })),
        )
            .into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn set_password(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let user_id = match token_user_id(&headers, &state) {
        Ok(id) => id,
        Err(status) => {
            return app_error(status, "Invalid or expired workspace token.").into_response()
        }
    };
    let new_password = body
        .get("newPassword")
        .and_then(Value::as_str)
        .unwrap_or("");
    let current_password = body
        .get("currentPassword")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !(8..=128).contains(&new_password.len()) {
        return app_error(
            StatusCode::BAD_REQUEST,
            "New password must be between 8 and 128 characters.",
        )
        .into_response();
    }
    let existing_hash = {
        let db = state.db.lock().unwrap();
        db.query_row(
            "SELECT password_hash FROM users WHERE id = ?1 AND is_active = 1",
            [&user_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
    };
    let existing_hash = match existing_hash {
        Ok(Some(hash)) => hash,
        Ok(None) => return app_error(StatusCode::NOT_FOUND, "User not found.").into_response(),
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    if let Some(existing_hash) = existing_hash {
        if current_password.is_empty() || !verify(current_password, &existing_hash).unwrap_or(false)
        {
            return app_error(StatusCode::UNAUTHORIZED, "Current password is incorrect.")
                .into_response();
        }
    }
    let password_hash = match hash(new_password, 10) {
        Ok(hash) => hash,
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    let db = state.db.lock().unwrap();
    match db.execute(
        "UPDATE users SET password_hash = ?1 WHERE id = ?2",
        params![password_hash, user_id],
    ) {
        Ok(_) => (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn invite_create(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let user_id = match require_permission(&headers, &state, "invites.create") {
        Ok(id) => id,
        Err((status, error)) => return app_error(status, error).into_response(),
    };
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if !email.contains('@') {
        return app_error(StatusCode::BAD_REQUEST, "A valid invite email is required.")
            .into_response();
    }
    let supplied_role = body.get("roleId").and_then(Value::as_i64);
    let now = chrono_like_now();
    let expires_at = (chrono::Utc::now() + chrono::Duration::days(7))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let token = random_hex(32);
    let token_hash = match hash(&token, 10) {
        Ok(value) => value,
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    let db = state.db.lock().unwrap();
    let role_id = match supplied_role {
        Some(role_id) => role_id,
        None => match db.query_row("SELECT id FROM roles WHERE name = 'viewer'", [], |row| {
            row.get::<_, i64>(0)
        }) {
            Ok(id) => id,
            Err(error) => {
                return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
                    .into_response()
            }
        },
    };
    let invite_id = db.query_row(
        "INSERT INTO invites (token_hash, email, role_id, status, expires_at, created_by, created_at) VALUES (?1, ?2, ?3, 'PENDING', ?4, ?5, ?6) RETURNING id",
        params![token_hash, email, role_id, expires_at, user_id, now], |row| row.get::<_, i64>(0),
    );
    match invite_id {
        Ok(id) => (StatusCode::CREATED, Json(json!({ "data": { "id": id, "email": email, "token": token, "expiresAt": expires_at } }))).into_response(),
        Err(error) => app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn invites_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "invites.view") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let mut statement = match db.prepare(
        "SELECT i.id, i.email, i.status, i.expires_at, i.created_at, i.accepted_at, u.id, u.email, u.name, u.avatar_url, r.id, r.name FROM invites i JOIN users u ON u.id = i.created_by JOIN roles r ON r.id = u.role_id ORDER BY i.created_at DESC",
    ) {
        Ok(statement) => statement,
        Err(error) => return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    };
    let rows = statement.query_map([], |row| Ok(json!({
        "id": row.get::<_, i64>(0)?, "email": row.get::<_, String>(1)?, "status": row.get::<_, String>(2)?,
        "expiresAt": row.get::<_, String>(3)?, "createdAt": row.get::<_, String>(4)?, "acceptedAt": row.get::<_, Option<String>>(5)?,
        "createdBy": { "id": row.get::<_, String>(6)?, "email": row.get::<_, String>(7)?, "name": row.get::<_, String>(8)?, "avatarUrl": row.get::<_, Option<String>>(9)?, "role": { "id": row.get::<_, i64>(10)?, "name": row.get::<_, String>(11)? } },
    })));
    match rows {
        Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
            Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn invite_accept(
    State(state): State<ApiState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if token.is_empty() || name.is_empty() || !email.contains('@') {
        return app_error(
            StatusCode::BAD_REQUEST,
            "Invitation token, name, and valid email are required.",
        )
        .into_response();
    }
    let db = state.db.lock().unwrap();
    let invites = db.prepare("SELECT id, token_hash, role_id, expires_at FROM invites WHERE lower(email) = ?1 AND status = 'PENDING'")
        .and_then(|mut statement| statement.query_map([&email], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, String>(3)?)))
            .and_then(|rows| rows.collect::<Result<Vec<_>, _>>()));
    let invites = match invites {
        Ok(invites) => invites,
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    let now = chrono_like_now();
    let matched = invites
        .into_iter()
        .find(|invite| invite.3 >= now && verify(&token, &invite.1).unwrap_or(false));
    let (invite_id, _, role_id, _) = match matched {
        Some(invite) => invite,
        None => {
            return app_error(StatusCode::BAD_REQUEST, "Invalid or expired invitation")
                .into_response()
        }
    };
    let existing_user = db
        .query_row(
            "SELECT id FROM users WHERE lower(email) = ?1",
            [&email],
            |row| row.get::<_, String>(0),
        )
        .optional();
    let user_id = match existing_user {
        Ok(Some(user_id)) => {
            if let Err(error) = db.execute(
                "UPDATE users SET name = ?1 WHERE id = ?2",
                params![name, user_id],
            ) {
                return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
                    .into_response();
            }
            user_id
        }
        Ok(None) => {
            let user_id = uuid_like();
            if let Err(error) = db.execute("INSERT INTO users (id, email, name, role_id, is_active, created_at) VALUES (?1, ?2, ?3, ?4, 1, ?5)", params![user_id, email, name, role_id, now]) {
                return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
            }
            user_id
        }
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    if let Err(error) = db.execute(
        "UPDATE invites SET status = 'ACCEPTED', accepted_at = ?1 WHERE id = ?2",
        params![now, invite_id],
    ) {
        return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
    }
    drop(db);
    let timestamp = unix_time();
    let token = encode(
        &Header::default(),
        &Claims {
            sub: user_id.clone(),
            iat: timestamp,
            exp: timestamp + 60 * 60 * 24 * 30,
            purpose: None,
        },
        &EncodingKey::from_secret(&state.jwt_secret),
    );
    match token {
        Ok(token) => (
            StatusCode::OK,
            Json(json!({ "data": { "userId": user_id, "studioToken": token } })),
        )
            .into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn invite_revoke(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "invites.revoke") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    match db.execute(
        "UPDATE invites SET status = 'REVOKED' WHERE id = ?1 AND status = 'PENDING'",
        [id],
    ) {
        Ok(0) => app_error(StatusCode::NOT_FOUND, "Pending invitation not found").into_response(),
        Ok(_) => (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

fn token_user_id(headers: &HeaderMap, state: &ApiState) -> Result<String, StatusCode> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    decode::<Claims>(
        token,
        &DecodingKey::from_secret(&state.jwt_secret),
        &Validation::default(),
    )
    .and_then(|claims| {
        if claims.claims.purpose.is_none() {
            Ok(claims)
        } else {
            Err(jsonwebtoken::errors::ErrorKind::InvalidToken.into())
        }
    })
    .map(|claims| claims.claims.sub)
    .map_err(|_| StatusCode::UNAUTHORIZED)
}

fn require_permission(
    headers: &HeaderMap,
    state: &ApiState,
    permission: &str,
) -> Result<String, (StatusCode, String)> {
    let user_id = token_user_id(headers, state)
        .map_err(|status| (status, "Invalid or expired workspace token.".to_string()))?;
    let db = state.db.lock().unwrap();
    let has: bool = db
        .query_row(
            "SELECT EXISTS (
          SELECT 1 FROM users u
          JOIN role_permissions rp ON rp.role_id = u.role_id
          JOIN permissions p ON p.id = rp.permission_id
          WHERE u.id = ?1 AND u.is_active = 1 AND p.code = ?2
        )",
            params![user_id, permission],
            |row| row.get(0),
        )
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if !has {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Missing required permission: {permission}"),
        ));
    }
    Ok(user_id)
}

async fn permissions_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "permissions.view") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let mut statement = match db
        .prepare("SELECT id, code, name, description FROM permissions ORDER BY id")
    {
        Ok(statement) => statement,
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    let rows = statement.query_map([], |row| {
        Ok(json!({
            "id": row.get::<_, i64>(0)?, "code": row.get::<_, String>(1)?,
            "name": row.get::<_, String>(2)?, "description": row.get::<_, String>(3)?,
        }))
    });
    match rows {
        Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
            Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn roles_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "permissions.view") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let result = (|| -> rusqlite::Result<Vec<Value>> {
        let mut roles_statement = db.prepare("SELECT id, name, description, is_system, created_at, (SELECT COUNT(*) FROM users WHERE users.role_id = roles.id) FROM roles ORDER BY name")?;
        let roles = roles_statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut data = Vec::new();
        for role in roles {
            let (id, name, description, is_system, created_at, user_count) = role?;
            let mut permissions_statement = db.prepare(
                "SELECT p.id, p.code, p.name, p.description FROM permissions p JOIN role_permissions rp ON rp.permission_id = p.id WHERE rp.role_id = ?1 ORDER BY p.id",
            )?;
            let permissions = permissions_statement
                .query_map([id], |row| {
                    Ok(json!({
                        "id": row.get::<_, i64>(0)?, "code": row.get::<_, String>(1)?,
                        "name": row.get::<_, String>(2)?, "description": row.get::<_, String>(3)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            data.push(json!({ "id": id, "name": name, "description": description, "isSystem": is_system, "createdAt": created_at, "userCount": user_count, "permissions": permissions }));
        }
        Ok(data)
    })();
    match result {
        Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn role_create(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "roles.manage") {
        return app_error(status, error).into_response();
    }
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let permissions = body
        .get("permissionIds")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if name.is_empty() || name.len() > 100 || description.len() > 500 || permissions.is_empty() {
        return app_error(
            StatusCode::BAD_REQUEST,
            "Role name and at least one permission are required.",
        )
        .into_response();
    }
    let db = state.db.lock().unwrap();
    let now = chrono_like_now();
    let role_id = db.query_row("INSERT INTO roles (name, description, is_system, created_at) VALUES (?1, ?2, 0, ?3) RETURNING id", params![name, description, now], |row| row.get::<_, i64>(0));
    let role_id = match role_id {
        Ok(id) => id,
        Err(error) if error.to_string().contains("UNIQUE") => {
            return app_error(StatusCode::CONFLICT, "Role already exists").into_response()
        }
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    for permission_id in permissions.iter().filter_map(Value::as_i64) {
        if let Err(error) = db.execute(
            "INSERT INTO role_permissions (role_id, permission_id) VALUES (?1, ?2)",
            params![role_id, permission_id],
        ) {
            return app_error(StatusCode::BAD_REQUEST, error.to_string()).into_response();
        }
    }
    (StatusCode::CREATED, Json(json!({ "data": { "id": role_id, "name": name, "description": description, "isSystem": false, "createdAt": now } }))).into_response()
}

async fn role_get(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(role_id): AxumPath<i64>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "permissions.view") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let role = db.query_row(
        "SELECT id, name, description, is_system, created_at FROM roles WHERE id = ?1",
        [role_id],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, String>(4)?,
            ))
        },
    );
    let (id, name, description, is_system, created_at) = match role {
        Ok(role) => role,
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            return app_error(StatusCode::NOT_FOUND, "Role not found").into_response()
        }
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    let mut statement = match db.prepare("SELECT p.id, p.code, p.name, p.description FROM permissions p JOIN role_permissions rp ON rp.permission_id = p.id WHERE rp.role_id = ?1") {
        Ok(statement) => statement,
        Err(error) => return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    };
    let permissions = statement.query_map([id], |row| Ok(json!({ "id": row.get::<_, i64>(0)?, "code": row.get::<_, String>(1)?, "name": row.get::<_, String>(2)?, "description": row.get::<_, String>(3)? })))
        .and_then(|rows| rows.collect::<Result<Vec<_>, _>>());
    match permissions {
        Ok(permissions) => (StatusCode::OK, Json(json!({ "data": { "id": id, "name": name, "description": description, "isSystem": is_system, "createdAt": created_at, "permissions": permissions } }))).into_response(),
        Err(error) => app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn role_update(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(role_id): AxumPath<i64>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "roles.manage") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let exists = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM roles WHERE id = ?1)",
            [role_id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false);
    if !exists {
        return app_error(StatusCode::NOT_FOUND, "Role not found").into_response();
    }
    let name = body.get("name").and_then(Value::as_str);
    let description = body.get("description").and_then(Value::as_str);
    let now_name = match name {
        Some(name) if !name.trim().is_empty() && name.len() <= 100 => Some(name.trim()),
        Some(_) => {
            return app_error(StatusCode::BAD_REQUEST, "Role name is invalid.").into_response()
        }
        None => None,
    };
    if now_name.is_some() || description.is_some() {
        let result = db.execute("UPDATE roles SET name = COALESCE(?1, name), description = COALESCE(?2, description) WHERE id = ?3", params![now_name, description, role_id]);
        if let Err(error) = result {
            if error.to_string().contains("UNIQUE") {
                return app_error(StatusCode::CONFLICT, "Role name already taken").into_response();
            }
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    }
    if let Some(permissions) = body.get("permissionIds").and_then(Value::as_array) {
        if permissions.is_empty() {
            return app_error(StatusCode::BAD_REQUEST, "Select at least one permission.")
                .into_response();
        }
        let _ = db.execute("DELETE FROM role_permissions WHERE role_id = ?1", [role_id]);
        for permission_id in permissions.iter().filter_map(Value::as_i64) {
            if let Err(error) = db.execute(
                "INSERT INTO role_permissions (role_id, permission_id) VALUES (?1, ?2)",
                params![role_id, permission_id],
            ) {
                return app_error(StatusCode::BAD_REQUEST, error.to_string()).into_response();
            }
        }
    }
    (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response()
}

async fn role_delete(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(role_id): AxumPath<i64>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "roles.manage") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let system_role = db
        .query_row(
            "SELECT is_system FROM roles WHERE id = ?1",
            [role_id],
            |row| row.get::<_, bool>(0),
        )
        .optional();
    match system_role {
        Ok(None) => app_error(StatusCode::NOT_FOUND, "Role not found").into_response(),
        Ok(Some(true)) => {
            app_error(StatusCode::FORBIDDEN, "Cannot delete a system role").into_response()
        }
        Ok(Some(false)) => match db.execute("DELETE FROM roles WHERE id = ?1", [role_id]) {
            Ok(_) => (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response(),
            Err(error) => app_error(StatusCode::CONFLICT, error.to_string()).into_response(),
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn users_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "users.read") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let mut statement = match db.prepare(
        "SELECT u.id, u.email, u.name, u.role_id, u.is_active, u.created_at, u.avatar_url, r.name FROM users u JOIN roles r ON r.id = u.role_id ORDER BY u.created_at DESC",
    ) {
        Ok(statement) => statement,
        Err(error) => return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    };
    let rows = statement.query_map([], |row| Ok(json!({
        "id": row.get::<_, String>(0)?, "email": row.get::<_, String>(1)?, "name": row.get::<_, String>(2)?,
        "roleId": row.get::<_, i64>(3)?, "isActive": row.get::<_, bool>(4)?, "createdAt": row.get::<_, String>(5)?,
        "avatarUrl": row.get::<_, Option<String>>(6)?, "role": { "name": row.get::<_, String>(7)? },
    })));
    match rows {
        Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
            Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn user_assign_role(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(user_id): AxumPath<String>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "roles.assign") {
        return app_error(status, error).into_response();
    }
    let role_id = body
        .get("roleId")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let db = state.db.lock().unwrap();
    let role_exists = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM roles WHERE id = ?1)",
            [role_id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false);
    if !role_exists {
        return app_error(StatusCode::NOT_FOUND, "Role not found").into_response();
    }
    match db.execute(
        "UPDATE users SET role_id = ?1 WHERE id = ?2",
        params![role_id, user_id],
    ) {
        Ok(0) => app_error(StatusCode::NOT_FOUND, "User not found").into_response(),
        Ok(_) => (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn user_update(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(user_id): AxumPath<String>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "users.manage") {
        return app_error(status, error).into_response();
    }
    let name = body.get("name").and_then(Value::as_str);
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_lowercase);
    let is_active = body.get("isActive").and_then(Value::as_bool);
    if name.is_some_and(|name| name.trim().is_empty() || name.len() > 200)
        || email.as_deref().is_some_and(|email| !email.contains('@'))
    {
        return app_error(StatusCode::BAD_REQUEST, "User name or email is invalid.")
            .into_response();
    }
    let db = state.db.lock().unwrap();
    match db.execute("UPDATE users SET name = COALESCE(?1, name), email = COALESCE(?2, email), is_active = COALESCE(?3, is_active) WHERE id = ?4", params![name, email, is_active, user_id]) {
        Ok(0) => app_error(StatusCode::NOT_FOUND, "User not found").into_response(),
        Ok(_) => (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response(),
        Err(error) if error.to_string().contains("UNIQUE") => app_error(StatusCode::CONFLICT, "Email is already in use").into_response(),
        Err(error) => app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn user_delete(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(user_id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "users.manage") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    if let Err(error) = db.execute("DELETE FROM invites WHERE created_by = ?1", [&user_id]) {
        return app_error(StatusCode::CONFLICT, error.to_string()).into_response();
    }
    match db.execute("DELETE FROM users WHERE id = ?1", [&user_id]) {
        Ok(0) => app_error(StatusCode::NOT_FOUND, "User not found").into_response(),
        Ok(_) => (StatusCode::OK, Json(json!({ "data": { "success": true } }))).into_response(),
        Err(error) => app_error(StatusCode::CONFLICT, error.to_string()).into_response(),
    }
}

async fn connections_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    let user_id = match require_permission(&headers, &state, "connections.read") {
        Ok(id) => id,
        Err((status, error)) => return app_error(status, error).into_response(),
    };
    let db = state.db.lock().unwrap();
    let can_see_all = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM users u JOIN role_permissions rp ON rp.role_id = u.role_id JOIN permissions p ON p.id = rp.permission_id WHERE u.id = ?1 AND u.is_active = 1 AND p.code = 'connections.manage_access')",
        [&user_id], |row| row.get::<_, bool>(0),
    ).unwrap_or(false);
    let query = if can_see_all {
        "SELECT id, name, type, created_by, created_at, updated_at FROM connections ORDER BY created_at DESC"
    } else {
        "SELECT c.id, c.name, c.type, c.created_by, c.created_at, c.updated_at FROM connections c WHERE EXISTS (SELECT 1 FROM connection_access a JOIN users u ON u.role_id = a.role_id WHERE a.connection_id = c.id AND u.id = ?1) OR EXISTS (SELECT 1 FROM connection_access a JOIN team_members tm ON tm.team_id = a.team_id WHERE a.connection_id = c.id AND tm.user_id = ?1) OR EXISTS (SELECT 1 FROM connection_access a WHERE a.connection_id = c.id AND a.user_id = ?1) ORDER BY c.created_at DESC"
    };
    let mut statement = match db.prepare(query) {
        Ok(statement) => statement,
        Err(error) => {
            return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    };
    let rows = if can_see_all {
        statement.query_map([], connection_json)
    } else {
        statement.query_map([user_id], connection_json)
    };
    match rows {
        Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
            Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

fn connection_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, String>(0)?, "name": row.get::<_, String>(1)?, "type": row.get::<_, String>(2)?,
        "createdBy": row.get::<_, String>(3)?, "createdAt": row.get::<_, String>(4)?, "updatedAt": row.get::<_, String>(5)?,
    }))
}
async fn query_logs_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "query_logs.view") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let mut statement = match db.prepare("SELECT q.id, q.connection_id, c.name, q.user_id, u.name, q.query, q.duration, q.executed_at FROM query_logs q JOIN connections c ON c.id = q.connection_id JOIN users u ON u.id = q.user_id ORDER BY q.id DESC LIMIT 500") { Ok(statement) => statement, Err(error) => return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response() };
    let rows = statement.query_map([], |row| Ok(json!({ "id": row.get::<_, i64>(0)?, "connectionId": row.get::<_, String>(1)?, "connectionName": row.get::<_, String>(2)?, "userId": row.get::<_, String>(3)?, "userName": row.get::<_, String>(4)?, "query": row.get::<_, String>(5)?, "duration": row.get::<_, i64>(6)?, "executedAt": row.get::<_, String>(7)? })));
    match rows {
        Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
            Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn audit_logs_list(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "audit_logs.view") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    let mut statement = match db.prepare("SELECT id, ts, method, url, status, req_headers, res_body, duration, user_id FROM audit_logs ORDER BY ts DESC LIMIT 1000") { Ok(statement) => statement, Err(error) => return app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response() };
    let rows = statement.query_map([], |row| Ok(json!({ "id": row.get::<_, i64>(0)?, "ts": row.get::<_, i64>(1)?, "method": row.get::<_, String>(2)?, "url": row.get::<_, String>(3)?, "status": row.get::<_, i64>(4)?, "reqHeaders": row.get::<_, Option<String>>(5)?, "resBody": row.get::<_, Option<String>>(6)?, "duration": row.get::<_, Option<i64>>(7)?, "userId": row.get::<_, Option<String>>(8)? })));
    match rows {
        Ok(rows) => match rows.collect::<Result<Vec<_>, _>>() {
            Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))).into_response(),
            Err(error) => {
                app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
            }
        },
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_decode(value: &str) -> Result<Vec<u8>, String> {
    if value.len() % 2 != 0 {
        return Err("Invalid encrypted workspace setting".into());
    }
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16)
                .map_err(|_| "Invalid encrypted workspace setting".to_string())
        })
        .collect()
}

async fn connection_delete(
    State(state): State<ApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Err((status, error)) = require_permission(&headers, &state, "connections.delete") {
        return app_error(status, error).into_response();
    }
    let db = state.db.lock().unwrap();
    match db.execute("DELETE FROM connections WHERE id = ?1", [&id]) {
        Ok(0) => app_error(StatusCode::NOT_FOUND, "Connection not found").into_response(),
        Ok(_) => (StatusCode::OK, Json(json!({ "success": true }))).into_response(),
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn auth_me(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    let user_id = match token_user_id(&headers, &state) {
        Ok(id) => id,
        Err(status) => {
            return app_error(status, "Invalid or expired workspace token.").into_response()
        }
    };
    let db = state.db.lock().unwrap();
    let user = (|| -> rusqlite::Result<Value> {
        let user = db.query_row(
            "SELECT u.id, u.email, u.name, r.id, r.name, r.description, u.avatar_url FROM users u JOIN roles r ON r.id = u.role_id WHERE u.id = ?1 AND u.is_active = 1",
            [&user_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?, row.get::<_, String>(4)?, row.get::<_, String>(5)?, row.get::<_, Option<String>>(6)?)),
        )?;
        let mut statement = db.prepare("SELECT p.id, p.code, p.name, p.description FROM permissions p JOIN role_permissions rp ON rp.permission_id = p.id WHERE rp.role_id = ?1 ORDER BY p.id")?;
        let permissions = statement
            .query_map([user.3], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?, "code": row.get::<_, String>(1)?,
                    "name": row.get::<_, String>(2)?, "description": row.get::<_, String>(3)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({
            "id": user.0, "email": user.1, "name": user.2,
            "role": { "id": user.3, "name": user.4, "description": user.5 },
            "avatarUrl": user.6, "permissions": permissions,
        }))
    })();
    match user {
        Ok(value) => (StatusCode::OK, Json(json!({ "data": value }))).into_response(),
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            app_error(StatusCode::UNAUTHORIZED, "User is not active.").into_response()
        }
        Err(error) => {
            app_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
        }
    }
}

async fn studio_info(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(status) = token_user_id(&headers, &state) {
        return app_error(status, "Invalid or expired workspace token.").into_response();
    }
    (
        StatusCode::OK,
        Json(json!({ "data": { "name": state.name, "userCount": 1 } })),
    )
        .into_response()
}

fn chrono_like_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn random_hex(length: usize) -> String {
    let mut bytes = vec![0u8; length];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

fn base32_decode(value: &str) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u8;
    for character in value.chars().filter(|character| *character != '=') {
        let digit = match character.to_ascii_uppercase() {
            'A'..='Z' => character.to_ascii_uppercase() as u8 - b'A',
            '2'..='7' => character as u8 - b'2' + 26,
            _ => return None,
        };
        buffer = (buffer << 5) | digit as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
        }
    }
    Some(output)
}

fn verify_totp(secret: &str, supplied: &str) -> bool {
    if supplied.len() != 6 || !supplied.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Some(secret) = base32_decode(secret) else {
        return false;
    };
    let counter = (unix_time() as i64) / 30;
    (-1..=1).any(|offset| {
        let step = counter + offset;
        if step < 0 {
            return false;
        }
        let Ok(mut mac) = <Hmac<Sha1> as Mac>::new_from_slice(&secret) else {
            return false;
        };
        mac.update(&(step as u64).to_be_bytes());
        let digest = mac.finalize().into_bytes();
        let offset = (digest[digest.len() - 1] & 0x0f) as usize;
        let number = (u32::from(digest[offset] & 0x7f) << 24)
            | (u32::from(digest[offset + 1]) << 16)
            | (u32::from(digest[offset + 2]) << 8)
            | u32::from(digest[offset + 3]);
        format!("{:06}", number % 1_000_000) == supplied
    })
}

pub(super) fn uuid_like() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

// Provision before binding the API. There is deliberately no HTTP setup route.
pub(super) fn provision(
    state: &ApiState,
    email: &str,
    password: String,
) -> anyhow::Result<(String, String)> {
    let password_hash = hash(password, DEFAULT_COST)?;
    let mut db = state.db.lock().unwrap();
    let tx = db.transaction()?;
    let now = chrono_like_now();
    seed_defaults(&tx, &now).map_err(anyhow::Error::msg)?;
    let user = uuid_like();
    tx.execute(
        "INSERT INTO users (id,email,name,role_id,is_active,password_hash,created_at)
        VALUES (?1,?2,'Admin',(SELECT id FROM roles WHERE name='admin'),1,?3,?4)",
        params![user, email, password_hash, now],
    )?;
    tx.execute(
        "INSERT INTO rexadb_studio_settings (key,value) VALUES ('server_name',?1)",
        [&state.name],
    )?;
    let iat = unix_time();
    let token = encode(
        &Header::default(),
        &Claims {
            sub: user.clone(),
            iat,
            exp: iat + 30 * 24 * 3600,
            purpose: None,
        },
        &EncodingKey::from_secret(&state.jwt_secret),
    )?;
    tx.commit()?;
    Ok((user, token))
}
