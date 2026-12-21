//! The livestream records already announced, kept on disk so a restart does not
//! announce them again. One at-uri per line, oldest first, capped at `CAPACITY`.

use anyhow::{Context, Result};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

pub const CAPACITY: usize = 10_000;

pub struct Announced {
    path: PathBuf,
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Announced {
    /// Loads the file if it exists. A missing file is an empty set.
    pub fn load(path: &Path) -> Result<Self> {
        let mut announced = Announced {
            path: path.to_path_buf(),
            order: VecDeque::new(),
            set: HashSet::new(),
        };
        match std::fs::read_to_string(path) {
            Ok(text) => {
                for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    announced.remember(line.to_string());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        }
        Ok(announced)
    }

    pub fn contains(&self, uri: &str) -> bool {
        self.set.contains(uri)
    }

    /// Records an announced uri and writes the file (temp file, then rename).
    pub fn record(&mut self, uri: &str) -> Result<()> {
        if self.set.contains(uri) {
            return Ok(());
        }
        self.remember(uri.to_string());
        let text: String = self.order.iter().map(|u| format!("{u}\n")).collect();
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, text).with_context(|| format!("could not write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("could not replace {}", self.path.display()))?;
        Ok(())
    }

    fn remember(&mut self, uri: String) {
        if self.set.insert(uri.clone()) {
            self.order.push_back(uri);
        }
        while self.order.len() > CAPACITY {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_survive_a_reload_and_repeats_are_not_written_twice() {
        let dir = std::env::temp_dir().join(format!("clyde-announced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("announced.txt");
        let _ = std::fs::remove_file(&path);
        let mut a = Announced::load(&path).unwrap();
        assert!(!a.contains("at://did:plc:x/place.stream.livestream/1"));
        a.record("at://did:plc:x/place.stream.livestream/1")
            .unwrap();
        a.record("at://did:plc:x/place.stream.livestream/1")
            .unwrap();
        let b = Announced::load(&path).unwrap();
        assert!(b.contains("at://did:plc:x/place.stream.livestream/1"));
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_oldest_entries_fall_off_past_capacity() {
        let mut a = Announced {
            path: std::env::temp_dir().join("unused-announced"),
            order: VecDeque::new(),
            set: HashSet::new(),
        };
        for i in 0..CAPACITY + 2 {
            a.remember(format!("at://x/{i}"));
        }
        assert!(!a.contains("at://x/0"));
        assert!(a.contains(&format!("at://x/{}", CAPACITY + 1)));
    }
}
