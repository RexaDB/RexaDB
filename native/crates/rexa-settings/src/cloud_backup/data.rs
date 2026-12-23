use crate::cloud_auth::{backend, backup_token};
use anyhow::{anyhow, bail, ensure, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rexa_store::{ConnectionDraft, ConnectionRow, CredentialStorageMode, Store, Vault};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{num::NonZeroU32, time::Duration};
use zeroize::Zeroizing;

const PREFIX: &str = "rexadb:v1:";
const FAIL: &str = "Unable to unlock this backup. Check your passphrase.";
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_id: Option<uuid::Uuid>,
    pub name: String,
    pub connection_string: String,
    pub connection_type: Option<String>,
    host: Option<String>,
    port: Option<String>,
    database: Option<String>,
    username: Option<String>,
    password: Option<String>,
    auth_token: Option<String>,
    ssl_mode: Option<String>,
    color: Option<String>,
    group: Option<String>,
    is_favorite: Option<bool>,
    tags: Option<Vec<String>>,
    groups: Option<Vec<String>>,
    icon: Option<String>,
}
impl Item {
    fn capture(row: ConnectionRow, vault: Option<&Vault>) -> Result<Self> {
        let c = row.conn;
        let creds = rexa_store::resolve_credentials(&c, vault)
            .map_err(|_| anyhow!("Unlock the local vault or keychain before saving."))?;
        ensure!(
            !creds.connection_string.is_empty()
                && !creds.connection_string.starts_with("workspace:"),
            "Choose local connections only."
        );
        Ok(Self {
            sync_id: None,
            name: c.name,
            connection_string: creds.connection_string,
            connection_type: Some(c.kind),
            host: c.host,
            port: c.port,
            database: c.database,
            username: c.username,
            password: creds.password,
            auth_token: creds.auth_token,
            ssl_mode: row.ssl_mode,
            color: c.color,
            group: c.group,
            is_favorite: Some(c.is_favorite),
            tags: Some(c.tags),
            groups: Some(row.groups),
            icon: c.icon,
        })
    }
    fn draft(self) -> ConnectionDraft {
        ConnectionDraft {
            name: Some(self.name),
            connection_string: Some(self.connection_string),
            connection_type: self.connection_type,
            host: self.host,
            port: self.port,
            database: self.database,
            username: self.username,
            password: Some(self.password),
            auth_token: Some(self.auth_token),
            ssl_mode: self.ssl_mode,
            color: Some(self.color),
            is_favorite: self.is_favorite,
            tags: self.tags,
            groups: self.groups.or_else(|| self.group.map(|g| vec![g])),
            icon: Some(self.icon),
            ..Default::default()
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    owner: String,
    name: String,
    items: Vec<Item>,
}
#[derive(Deserialize, Clone)]
pub struct Row {
    #[serde(rename = "sync_ids")]
    pub raw_ids: Option<Vec<uuid::Uuid>>,
    #[serde(skip)]
    pub ids: Vec<uuid::Uuid>,
    pub id: String,
    pub updated_at: String,
}
#[derive(Deserialize)]
struct Envelope {
    name: String,
    encrypted_connection: String,
    iv: String,
    salt: String,
}

// Same WebCrypto envelope as lib/crypto/cloud-backup.ts.
fn key(pass: &str, salt: &[u8], rounds: u32) -> Result<aead::LessSafeKey> {
    let mut raw = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(rounds).unwrap(),
        salt,
        pass.as_bytes(),
        raw.as_mut(),
    );
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, raw.as_ref()).map_err(|_| anyhow!(FAIL))?,
    ))
}
fn seal(owner: &str, pass: &str, items: Vec<Item>) -> Result<Value> {
    ensure!(
        !owner.is_empty() && !items.is_empty() && pass.trim().chars().count() >= 12,
        "Choose a connection and use at least 12 characters."
    );
    let name = format!("{PREFIX}{}", uuid::Uuid::new_v4());
    let mut salt = [0; 16];
    let mut iv = [0; 12];
    let rng = SystemRandom::new();
    rng.fill(&mut salt)
        .and_then(|_| rng.fill(&mut iv))
        .map_err(|_| anyhow!("Could not generate encryption randomness."))?;
    let mut bytes = Zeroizing::new(serde_json::to_vec(&Snapshot {
        owner: owner.into(),
        name: name.clone(),
        items,
    })?);
    key(pass, &salt, 600_000)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(iv),
            aead::Aad::empty(),
            &mut *bytes,
        )
        .map_err(|_| anyhow!("Encryption failed."))?;
    Ok(
        json!({"p_name":name,"p_encrypted_connection":B64.encode(&*bytes),"p_iv":B64.encode(iv),"p_salt":B64.encode(salt),"p_sort_order":0}),
    )
}
fn unlock(owner: &str, pass: &str, row: Envelope) -> Result<Vec<Item>> {
    let modern = row.name.starts_with(PREFIX);
    let salt = B64.decode(row.salt)?;
    ensure!(salt.len() == 16, FAIL);
    let nonce =
        aead::Nonce::try_assume_unique_for_key(&B64.decode(row.iv)?).map_err(|_| anyhow!(FAIL))?;
    let mut bytes = Zeroizing::new(B64.decode(row.encrypted_connection)?);
    let raw = key(pass, &salt, if modern { 600_000 } else { 250_000 })?
        .open_in_place(nonce, aead::Aad::empty(), &mut bytes)
        .map_err(|_| anyhow!(FAIL))?;
    if !modern {
        let url = std::str::from_utf8(raw)?;
        let kind = url.split(':').next().unwrap_or("postgresql");
        return Ok(vec![serde_json::from_value(
            json!({"name":row.name,"connectionString":url,"connectionType":kind}),
        )?]);
    }
    let snapshot: Snapshot = serde_json::from_slice(raw)?;
    ensure!(
        snapshot.owner == owner && snapshot.name == row.name && !snapshot.items.is_empty(),
        FAIL
    );
    Ok(snapshot.items)
}
async fn request(owner: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let url = format!("{}/{path}", backend());
    let mut retried = false;
    let (status, bytes) = loop {
        let token = backup_token(owner).await?;
        let req = match &body {
            Some(data) => client.post(&url).json(data),
            None => client.get(&url),
        };
        let res = req
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| anyhow!("Could not reach cloud storage. Check your network."))?;
        let status = res.status();
        let bytes = res.bytes().await?;
        // A newly verified session can reach the API before its identity is
        // visible. Recheck the account and refresh once. Reuse the sealed
        // name and bytes so the unique (user_id, name) upsert stays idempotent.
        if !retried && path != "rpc/delete_cloud_connection" && matches!(status.as_u16(), 400 | 401)
        {
            retried = true;
            tokio::time::sleep(Duration::from_millis(650)).await;
            continue;
        }
        break (status, bytes);
    };
    if !status.is_success() {
        if status.as_u16() == 401 {
            bail!("Session expired. Sign in again.")
        }
        let error = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
        let code = error["code"]
            .as_str()
            .filter(|s| s.len() <= 12 && s.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("unknown");
        if error["message"] == "Missing user id" {
            bail!("Neon could not verify this account. Sign in again.");
        }
        let operation = match path {
            "rpc/save_indexed_snapshot" => "save",
            "rpc/delete_cloud_connection" => "delete",
            _ => "load",
        };
        bail!(
            "Could not {operation} cloud backup (HTTP {}, {code}).",
            status.as_u16()
        )
    }
    if bytes.is_empty() {
        Ok(Value::Null)
    } else {
        Ok(serde_json::from_slice(&bytes)?)
    }
}
pub async fn list(owner: &str) -> Result<Vec<Row>> {
    let uid = uuid::Uuid::parse_str(owner)?;
    let mut rows = Vec::new();
    loop {
        let path=format!("cloud_connections?select=id,updated_at,sync_ids&user_id=eq.{uid}&order=updated_at.desc,id.desc&limit=100&offset={}",rows.len());
        let mut page: Vec<Row> = serde_json::from_value(request(owner, &path, None).await?)?;
        let done = page.len() < 100;
        for row in &mut page {
            row.ids = row.raw_ids.take().unwrap_or_default();
            if row.ids.is_empty() {
                row.ids = Store::open()?
                    .setting(&format!("sync-legacy:{uid}:{}", row.id))?
                    .and_then(|v| serde_json::from_str(&v).ok())
                    .unwrap_or_default();
            }
        }
        rows.extend(page);
        if done {
            break;
        }
    }
    Ok(rows)
}
pub async fn save(
    owner: &str,
    pass: &str,
    rows: Vec<ConnectionRow>,
    vault: Option<&Vault>,
) -> Result<()> {
    let ids: Vec<_> = rows.into_iter().map(|r| r.conn.id).collect();
    let mut links = vec![];
    let mut items = vec![];
    for (row,key,revision) in Store::open()?.snapshot_rows(owner,&ids)? {
        let local = row.conn.id;
        let id = uuid::Uuid::parse_str(&key)?;
        let mut item = Item::capture(row, vault)?;
        item.sync_id = Some(id);
        links.push((local, id, revision));
        items.push(item);
    }
    upload(owner, pass, items).await?;
    let store = Store::open()?;
    for (local, id, revision) in links {
        store.mark_synced(owner, local, &id.simple().to_string(), revision)?;
    }
    Ok(())
}

