//! Persisted scheduled actions for timed roles and temporary moderation.
//!
//! Kept in a small JSON file so pending removals and unbans survive bot restarts.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskAction {
    AddRole {
        role_key: String,
    },
    RemoveRole {
        role_key: String,
    },
    Unban,
    /// A `!remind` reminder. `subject` is the member; `note` is the task ID, which
    /// keeps identical reminders from replacing each other. The text is private
    /// and lives only in the schedule file.
    Remind {
        channel: String,
        text: String,
        note: String,
    },
    /// Posts the tally of a `!poll` with automatic results. `subject` is the bot.
    PollResult {
        channel: String,
        rkey: String,
        uri: String,
        question: String,
        options: Vec<String>,
    },
}

impl TaskAction {
    pub fn label(&self) -> String {
        match self {
            Self::AddRole { role_key } => format!("add role {role_key}"),
            Self::RemoveRole { role_key } => format!("remove role {role_key}"),
            Self::Unban => "unban".to_string(),
            Self::Remind { .. } => "reminder".to_string(),
            Self::PollResult { .. } => "poll result".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub due_at: u64,
    pub space: String,
    pub subject: String,
    pub action: TaskAction,
    pub created_at: u64,
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// A fresh identifier for a scheduled task.
pub fn new_task_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{nanos:x}-{:x}", SEQ.fetch_add(1, Ordering::SeqCst))
}

#[derive(Debug)]
pub struct Schedule {
    path: PathBuf,
    tasks: Vec<Task>,
}

impl Schedule {
    /// Loads the schedule; a missing file is an empty schedule.
    pub fn load(path: &Path) -> Result<Self> {
        let tasks = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("could not parse schedule file {}", path.display()))?,
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            tasks,
        })
    }

    pub fn all(&self) -> &[Task] {
        &self.tasks
    }

    /// Tasks due at or before `now`, oldest due first.
    pub fn due(&self, now: u64) -> Vec<Task> {
        let mut due: Vec<Task> = self
            .tasks
            .iter()
            .filter(|t| t.due_at <= now)
            .cloned()
            .collect();
        due.sort_by_key(|t| t.due_at);
        due
    }

    /// Picks up what other processes have written since the last read.
    pub fn reload(&mut self) -> Result<()> {
        self.tasks = Self::load(&self.path)?.tasks;
        Ok(())
    }

    /// Applies `change` to what is on disk now, holding a lock so that `clyde run`
    /// and the other commands cannot overwrite each other's tasks. Saves if `change`
    /// reports that it changed something.
    fn update<T: Default + PartialEq>(
        &mut self,
        change: impl FnOnce(&mut Vec<Task>) -> T,
    ) -> Result<T> {
        let lock_path = self.path.with_extension("lock");
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&lock_path)
            .with_context(|| format!("could not open {}", lock_path.display()))?;
        // Released when `lock` is dropped.
        lock.lock()
            .with_context(|| format!("could not lock {}", lock_path.display()))?;
        self.reload()?;
        let changed = change(&mut self.tasks);
        if changed != T::default() {
            self.save()?;
        }
        Ok(changed)
    }

    /// Adds a task, replacing any pending task for the same subject and action.
    pub fn upsert(&mut self, task: Task) -> Result<()> {
        if task.id.trim().is_empty()
            || task.space.trim().is_empty()
            || task.subject.trim().is_empty()
        {
            bail!("scheduled task is missing its id, space or subject");
        }
        self.update(|tasks| {
            tasks.retain(|t| {
                !(t.space == task.space && t.subject == task.subject && t.action == task.action)
            });
            tasks.push(task);
            tasks.sort_by_key(|t| t.due_at);
            true
        })?;
        Ok(())
    }

    /// Removes one task by id. Returns whether it existed.
    pub fn remove(&mut self, id: &str) -> Result<bool> {
        self.update(|tasks| {
            let before = tasks.len();
            tasks.retain(|t| t.id != id);
            tasks.len() != before
        })
    }

    /// Drops pending role tasks for a member who left; unban tasks are kept.
    pub fn cancel_role_tasks(&mut self, space: &str, did: &str) -> Result<usize> {
        self.update(|tasks| {
            let before = tasks.len();
            tasks.retain(|t| {
                !(t.space == space
                    && t.subject == did
                    && matches!(
                        t.action,
                        TaskAction::AddRole { .. } | TaskAction::RemoveRole { .. }
                    ))
            });
            before - tasks.len()
        })
    }

    fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(&self.tasks)?;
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
            std::env::temp_dir().join(format!("clyde-schedule-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("schedule.json")
    }

    fn task(id: &str, due_at: u64, subject: &str, action: TaskAction) -> Task {
        Task {
            id: id.into(),
            due_at,
            space: "did:plc:space".into(),
            subject: subject.into(),
            action,
            created_at: 100,
        }
    }

    #[test]
    fn tasks_round_trip_and_due_only_returns_ripe_ones_in_order() {
        let path = temp_path("due");
        let _ = std::fs::remove_file(&path);
        let mut s = Schedule::load(&path).unwrap();
        s.upsert(task("b", 200, "did:plc:b", TaskAction::Unban))
            .unwrap();
        s.upsert(task(
            "a",
            100,
            "did:plc:a",
            TaskAction::RemoveRole {
                role_key: "r1".into(),
            },
        ))
        .unwrap();
        s.upsert(task(
            "c",
            300,
            "did:plc:c",
            TaskAction::AddRole {
                role_key: "r2".into(),
            },
        ))
        .unwrap();
        let loaded = Schedule::load(&path).unwrap();
        let due = loaded.due(250);
        assert_eq!(
            due.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert!(loaded.due(99).is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn upsert_replaces_the_same_subject_and_action() {
        let path = temp_path("upsert");
        let _ = std::fs::remove_file(&path);
        let mut s = Schedule::load(&path).unwrap();
        s.upsert(task("one", 100, "did:plc:a", TaskAction::Unban))
            .unwrap();
        s.upsert(task("two", 200, "did:plc:a", TaskAction::Unban))
            .unwrap();
        assert_eq!(s.all().len(), 1);
        assert_eq!(s.all()[0].id, "two");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn remove_and_cancel_role_tasks_keep_unbans() {
        let path = temp_path("cancel");
        let _ = std::fs::remove_file(&path);
        let mut s = Schedule::load(&path).unwrap();
        s.upsert(task("unban", 100, "did:plc:a", TaskAction::Unban))
            .unwrap();
        s.upsert(task(
            "role",
            100,
            "did:plc:a",
            TaskAction::AddRole {
                role_key: "r1".into(),
            },
        ))
        .unwrap();
        assert_eq!(
            s.cancel_role_tasks("did:plc:space", "did:plc:a").unwrap(),
            1
        );
        assert_eq!(s.all().len(), 1);
        assert!(s.remove("unban").unwrap());
        assert!(!s.remove("missing").unwrap());
        assert!(s.all().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_save_keeps_what_another_process_scheduled() {
        let path = temp_path("shared");
        let _ = std::fs::remove_file(&path);
        let mut bot = Schedule::load(&path).unwrap();
        bot.upsert(task("old", 100, "did:plc:a", TaskAction::Unban))
            .unwrap();
        let mut command = Schedule::load(&path).unwrap();
        command
            .upsert(task("new", 200, "did:plc:b", TaskAction::Unban))
            .unwrap();
        assert!(bot.remove("old").unwrap());
        let ids: Vec<_> = Schedule::load(&path)
            .unwrap()
            .all()
            .iter()
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(ids, ["new"]);
        command
            .upsert(task("third", 300, "did:plc:c", TaskAction::Unban))
            .unwrap();
        bot.reload().unwrap();
        assert_eq!(bot.all().len(), 2);
        let _ = std::fs::remove_file(&path);
    }
}
