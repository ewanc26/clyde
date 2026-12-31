//! Starboard decisions and persistent message-to-starboard mappings.
//!
//! The decision logic is pure so threshold and update behaviour can be tested
//! without contacting Colibri.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_EMOJI: &str = "⭐";
pub const DEFAULT_THRESHOLD: u64 = 3;

/// What to do when a source message currently has `count` stars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    None,
    Post {
        count: u64,
    },
    Update {
        count: u64,
    },
    /// The echo is in an earlier starboard channel: replace it.
    Move {
        count: u64,
    },
    Remove,
}

/// Decides what to do when a source message has `count` stars. `existing` is
/// its starboard entry's last written count and channel, if there is one, and
/// `channel` is the starboard channel now set.
pub fn decide(
    count: u64,
    threshold: u64,
    existing: Option<(u64, &str)>,
    channel: &str,
) -> Decision {
    let threshold = threshold.max(1);
    match (count >= threshold, existing) {
        (true, None) => Decision::Post { count },
        (true, Some((_, old))) if old != channel => Decision::Move { count },
        (true, Some((old, _))) if old != count => Decision::Update { count },
        (true, Some(_)) => Decision::None,
        (false, Some(_)) => Decision::Remove,
        (false, None) => Decision::None,
    }
}

/// The text clyde posts in the starboard channel for a starred message.
pub fn entry_text(emoji: &str, count: u64, author: &str, channel: &str, text: &str) -> String {
    let where_ = channel
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(channel);
    format!("{emoji} {count} | {author} in {where_}\n{text}")
}

/// One source message echoed into a starboard channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub space: String,
    pub source_uri: String,
    pub source_channel: String,
    pub source_author: String,
    pub source_rkey: String,
    pub starboard_channel: String,
    pub starboard_rkey: String,
    pub starboard_created_at: String,
    pub count: u64,
    /// Earlier echoes a move could not delete, as (channel, record key). Kept
    /// so their stars are not echoed again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_behind: Vec<(String, String)>,
}

/// Persisted map from a source message to the message clyde posted for it.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Store {
    /// Loads the mappings; a missing file is an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let entries = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("could not parse starboard file {}", path.display()))?,
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    pub fn all(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, space: &str, source_uri: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.space == space && e.source_uri == source_uri)
    }

    /// Adds or replaces the entry for a source message.
    pub fn upsert(&mut self, entry: Entry) -> Result<()> {
        if entry.space.trim().is_empty()
            || entry.source_uri.trim().is_empty()
            || entry.starboard_rkey.trim().is_empty()
        {
            bail!("starboard entry is missing its space, source URI or starboard record key");
        }
        self.entries
            .retain(|e| !(e.space == entry.space && e.source_uri == entry.source_uri));
        self.entries.push(entry);
        self.entries
            .sort_by(|a, b| (&a.space, &a.source_uri).cmp(&(&b.space, &b.source_uri)));
        self.save()
    }

    /// Whether a message is one of the recorded echoes.
    pub fn is_echo(&self, space: &str, channel: &str, rkey: &str) -> bool {
        self.entries.iter().filter(|e| e.space == space).any(|e| {
            (e.starboard_channel == channel && e.starboard_rkey == rkey)
                || e.left_behind.iter().any(|(c, r)| c == channel && r == rkey)
        })
    }

    /// Removes the entry for a source message, returning it if present.
    pub fn remove(&mut self, space: &str, source_uri: &str) -> Result<Option<Entry>> {
        let Some(index) = self
            .entries
            .iter()
            .position(|e| e.space == space && e.source_uri == source_uri)
        else {
            return Ok(None);
        };
        let removed = self.entries.remove(index);
        self.save()?;
        Ok(Some(removed))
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

    #[test]
    fn threshold_decisions_post_update_remove_and_ignore() {
        assert_eq!(decide(2, 3, None, "b"), Decision::None);
        assert_eq!(decide(3, 3, None, "b"), Decision::Post { count: 3 });
        assert_eq!(decide(3, 3, Some((3, "b")), "b"), Decision::None);
        assert_eq!(
            decide(4, 3, Some((3, "b")), "b"),
            Decision::Update { count: 4 }
        );
        assert_eq!(decide(2, 3, Some((4, "b")), "b"), Decision::Remove);
        assert_eq!(decide(2, 3, Some((1, "b")), "b"), Decision::Remove);
        assert_eq!(decide(1, 0, None, "b"), Decision::Post { count: 1 });
    }

    #[test]
    fn an_echo_in_an_earlier_channel_is_moved_or_removed() {
        for count in [3, 4] {
            assert_eq!(
                decide(count, 3, Some((3, "a")), "b"),
                Decision::Move { count }
            );
        }
        assert_eq!(decide(2, 3, Some((3, "a")), "b"), Decision::Remove);
    }

    #[test]
    fn entry_text_shows_the_count_author_channel_and_source_text() {
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4general";
        let text = entry_text("⭐", 4, "did:plc:alice", channel, "hello world");
        assert_eq!(text, "⭐ 4 | did:plc:alice in 3n4general\nhello world");
    }

    #[test]
    fn store_persists_upserts_and_removes_entries() {
        let dir = std::env::temp_dir().join(format!("clyde-starboard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("starboard.json");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        assert!(store.all().is_empty());

        let entry = Entry {
            space: "did:plc:space".into(),
            source_uri: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a/did:plc:alice/social.colibri.beta.message/3n4msg".into(),
            source_channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a".into(),
            source_author: "did:plc:alice".into(),
            source_rkey: "3n4msg".into(),
            starboard_channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4sb".into(),
            starboard_rkey: "3n4star".into(),
            starboard_created_at: "2026-12-19T20:00:00Z".into(),
            count: 3,
            left_behind: Vec::new(),
        };
        store.upsert(entry.clone()).unwrap();
        let echo = store.all()[0].clone();
        assert!(store.is_echo(&echo.space, &echo.starboard_channel, &echo.starboard_rkey));
        assert!(!store.is_echo(&echo.space, "elsewhere", &echo.starboard_rkey));
        let mut moved = echo.clone();
        moved.starboard_rkey = "3n4new".into();
        moved.left_behind = vec![("old".into(), "3n4old".into())];
        store.upsert(moved).unwrap();
        assert!(store.is_echo(&echo.space, "old", "3n4old"));
        store.upsert(echo).unwrap();
        let loaded = Store::load(&path).unwrap();
        assert_eq!(loaded.get("did:plc:space", &entry.source_uri), Some(&entry));

        let mut updated = entry.clone();
        updated.count = 5;
        store.upsert(updated.clone()).unwrap();
        assert_eq!(store.all().len(), 1);
        assert_eq!(
            store.get("did:plc:space", &entry.source_uri).unwrap().count,
            5
        );

        let removed = store.remove("did:plc:space", &entry.source_uri).unwrap();
        assert_eq!(removed.unwrap().count, 5);
        assert!(store.all().is_empty());
        let _ = std::fs::remove_file(&path);
    }
}
