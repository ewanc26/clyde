//! Levels and XP: per-message XP with a cooldown, a quadratic level curve,
//! leaderboard/rank formatting and a bounded JSON store.
//!
//! XP state lives in a small JSON file so leaderboards survive restarts. The
//! level curve, XP rolls, cooldown checks and formatting are pure and tested
//! without contacting Colibri.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_XP_MIN: u64 = 15;
pub const DEFAULT_XP_MAX: u64 = 25;
pub const DEFAULT_COOLDOWN_SECONDS: u64 = 60;

/// Maximum number of stored member entries across all spaces.
pub const MAX_ENTRIES: usize = 10_000;

/// How many entries `!leaderboard` shows.
pub const LEADERBOARD_LIMIT: usize = 10;

/// Per-message XP rules for a space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub xp_min: u64,
    pub xp_max: u64,
    pub cooldown_seconds: u64,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            xp_min: DEFAULT_XP_MIN,
            xp_max: DEFAULT_XP_MAX,
            cooldown_seconds: DEFAULT_COOLDOWN_SECONDS,
        }
    }
}

impl Rules {
    /// Applies minimum bounds: XP is at least 1, max is at least min, cooldown at least 1 second.
    pub fn normalized(self) -> Self {
        let xp_min = self.xp_min.max(1);
        Self {
            xp_min,
            xp_max: self.xp_max.max(xp_min),
            cooldown_seconds: self.cooldown_seconds.max(1),
        }
    }
}

/// Cumulative XP needed to reach `level`: `100 * level^2`.
/// Level 0 starts at 0 XP, level 1 at 100, level 2 at 400, level 3 at 900.
pub fn xp_for_level(level: u64) -> u64 {
    let value = 100u128.saturating_mul(level as u128).saturating_mul(level as u128);
    if value > u64::MAX as u128 {
        u64::MAX
    } else {
        value as u64
    }
}

/// The highest level whose cumulative XP requirement is at most `xp`.
pub fn level_for_xp(xp: u64) -> u64 {
    let mut lo = 0u64;
    let mut hi = 1u64 << 32;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if xp_for_level(mid) <= xp {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// A deterministic XP roll in `xp_min..=xp_max` chosen from `seed`.
pub fn roll_xp(xp_min: u64, xp_max: u64, seed: u64) -> u64 {
    let min = xp_min.max(1);
    let max = xp_max.max(min);
    if max == min {
        return min;
    }
    let span = max - min + 1;
    min + (seed % span)
}

/// A deterministic seed for one member's message at time `now`.
pub fn seed(space: &str, did: &str, now: u64) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    fn mix(hash: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *hash ^= *byte as u64;
            *hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    mix(&mut hash, space.as_bytes());
    mix(&mut hash, &[0]);
    mix(&mut hash, did.as_bytes());
    mix(&mut hash, &[0]);
    mix(&mut hash, &now.to_le_bytes());
    hash
}

/// Persisted XP for one member in one space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub space: String,
    pub did: String,
    pub xp: u64,
    pub last_xp_at: u64,
}

/// The outcome of one accepted message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Award {
    pub gained_xp: u64,
    pub previous_xp: u64,
    pub xp: u64,
    pub previous_level: u64,
    pub level: u64,
}

impl Award {
    pub fn level_up(&self) -> bool {
        self.level > self.previous_level
    }
}

