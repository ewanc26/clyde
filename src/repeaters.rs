//! Repeating scheduled messages: each repeater posts a rendered template to a
//! channel every `interval_seconds`.
//!
//! Next-run times are kept in a small JSON file so restarts keep the cadence
//! and do not post the same occurrence twice. The scheduling maths is pure and
//! unit-tested without contacting Colibri.

use crate::settings::Repeater;
use crate::template;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Renders a repeater's text with its available variables. `{space}`,
/// `{server}`, `{channel}`, `{channel.id}` and `{channel.name}` are
/// substituted, and the rest of the template engine (`{random: ...}`,
/// `{if: ...}`, `{math: ...}`) works as usual.
pub fn render(text: &str, space: &str, channel: &str, channel_name: Option<&str>) -> String {
    let mut vars: Vec<(&str, String)> = vec![
        ("space", space.to_string()),
        ("server", space.to_string()),
        ("channel", channel.to_string()),
    ];
    if let Some(id) = channel.rsplit('/').next().filter(|id| !id.is_empty()) {
        vars.push(("channel.id", id.to_string()));
    }
    if let Some(name) = channel_name.filter(|name| !name.is_empty()) {
        vars.push(("channel.name", name.to_string()));
    }
    let refs: Vec<(&str, &str)> = vars
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    template::render(text, &refs)
}

/// The next due time after posting at `now` for a repeater whose previous due
/// time was `due_at`. If several intervals were missed while the bot was
/// offline the next time is still a future slot on the original cadence, so a
/// restart posts at most once and does not burst a backlog.
pub fn next_after(due_at: u64, now: u64, interval_seconds: u64) -> u64 {
    let interval = interval_seconds.max(1);
    if due_at > now {
        return due_at;
    }
    let missed = (now - due_at) / interval + 1;
    due_at.saturating_add(missed.saturating_mul(interval))
}

/// Persisted state for one repeater in one space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub space: String,
    pub name: String,
    pub interval_seconds: u64,
    pub next_due_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_posted_at: Option<u64>,
}

/// Persisted map of repeater next-run times.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    entries: Vec<State>,
}

