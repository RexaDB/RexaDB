use super::data::{list, Row};
use anyhow::Result;
use rexa_store::Store;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Default)]
pub struct Inventory {
    pub local: HashMap<i64, (Uuid, i64, bool)>,
    pub here: HashSet<Uuid>,
    pub cloud: HashSet<Uuid>,
    pub unknown: usize,
}

impl Inventory {
    pub fn read(owner: &str, rows: &[Row]) -> Result<Self> {
        let mut inventory = Self::default();
        for (id, key, revision, saved) in Store::open()?.sync_inventory(owner)? {
            let uid = Uuid::parse_str(&key)?;
            inventory.local.insert(id, (uid, revision, saved));
            inventory.here.insert(uid);
        }
        for row in rows {
            if row.ids.is_empty() {
                inventory.unknown += 1;
            }
            inventory.cloud.extend(row.ids.iter().copied());
        }
        Ok(inventory)
    }

    pub fn counts(&self) -> (usize, usize) {
        let pending = self
            .local
            .values()
            .filter(|(id, _, saved)| !saved || !self.cloud.contains(id))
            .count();
        (pending, self.cloud.difference(&self.here).count())
    }

    pub fn summary(&self) -> String {
        let (up, down) = self.counts();
        let mut parts = vec![];
        if up > 0 {
            parts.push(format!("{up} to back up"));
        }
        if down > 0 {
            parts.push(format!("{down} to restore"));
        }
        if self.unknown > 0 {
            parts.push(format!("{} to unlock", self.unknown));
        }
        if parts.is_empty() {
            return "Up to date".into();
        }
        parts.join(" · ")
    }
}

pub async fn check_sync() -> Result<Option<(bool, String)>> {
    let Some(user) = crate::cloud_auth::signed_in_user() else {
        return Ok(None);
    };
    if crate::persist::local_get(crate::profile::LOCAL_MODE_KEY).as_deref() == Some("1") {
        return Ok(None);
    }
    let rows = list(&user.id).await?;
    let inv = Inventory::read(&user.id, &rows)?;
    Ok(Some((
        inv.counts() == (0, 0) && inv.unknown == 0,
        inv.summary(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_directions_and_duplicates() {
        let mut i = Inventory::default();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        i.local.insert(1, (a, 0, false));
        i.here.insert(a);
        i.cloud.extend([b, b]);
        assert_eq!(i.counts(), (1, 1));
        i.cloud.insert(a);
        assert_eq!(i.counts(), (1, 1));
        i.local.insert(1, (a, 1, true));
        assert_eq!(i.counts(), (0, 1));
        i.here.insert(b);
        assert_eq!(i.summary(), "Up to date");
        i.unknown = 1;
        assert_ne!(i.summary(), "Up to date");
        i.cloud.remove(&a);
        assert_eq!(i.counts(), (1, 0));
    }
}
