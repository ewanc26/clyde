//! Recent message text by at-uri, kept across restarts so edit and delete logs can show the old text.
//!
//! Bounded to `MAX_ENTRIES`; the oldest entries go first. Saved to a JSON file when something changed.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// Most messages kept. The oldest are dropped past this.
pub const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub uri: String,
    pub did: String,
    pub text: String,
}

/// The cache, with its file. Insertion order is kept so the oldest entries can be dropped.
pub struct MessageCache {
    map: HashMap<String, Entry>,
    order: VecDeque<String>,
    path: PathBuf,
    dirty: bool,
}

impl MessageCache {
    /// Loads the cache from `path`. A missing file is an empty cache.
    pub fn load(path: &Path) -> Result<Self> {
        let mut cache = MessageCache {
            map: HashMap::new(),
            order: VecDeque::new(),
            path: path.to_path_buf(),
            dirty: false,
        };
        if !path.exists() {
            return Ok(cache);
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let entries: Vec<Entry> = serde_json::from_str(&raw)
            .with_context(|| format!("could not parse {}", path.display()))?;
        for entry in entries {
            cache.put(entry);
        }
        cache.dirty = false;
        Ok(cache)
    }

    /// Stores a message, returning the entry it replaced, if any.
    pub fn insert(&mut self, uri: String, did: String, text: String) -> Option<Entry> {
        let old = self.map.get(&uri).cloned();
        self.put(Entry { uri, did, text });
        self.dirty = true;
        old
    }

    pub fn get(&self, uri: &str) -> Option<&Entry> {
        self.map.get(uri)
    }

    pub fn remove(&mut self, uri: &str) -> Option<Entry> {
        let old = self.map.remove(uri);
        if old.is_some() {
            self.order.retain(|u| u != uri);
            self.dirty = true;
        }
        old
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Writes the cache if anything changed since the last save. Written to a temporary file, then renamed.
    pub fn save_if_dirty(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let entries: Vec<&Entry> = self.order.iter().filter_map(|u| self.map.get(u)).collect();
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&entries)?)
            .with_context(|| format!("could not write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("could not replace {}", self.path.display()))?;
        self.dirty = false;
        Ok(())
    }

    fn put(&mut self, entry: Entry) {
        if self.map.insert(entry.uri.clone(), entry.clone()).is_none() {
            self.order.push_back(entry.uri.clone());
        }
        while self.map.len() > MAX_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("clyde-msgcache-{name}-{}.json", std::process::id()))
    }

    #[test]
    fn round_trips_through_the_file_in_order() {
        let path = temp_path("roundtrip");
        let _ = std::fs::remove_file(&path);
        let mut cache = MessageCache::load(&path).unwrap();
        cache.insert("at://a/1".into(), "did:a".into(), "first".into());
        cache.insert("at://a/2".into(), "did:a".into(), "second".into());
        cache.save_if_dirty().unwrap();
        let reloaded = MessageCache::load(&path).unwrap();
        assert_eq!(
            reloaded.get("at://a/2").map(|e| e.text.as_str()),
            Some("second")
        );
        assert_eq!(reloaded.len(), 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn edits_replace_and_deletes_remove() {
        let path = temp_path("edits");
        let mut cache = MessageCache::load(&path).unwrap();
        assert!(cache
            .insert("at://a/1".into(), "did:a".into(), "one".into())
            .is_none());
        let old = cache.insert("at://a/1".into(), "did:a".into(), "two".into());
        assert_eq!(old.map(|e| e.text), Some("one".into()));
        assert_eq!(cache.remove("at://a/1").map(|e| e.text), Some("two".into()));
        assert!(cache.get("at://a/1").is_none());
    }

    #[test]
    fn the_oldest_entries_fall_off_past_the_bound() {
        let path = temp_path("bound");
        let mut cache = MessageCache::load(&path).unwrap();
        for i in 0..MAX_ENTRIES + 2 {
            cache.insert(format!("at://a/{i}"), "did:a".into(), "x".into());
        }
        assert_eq!(cache.len(), MAX_ENTRIES);
        assert!(cache.get("at://a/0").is_none());
        assert!(cache.get(&format!("at://a/{}", MAX_ENTRIES + 1)).is_some());
    }
}