/// Persisted per-space/member XP entries. Bounded at [`MAX_ENTRIES`] by
/// dropping the least recently active members first.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Store {
    /// Loads the store; a missing file is an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let entries: Vec<Entry> = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("could not parse levels file {}", path.display()))?,
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        let mut store = Self { path: path.to_path_buf(), entries };
        store.prune_to(MAX_ENTRIES);
        Ok(store)
    }

    pub fn all(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, space: &str, did: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.space == space && e.did == did)
    }

    /// Entries in `space` ordered by XP descending, ties broken by DID.
    pub fn standings(&self, space: &str) -> Vec<&Entry> {
        let mut entries: Vec<&Entry> = self.entries.iter().filter(|e| e.space == space).collect();
        entries.sort_by(|a, b| b.xp.cmp(&a.xp).then_with(|| a.did.cmp(&b.did)));
        entries
    }

    /// Awards XP for one message if the member's cooldown has elapsed. Returns
    /// `None` when rate-limited. When `persist` is false the state is updated in
    /// memory only (dry runs pass false so no file is written).
    pub fn award(
        &mut self,
        space: &str,
        did: &str,
        now: u64,
        rules: Rules,
        seed: u64,
        persist: bool,
    ) -> Result<Option<Award>> {
        if space.trim().is_empty() || did.trim().is_empty() {
            bail!("levels entry is missing its space or member DID");
        }
        let rules = rules.normalized();
        let existing = self.entries.iter().find(|e| e.space == space && e.did == did).cloned();
        if let Some(existing) = &existing {
            if now >= existing.last_xp_at && now - existing.last_xp_at < rules.cooldown_seconds {
                return Ok(None);
            }
        }
        let gained_xp = roll_xp(rules.xp_min, rules.xp_max, seed);
        let previous_xp = existing.as_ref().map(|e| e.xp).unwrap_or(0);
        let xp = previous_xp.saturating_add(gained_xp);
        if let Some(entry) = self.entries.iter_mut().find(|e| e.space == space && e.did == did) {
            entry.xp = xp;
            entry.last_xp_at = now;
        } else {
            self.entries.push(Entry {
                space: space.to_string(),
                did: did.to_string(),
                xp,
                last_xp_at: now,
            });
        }
        self.sort();
        self.prune_to(MAX_ENTRIES);
        if persist {
            self.save()?;
        }
        let previous_level = level_for_xp(previous_xp);
        let level = level_for_xp(xp);
        Ok(Some(Award {
            gained_xp,
            previous_xp,
            xp,
            previous_level,
            level,
        }))
    }

    /// Drops the least recently active entries until at most `limit` remain.
    /// Ties keep entries in space/DID order.
    fn prune_to(&mut self, limit: usize) {
        if self.entries.len() <= limit {
            return;
        }
        self.entries.sort_by(|a, b| {
            b.last_xp_at
                .cmp(&a.last_xp_at)
                .then_with(|| a.space.cmp(&b.space))
                .then_with(|| a.did.cmp(&b.did))
        });
        self.entries.truncate(limit);
        self.sort();
    }

    fn sort(&mut self) {
        self.entries.sort_by(|a, b| (&a.space, &a.did).cmp(&(&b.space, &b.did)));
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

/// Formats a member's rank line.
pub fn format_rank(did: &str, xp: u64, rank: usize, total: usize) -> String {
    let level = level_for_xp(xp);
    let next = level.saturating_add(1);
    let base = xp_for_level(level);
    let next_xp = xp_for_level(next);
    let progress = if next_xp > base {
        let into = xp.saturating_sub(base);
        let span = next_xp - base;
        format!(" | {into}/{span} XP to Level {next}")
    } else {
        String::new()
    };
    format!("{did} | Level {level} | {xp} XP | Rank #{rank} of {total}{progress}")
}

/// `!rank` reply for a member.
pub fn rank_reply(store: &Store, space: &str, did: &str) -> String {
    let Some(entry) = store.get(space, did) else {
        return format!("{did} has no XP yet.");
    };
    let standings = store.standings(space);
    let total = standings.len();
    let rank = standings
        .iter()
        .position(|e| e.did == did)
        .map(|index| index + 1)
        .unwrap_or(total);
    format_rank(did, entry.xp, rank, total)
}

/// `!leaderboard` reply showing the top entries for a space.
pub fn leaderboard_reply(store: &Store, space: &str, limit: usize) -> String {
    let standings = store.standings(space);
    if standings.is_empty() {
        return "No XP has been earned in this space yet.".into();
    }
    let mut lines = vec!["🏆 Leaderboard".to_string()];
    for (index, entry) in standings.into_iter().take(limit.max(1)).enumerate() {
        lines.push(format!(
            "{}. {} | Level {} | {} XP",
            index + 1,
            entry.did,
            level_for_xp(entry.xp),
            entry.xp
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clyde-levels-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("levels.json")
    }

    fn rules(xp_min: u64, xp_max: u64, cooldown: u64) -> Rules {
        Rules { xp_min, xp_max, cooldown_seconds: cooldown }
    }

    #[test]
    fn level_curve_maps_cumulative_xp_to_levels() {
        assert_eq!(xp_for_level(0), 0);
        assert_eq!(xp_for_level(1), 100);
        assert_eq!(xp_for_level(2), 400);
        assert_eq!(xp_for_level(3), 900);
        assert_eq!(level_for_xp(0), 0);
        assert_eq!(level_for_xp(99), 0);
        assert_eq!(level_for_xp(100), 1);
        assert_eq!(level_for_xp(399), 1);
        assert_eq!(level_for_xp(400), 2);
        assert_eq!(level_for_xp(899), 2);
        assert_eq!(level_for_xp(900), 3);
    }

    #[test]
    fn xp_rolls_stay_in_range_and_are_deterministic() {
        for seed in 0..1000 {
            let roll = roll_xp(15, 25, seed);
            assert!((15..=25).contains(&roll), "roll {roll} out of range");
            assert_eq!(roll, roll_xp(15, 25, seed));
        }
        assert_eq!(roll_xp(10, 10, 99), 10);
        assert_eq!(roll_xp(0, 0, 3), 1);
        assert_eq!(roll_xp(25, 10, 5), 25);
        assert_ne!(seed("did:plc:s", "did:plc:a", 100), seed("did:plc:s", "did:plc:b", 100));
        assert_eq!(seed("did:plc:s", "did:plc:a", 100), seed("did:plc:s", "did:plc:a", 100));
    }

    #[test]
    fn reward_and_cooldown_gate_xp_and_persist() {
        let path = temp_path("award");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        let r = rules(20, 20, 60);
        let first = store.award("did:plc:s", "did:plc:a", 1000, r, 1, true).unwrap().unwrap();
        assert_eq!(first.gained_xp, 20);
        assert_eq!(first.xp, 20);
        assert_eq!(first.level, 0);
        assert!(!first.level_up());

        // Inside the cooldown: no XP and no state change.
        assert!(store.award("did:plc:s", "did:plc:a", 1010, r, 2, true).unwrap().is_none());
        assert_eq!(store.get("did:plc:s", "did:plc:a").unwrap().xp, 20);

        let loaded = Store::load(&path).unwrap();
        assert_eq!(loaded.get("did:plc:s", "did:plc:a").unwrap(), store.get("did:plc:s", "did:plc:a").unwrap());

        let second = store.award("did:plc:s", "did:plc:a", 1060, r, 3, true).unwrap().unwrap();
        assert_eq!(second.previous_xp, 20);
        assert_eq!(second.xp, 40);
        assert_eq!(store.get("did:plc:s", "did:plc:a").unwrap().last_xp_at, 1060);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn level_up_reports_the_transition() {
        let path = temp_path("levelup");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        let r = rules(60, 60, 1);
        let one = store.award("did:plc:s", "did:plc:a", 1000, r, 1, true).unwrap().unwrap();
        assert_eq!((one.xp, one.level, one.level_up()), (60, 0, false));
        let two = store.award("did:plc:s", "did:plc:a", 1010, r, 2, true).unwrap().unwrap();
        assert_eq!((two.previous_level, two.level, two.level_up()), (0, 1, true));
        let three = store.award("did:plc:s", "did:plc:a", 1020, r, 3, true).unwrap().unwrap();
        assert_eq!((three.xp, three.level, three.level_up()), (180, 1, false));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dry_run_award_updates_memory_without_writing_the_file() {
        let path = temp_path("dryrun");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        let award = store.award("did:plc:s", "did:plc:a", 1000, rules(20, 20, 60), 7, false).unwrap().unwrap();
        assert_eq!(award.xp, 20);
        assert!(!path.exists());
        assert_eq!(store.get("did:plc:s", "did:plc:a").unwrap().xp, 20);
    }

    #[test]
    fn storage_is_bounded_by_dropping_least_recently_active_entries() {
        let path = temp_path("bound");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        for (did, now) in [("did:plc:old", 1000), ("did:plc:mid", 2000), ("did:plc:new", 3000)] {
            store.award("did:plc:s", did, now, rules(10, 10, 1), 1, true).unwrap();
        }
        assert_eq!(store.all().len(), 3);
        store.prune_to(2);
        assert!(store.get("did:plc:s", "did:plc:old").is_none());
        assert!(store.get("did:plc:s", "did:plc:mid").is_some());
        assert!(store.get("did:plc:s", "did:plc:new").is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn standings_rank_and_leaderboard_formatting() {
        let path = temp_path("format");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store.entries = vec![
            Entry { space: "did:plc:s".into(), did: "did:plc:b".into(), xp: 500, last_xp_at: 100 },
            Entry { space: "did:plc:s".into(), did: "did:plc:a".into(), xp: 500, last_xp_at: 100 },
            Entry { space: "did:plc:s".into(), did: "did:plc:c".into(), xp: 150, last_xp_at: 100 },
            Entry { space: "did:plc:other".into(), did: "did:plc:z".into(), xp: 9999, last_xp_at: 100 },
        ];
        let order: Vec<&str> = store.standings("did:plc:s").iter().map(|e| e.did.as_str()).collect();
        assert_eq!(order, vec!["did:plc:a", "did:plc:b", "did:plc:c"]);
        assert_eq!(
            rank_reply(&store, "did:plc:s", "did:plc:a"),
            "did:plc:a | Level 2 | 500 XP | Rank #1 of 3 | 100/500 XP to Level 3"
        );
        assert_eq!(
            rank_reply(&store, "did:plc:s", "did:plc:c"),
            "did:plc:c | Level 1 | 150 XP | Rank #3 of 3 | 50/300 XP to Level 2"
        );
        assert_eq!(rank_reply(&store, "did:plc:s", "did:plc:missing"), "did:plc:missing has no XP yet.");
        let board = leaderboard_reply(&store, "did:plc:s", 2);
        assert_eq!(
            board,
            "🏆 Leaderboard\n1. did:plc:a | Level 2 | 500 XP\n2. did:plc:b | Level 2 | 500 XP"
        );
        assert_eq!(leaderboard_reply(&store, "did:plc:nobody", 10), "No XP has been earned in this space yet.");
        let _ = std::fs::remove_file(&path);
    }
}