impl Store {
    /// Loads the state; a missing file is an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let entries = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => {
                serde_json::from_str(&text).with_context(|| {
                    format!("could not parse repeater state file {}", path.display())
                })?
            }
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    pub fn all(&self) -> &[State] {
        &self.entries
    }

    pub fn get(&self, space: &str, name: &str) -> Option<&State> {
        self.entries
            .iter()
            .find(|e| e.space == space && e.name == name)
    }

    /// Aligns stored state with the space's configured repeaters. New repeaters
    /// start after one full interval; removed ones are dropped; a changed
    /// interval restarts that repeater's countdown. Entries due now are left
    /// untouched so a restart picks up a missed occurrence. When `persist` is
    /// false the state is updated in memory only (used for dry runs).
    pub fn sync(
        &mut self,
        space: &str,
        repeaters: &[Repeater],
        now: u64,
        persist: bool,
    ) -> Result<()> {
        let mut changed = false;
        let names: HashSet<&str> = repeaters.iter().map(|r| r.name.as_str()).collect();
        let before = self.entries.len();
        self.entries
            .retain(|e| e.space != space || names.contains(e.name.as_str()));
        if self.entries.len() != before {
            changed = true;
        }
        for repeater in repeaters {
            let interval = repeater.interval_seconds.max(1);
            match self
                .entries
                .iter_mut()
                .find(|e| e.space == space && e.name == repeater.name)
            {
                Some(entry) if entry.interval_seconds != interval => {
                    entry.interval_seconds = interval;
                    entry.next_due_at = now.saturating_add(interval);
                    changed = true;
                }
                Some(_) => {}
                None => {
                    self.entries.push(State {
                        space: space.to_string(),
                        name: repeater.name.clone(),
                        interval_seconds: interval,
                        next_due_at: now.saturating_add(interval),
                        last_posted_at: None,
                    });
                    changed = true;
                }
            }
        }
        self.entries
            .sort_by(|a, b| (&a.space, &a.name).cmp(&(&b.space, &b.name)));
        if changed && persist {
            self.save()?;
        }
        Ok(())
    }

    /// State entries in `space` that are due at or before `now`, oldest first.
    pub fn due(&self, space: &str, now: u64) -> Vec<State> {
        let mut due: Vec<State> = self
            .entries
            .iter()
            .filter(|e| e.space == space && e.next_due_at <= now)
            .cloned()
            .collect();
        due.sort_by(|a, b| (a.next_due_at, &a.name).cmp(&(b.next_due_at, &b.name)));
        due
    }

    /// Records that a repeater was posted at `now`, advancing its next due
    /// time along the original cadence. Persists the state when `persist` is
    /// true (dry runs pass false so no state file is written).
    pub fn mark_posted(&mut self, space: &str, name: &str, now: u64, persist: bool) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.space == space && e.name == name)
            .ok_or_else(|| anyhow::anyhow!("no repeater state for {name} in {space}"))?;
        entry.last_posted_at = Some(now);
        entry.next_due_at = next_after(entry.next_due_at, now, entry.interval_seconds);
        if persist {
            self.save()?;
        }
        Ok(())
    }

    /// Moves a repeater past its due occurrence without marking it posted.
    /// Used while a repeater is disabled so re-enabling it resumes on a future
    /// slot instead of posting a stale backlog.
    pub fn advance(&mut self, space: &str, name: &str, now: u64, persist: bool) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.space == space && e.name == name)
            .ok_or_else(|| anyhow::anyhow!("no repeater state for {name} in {space}"))?;
        entry.next_due_at = next_after(entry.next_due_at, now, entry.interval_seconds);
        if persist {
            self.save()?;
        }
        Ok(())
    }

    fn save(&self) -> Result<()> {
        if self.path.as_os_str().is_empty() {
            bail!("repeater state path is empty");
        }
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
        let dir =
            std::env::temp_dir().join(format!("clyde-repeaters-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("repeaters.json")
    }

    fn repeater(name: &str, interval_seconds: u64) -> Repeater {
        Repeater {
            name: name.into(),
            channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4general".into(),
            text: "Hello {space}".into(),
            interval_seconds,
            rich: false,
            enabled: true,
        }
    }

    #[test]
    fn render_substitutes_space_channel_and_random_choices() {
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4general";
        assert_eq!(
            render(
                "Hello {space} in {channel.name} ({channel.id})",
                "did:plc:s",
                channel,
                Some("general")
            ),
            "Hello did:plc:s in general (3n4general)"
        );
        let picked = render("{random: red ~ blue}", "did:plc:s", channel, None);
        assert!(
            picked == "red" || picked == "blue",
            "unexpected choice {picked}"
        );
        assert_eq!(
            render("Keep {unknown}", "did:plc:s", channel, None),
            "Keep {unknown}"
        );
    }

    #[test]
    fn next_after_keeps_the_cadence_and_skips_missed_slots() {
        assert_eq!(next_after(1060, 1060, 60), 1120);
        assert_eq!(next_after(1060, 1061, 60), 1120);
        assert_eq!(next_after(1060, 1119, 60), 1120);
        assert_eq!(next_after(1060, 1120, 60), 1180);
        // Offline through several slots: next due is still a future slot.
        assert_eq!(next_after(1060, 1300, 60), 1360);
        assert_eq!(next_after(1060, 1299, 60), 1300);
        assert_eq!(next_after(100, 50, 60), 100);
    }

    #[test]
    fn sync_seeds_next_due_and_persists_across_reload() {
        let path = temp_path("sync");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store
            .sync("did:plc:s", &[repeater("daily", 60)], 1000, true)
            .unwrap();
        let entry = store.get("did:plc:s", "daily").unwrap();
        assert_eq!(entry.next_due_at, 1060);
        assert_eq!(entry.last_posted_at, None);
        assert!(store.due("did:plc:s", 1059).is_empty());
        assert_eq!(store.due("did:plc:s", 1060).len(), 1);
        assert!(store.due("did:plc:other", 9999).is_empty());

        let loaded = Store::load(&path).unwrap();
        assert_eq!(loaded.get("did:plc:s", "daily").unwrap(), entry);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn mark_posted_advances_and_restart_does_not_repeat_the_occurrence() {
        let path = temp_path("posted");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store
            .sync("did:plc:s", &[repeater("hourly", 60)], 1000, true)
            .unwrap();
        store
            .mark_posted("did:plc:s", "hourly", 1060, true)
            .unwrap();
        let entry = store.get("did:plc:s", "hourly").unwrap();
        assert_eq!(entry.last_posted_at, Some(1060));
        assert_eq!(entry.next_due_at, 1120);
        assert!(store.due("did:plc:s", 1060).is_empty());

        // A restart at the same time loads the advanced state and posts nothing.
        let mut restarted = Store::load(&path).unwrap();
        restarted
            .sync("did:plc:s", &[repeater("hourly", 60)], 1060, true)
            .unwrap();
        assert!(restarted.due("did:plc:s", 1060).is_empty());
        assert_eq!(restarted.due("did:plc:s", 1120).len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sync_drops_removed_repeaters_and_restarts_changed_intervals() {
        let path = temp_path("changes");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store
            .sync(
                "did:plc:s",
                &[repeater("a", 60), repeater("b", 300)],
                1000,
                true,
            )
            .unwrap();
        assert_eq!(store.all().len(), 2);

        let changed = Repeater {
            interval_seconds: 120,
            ..repeater("a", 60)
        };
        store.sync("did:plc:s", &[changed], 2000, true).unwrap();
        assert_eq!(store.all().len(), 1);
        let entry = store.get("did:plc:s", "a").unwrap();
        assert_eq!(entry.interval_seconds, 120);
        assert_eq!(entry.next_due_at, 2120);

        store.sync("did:plc:s", &[], 3000, true).unwrap();
        assert!(store.all().is_empty());
        assert!(Store::load(&path).unwrap().all().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn advance_skips_a_paused_occurrence_without_marking_it_posted() {
        let path = temp_path("advance");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store
            .sync("did:plc:s", &[repeater("paused", 60)], 1000, true)
            .unwrap();
        store.advance("did:plc:s", "paused", 1060, true).unwrap();
        let entry = store.get("did:plc:s", "paused").unwrap();
        assert_eq!(entry.last_posted_at, None);
        assert_eq!(entry.next_due_at, 1120);
        assert!(Store::load(&path)
            .unwrap()
            .due("did:plc:s", 1060)
            .is_empty());
        assert_eq!(Store::load(&path).unwrap().due("did:plc:s", 1120).len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dry_run_sync_and_mark_posted_do_not_write_the_state_file() {
        let path = temp_path("dryrun");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store
            .sync("did:plc:s", &[repeater("a", 60)], 1000, false)
            .unwrap();
        assert!(!path.exists());
        // In-memory state still advances so dry-run logs each slot once.
        store.mark_posted("did:plc:s", "a", 1060, false).unwrap();
        assert_eq!(store.get("did:plc:s", "a").unwrap().next_due_at, 1120);
        assert!(!path.exists());
    }
}
