//! Sticky roles: remembers which roles a member held when they leave a space
//! and restores them if they rejoin within 30 days (Carl-bot's reassigned roles).
//!
//! Stored in a small JSON file next to the bot, one entry per space and DID.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Carl-bot keeps reassigned roles for 30 days; we match that.
pub const RETENTION_SECS: u64 = 30 * 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    roles: Vec<String>,
    left_at: u64,
}

#[derive(Debug)]
pub struct StickyRoles {
    path: PathBuf,
    entries: BTreeMap<String, Entry>,
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn key(space: &str, did: &str) -> String {
    format!("{space}|{did}")
}

impl StickyRoles {
    /// Loads the store; a missing file is an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let entries = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("could not parse sticky roles file {}", path.display()))?,
            Ok(_) => BTreeMap::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    /// Roles saved for a member who left, excluding expired entries and blacklisted roles.
    pub fn roles_for(
        &self,
        space: &str,
        did: &str,
        now_secs: u64,
        blacklist: &HashSet<String>,
    ) -> Vec<String> {
        let Some(entry) = self.entries.get(&key(space, did)) else {
            return Vec::new();
        };
        if now_secs.saturating_sub(entry.left_at) > RETENTION_SECS {
            return Vec::new();
        }
        entry
            .roles
            .iter()
            .filter(|r| !blacklist.contains(*r))
            .cloned()
            .collect()
    }

    /// Remembers a leaving member's roles, filtering the blacklist and expired entries.
    pub fn remember(
        &mut self,
        space: &str,
        did: &str,
        roles: &[String],
        now_secs: u64,
        blacklist: &HashSet<String>,
    ) -> Result<()> {
        self.prune(now_secs);
        let kept: Vec<String> = roles
            .iter()
            .filter(|r| !blacklist.contains(*r))
            .cloned()
            .collect();
        if kept.is_empty() {
            self.entries.remove(&key(space, did));
        } else {
            self.entries.insert(
                key(space, did),
                Entry {
                    roles: kept,
                    left_at: now_secs,
                },
            );
        }
        self.save()
    }

    /// Drops a stored entry once the member has rejoined.
    pub fn forget(&mut self, space: &str, did: &str) -> Result<()> {
        if self.entries.remove(&key(space, did)).is_some() {
            self.save()?;
        }
        Ok(())
    }

    /// Removes entries older than 30 days.
    pub fn prune(&mut self, now_secs: u64) {
        self.entries
            .retain(|_, e| now_secs.saturating_sub(e.left_at) <= RETENTION_SECS);
    }

    fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(&self.entries)?;
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, text).with_context(|| format!("could not write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("could not replace {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clyde-sticky-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("sticky.json")
    }

    #[test]
    fn roles_round_trip_and_forget_removes_them() {
        let path = temp_path("roundtrip");
        let _ = std::fs::remove_file(&path);
        let mut s = StickyRoles::load(&path).unwrap();
        let blacklist = HashSet::new();
        s.remember(
            "did:plc:s",
            "did:plc:a",
            &["r1".into(), "r2".into()],
            100,
            &blacklist,
        )
        .unwrap();
        let loaded = StickyRoles::load(&path).unwrap();
        assert_eq!(
            loaded.roles_for("did:plc:s", "did:plc:a", 200, &blacklist),
            vec!["r1", "r2"]
        );
        let mut loaded = loaded;
        loaded.forget("did:plc:s", "did:plc:a").unwrap();
        assert!(StickyRoles::load(&path)
            .unwrap()
            .roles_for("did:plc:s", "did:plc:a", 200, &blacklist)
            .is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn blacklisted_roles_are_not_saved_or_returned() {
        let path = temp_path("blacklist");
        let _ = std::fs::remove_file(&path);
        let mut s = StickyRoles::load(&path).unwrap();
        let mut blacklist = HashSet::new();
        blacklist.insert("admin".to_string());
        s.remember(
            "did:plc:s",
            "did:plc:a",
            &["admin".into(), "member".into()],
            10,
            &blacklist,
        )
        .unwrap();
        assert_eq!(
            s.roles_for("did:plc:s", "did:plc:a", 20, &blacklist),
            vec!["member"]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn entries_expire_after_thirty_days() {
        let path = temp_path("expiry");
        let _ = std::fs::remove_file(&path);
        let mut s = StickyRoles::load(&path).unwrap();
        let blacklist = HashSet::new();
        s.remember("did:plc:s", "did:plc:a", &["r1".into()], 1_000, &blacklist)
            .unwrap();
        assert!(!s
            .roles_for("did:plc:s", "did:plc:a", 1_000 + RETENTION_SECS, &blacklist)
            .is_empty());
        assert!(s
            .roles_for(
                "did:plc:s",
                "did:plc:a",
                1_000 + RETENTION_SECS + 1,
                &blacklist
            )
            .is_empty());
        let _ = std::fs::remove_file(&path);
    }
}