async fn upload(owner: &str, pass: &str, items: Vec<Item>) -> Result<uuid::Uuid> {
    let mut items = items;
    let ids: Vec<_> = items
        .iter_mut()
        .map(|item| *item.sync_id.get_or_insert_with(uuid::Uuid::new_v4))
        .collect();
    let mut payload = seal(owner, pass, items)?;
    payload["p_sync_ids"] = json!(ids);
    let id = request(owner, "rpc/save_indexed_snapshot", Some(payload)).await?;
    Ok(serde_json::from_value(id)?)
}
pub async fn preview(owner: &str, pass: &str, id: uuid::Uuid) -> Result<Vec<Item>> {
    let uid = uuid::Uuid::parse_str(owner)?;
    let mut rows:Vec<Envelope>=serde_json::from_value(request(owner,&format!("cloud_connections?select=name,encrypted_connection,iv,salt&id=eq.{id}&user_id=eq.{uid}"),None).await?)?;
    let mut items = unlock(
        owner,
        pass,
        rows.pop()
            .ok_or_else(|| anyhow!("Backup no longer available."))?,
    )
    .map_err(|_| anyhow!(FAIL))?;
    if items.iter().all(|i| i.sync_id.is_none()) {
        let store = Store::open()?;
        let key = format!("sync-legacy:{uid}:{id}");
        let mut ids: Vec<uuid::Uuid> = store
            .setting(&key)?
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        if ids.len() != items.len() {
            ids = items.iter().map(|_| uuid::Uuid::new_v4()).collect();
            store.set_setting(&key, &serde_json::to_string(&ids)?)?;
        }
        for (item, id) in items.iter_mut().zip(ids) {
            item.sync_id = Some(id);
        }
    }
    Ok(items)
}
pub async fn delete(owner: &str, id: uuid::Uuid) -> Result<()> {
    request(
        owner,
        "rpc/delete_cloud_connection",
        Some(json!({"p_id":id})),
    )
    .await?;
    Ok(())
}
pub async fn restore(owner: &str, items: Vec<Item>, vault: Option<&Vault>) -> Result<usize> {
    backup_token(owner).await?;
    let store = Store::open()?;
    match CredentialStorageMode::current(&store) {
        CredentialStorageMode::Plaintext => {
            bail!("Choose Keychain or Vault in Security settings before restoring.")
        }
        CredentialStorageMode::Vault if vault.is_none() => {
            bail!("Unlock your local vault before restoring.")
        }
        _ => (),
    }
    let mut names: std::collections::HashSet<_> = store
        .connection_rows()?
        .into_iter()
        .map(|r| r.conn.name)
        .collect();
    let mut here = super::index::Inventory::read(owner, &[])?.here;
    let mut count = 0;
    for mut item in items {
        let id = item
            .sync_id
            .ok_or_else(|| anyhow!("Invalid connection index"))?;
        if !here.insert(id) {
            continue;
        }
        let original = item.name.clone();
        let mut suffix = 1;
        while !names.insert(item.name.clone()) {
            item.name = format!("{original} (restored {suffix})");
            suffix += 1;
        }
        let draft = item.draft();
        store.ensure_restore_groups(draft.groups.as_deref().unwrap_or_default())?;
        let local = store
            .create_connection_with_vault(draft, vault)
            .map_err(|_| anyhow!("Restored {count}. Check local credential storage and retry."))?;
        store.link_restored(owner, local, &id.simple().to_string())?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PASS: &str = "example phrase";
    fn envelope(payload: &Value) -> Envelope {
        serde_json::from_value(json!({"name":payload["p_name"],"encrypted_connection":payload["p_encrypted_connection"],"iv":payload["p_iv"],"salt":payload["p_salt"]})).unwrap()
    }
    #[test]
    fn webcrypto_interop() {
        // Fixture produced with the React client's WebCrypto implementation.
        let fixture:Value=serde_json::from_str(r#"{"p_name": "rexadb:v1:11ba0ecd-0f14-4568-818d-ef31fcf91787", "p_encrypted_connection": "gNIZQ3oyipB1yQh9qbOR++yAd4kNKLFHlh2ccVKo8N2q3dSXVSSFYzwlBMDdMnyl62L7YQ/apezL3QYclUPzXMaBb8dqlF1X/t364sqHkG9S1H5ojSJ/qEef5OcwNYAfQGkZdR5GNBcAYcdDckPn3276KNlAW3Lipsq/8HvdcyWgRmpd/pC4Mpddb9YaZIZ5OgnuIteXPlP4aOWgzO0nvzFiisRvKI3Vd+Wp3rs0kIir/t5JMvDcxUM0EuUJs/loBtFA2i35yFEBl9LWVajc7K4=", "p_iv": "xP0h/IFL1D4bq1Sy", "p_salt": "3Px3UISxMNwrxyHFq8C7dg==", "p_sort_order": 0}"#).unwrap();
        let draft = unlock("alice", PASS, envelope(&fixture))
            .unwrap()
            .pop()
            .unwrap()
            .draft();
        assert_eq!(draft.password.flatten().as_deref(), Some("db-secret"));
        assert_eq!(draft.auth_token.flatten().as_deref(), Some("token-example"));
        assert!(draft.credential_ref.is_none());
    }
    #[test]
    fn encrypted_round_trip() {
        let item:Item=serde_json::from_value(json!({"name":"private-name","connectionString":"postgres://private-host","password":"private-password","authToken":"private-token"})).unwrap();
        let data = seal("alice", PASS, vec![item]).unwrap();
        assert!(!data.to_string().contains("private-"));
        assert!(!data.to_string().contains(PASS));
        assert!(unlock("bob", PASS, envelope(&data)).is_err());
        assert!(unlock("alice", "other", envelope(&data)).is_err());
        let mut altered = envelope(&data);
        altered.name.push('x');
        assert!(unlock("alice", PASS, altered).is_err());
        let restored = unlock("alice", PASS, envelope(&data)).unwrap();
        assert_eq!(restored[0].name, "private-name");
        assert_eq!(restored[0].password.as_deref(), Some("private-password"));
    }

    #[test]
    #[ignore = "Uses the signed-in account and creates then deletes one synthetic snapshot"]
    fn live_neon_snapshot() -> Result<()> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let owner = crate::cloud_auth::signed_in_user()
                    .ok_or_else(|| anyhow!("Sign in first"))?
                    .id;
                list(&owner).await?;
                let items = (0..24)
                    .map(|i| {
                        serde_json::from_value(json!({
                            "name":format!("Synthetic {i}"),
                            "connectionString":"sqlite::memory:",
                            "authToken":"x".repeat(4096)
                        }))
                    })
                    .collect::<serde_json::Result<Vec<Item>>>()?;
                let id = upload(&owner, PASS, items).await?;
                let catalog = list(&owner).await;
                let wrong = preview(&owner, "incorrect phrase", id).await;
                let result = preview(&owner, PASS, id).await;
                delete(&owner, id).await?;
                let restored = result?;
                let rows = catalog?;
                let inventory = super::super::index::Inventory::read(&owner, &rows)?;
                let saved = rows
                    .iter()
                    .find(|r| r.id == id.to_string())
                    .ok_or_else(|| anyhow!("Missing snapshot"))?;
                ensure!(
                    saved.ids.len() == 24
                        && saved.ids.iter().all(|id| !inventory.here.contains(id)),
                    "Index mismatch"
                );
                ensure!(
                    wrong.is_err()
                        && restored
                            .iter()
                            .zip(&saved.ids)
                            .all(|(item, id)| item.sync_id == Some(*id)),
                    "Wrong key or ID check failed"
                );
                ensure!(
                    restored.len() == 24 && restored[23].name == "Synthetic 23",
                    "Preview mismatch"
                );
                Ok(())
            })
    }
}
