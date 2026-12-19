//! Per-space settings, stored as a record in the bot account's own repo.
//!
//! The record uses the NSID `uk.ewancroft.clyde.spaceSettings` (schema in
//! `lexicons/`), and its record key is the space DID. Reads and writes go to
//! the bot's PDS, not to Colibri.

use crate::colibri::{pds_get, pds_post, Session, Write};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const SETTINGS_NSID: &str = "uk.ewancroft.clyde.spaceSettings";

/// What automod does when a message trips a rule. Absent means log only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutomodAction {
    Log,
    Hide,
    Warn,
    Kick,
    Ban,
}

impl AutomodAction {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "log" => Some(Self::Log),
            "hide" => Some(Self::Hide),
            "warn" => Some(Self::Warn),
            "kick" => Some(Self::Kick),
            "ban" => Some(Self::Ban),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Hide => "hide",
            Self::Warn => "warn",
            Self::Kick => "kick",
            Self::Ban => "ban",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceSettings {
    /// DID of the space. Also the record key.
    pub space: String,
    /// Role to grant, matched exactly by name.
    pub role_name: String,
    /// AT-URI of the Bluesky list whose members get the role.
    pub list: String,
    /// Extra accounts to follow, by DID, on top of the list. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dids: Vec<String>,
    /// Channel (space-ref, `at:space/...`) that livestream announcements are posted to. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announce_channel: Option<String>,
    /// Channel (space-ref) that a welcome message is posted to when a member joins. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub welcome_channel: Option<String>,
    /// Channel (space-ref) that membership and moderation actions are logged to. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_channel: Option<String>,
    /// Roles (by name) granted to every member who joins, whether or not they are on the list. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub join_roles: Vec<String>,
    /// Whether each message in a text channel is also written to the log channel. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log_messages: bool,
    /// Custom `!name` replies that the bot posts in text channels. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<Command>,
    /// Custom welcome template. `{user}`, `{space}` and `{random: a ~ b}` are substituted. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub welcome_message: Option<String>,
    /// Channel (space-ref) that a farewell message is posted to when a member leaves. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub farewell_channel: Option<String>,
    /// Custom farewell template. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub farewell_message: Option<String>,
    /// Re-grant roles a member held before leaving, if they rejoin within 30 days. Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sticky_roles: bool,
    /// Roles (by name) that sticky roles never restores. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sticky_role_blacklist: Vec<String>,
    /// Extra automod word-list entries for this space. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automod_words: Vec<String>,
    /// What automod does on a hit. Absent means log only. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automod_action: Option<AutomodAction>,
    /// Keyword triggers: a message containing `contains` gets `reply`. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<Trigger>,
}

/// One keyword trigger: a message containing `contains` (case-insensitive) gets `reply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    pub contains: String,
    pub reply: String,
}

/// One custom reply: a member posts `!name` and the bot posts `reply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// Lowercase letters, digits, `-` and `_`, 1 to 32 characters.
    pub name: String,
    /// Text to post, 1 to 500 characters.
    pub reply: String,
}

impl SpaceSettings {
    /// Checks the fields before anything is written.
    pub fn validate(&self) -> Result<()> {
        if !self.space.starts_with("did:") {
            bail!("space must be a DID, got \"{}\"", self.space);
        }
        if self.role_name.trim().is_empty() || self.role_name.chars().count() > 100 {
            bail!("roleName must be 1 to 100 characters");
        }
        if !self.list.starts_with("at://") {
            bail!("list must be an at:// URI, got \"{}\"", self.list);
        }
        for (field, channel) in [
            ("announceChannel", &self.announce_channel),
            ("welcomeChannel", &self.welcome_channel),
            ("farewellChannel", &self.farewell_channel),
            ("logChannel", &self.log_channel),
        ] {
            if let Some(channel) = channel {
                if !channel.starts_with("at:space/") {
                    bail!("{field} must be a channel space-ref, got \"{channel}\"");
                }
            }
        }
        if let Some(bad) = self.dids.iter().find(|d| !d.starts_with("did:")) {
            bail!("dids must all be DIDs, got \"{bad}\"");
        }
        let mut role_names = std::collections::BTreeSet::new();
        for role in &self.join_roles {
            if role.trim().is_empty() || role.chars().count() > 100 {
                bail!("joinRoles entries must be 1 to 100 characters, got \"{role}\"");
            }
            if !role_names.insert(role) {
                bail!("join role \"{role}\" is listed twice");
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for c in &self.commands {
            let valid = !c.name.is_empty()
                && c.name.chars().count() <= 32
                && c.name.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_');
            if !valid {
                bail!("command name must be 1 to 32 lowercase letters, digits, - or _, got \"{}\"", c.name);
            }
            if !names.insert(&c.name) {
                bail!("command \"{}\" is listed twice", c.name);
            }
            if c.reply.trim().is_empty() || c.reply.chars().count() > 500 {
                bail!("the reply for command \"{}\" must be 1 to 500 characters", c.name);
            }
        }
        for (field, message) in [("welcomeMessage", &self.welcome_message), ("farewellMessage", &self.farewell_message)] {
            if let Some(m) = message {
                if m.trim().is_empty() || m.chars().count() > 2000 {
                    bail!("{field} must be 1 to 2000 characters");
                }
            }
        }
        let mut blacklist = std::collections::BTreeSet::new();
        for role in &self.sticky_role_blacklist {
            if role.trim().is_empty() || role.chars().count() > 100 {
                bail!("sticky blacklist roles must be 1 to 100 characters, got \"{role}\"");
            }
            if !blacklist.insert(role) {
                bail!("sticky blacklist role \"{role}\" is listed twice");
            }
        }
        let mut words = std::collections::BTreeSet::new();
        for word in &self.automod_words {
            let trimmed = word.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 100 {
                bail!("automod words must be 1 to 100 characters, got \"{word}\"");
            }
            if !words.insert(trimmed.to_lowercase()) {
                bail!("automod word \"{word}\" is listed twice");
            }
        }
        let mut phrases = std::collections::BTreeSet::new();
        for t in &self.triggers {
            let phrase = t.contains.trim();
            if phrase.is_empty() || phrase.chars().count() > 100 {
                bail!("trigger phrases must be 1 to 100 characters, got \"{}\"", t.contains);
            }
            if !phrases.insert(phrase.to_lowercase()) {
                bail!("trigger \"{}\" is listed twice", t.contains);
            }
            if t.reply.trim().is_empty() || t.reply.chars().count() > 500 {
                bail!("the reply for trigger \"{}\" must be 1 to 500 characters", t.contains);
            }
        }
        Ok(())
    }

    /// The accounts this space follows: the list's members plus the explicit DIDs, without repeats.
    pub fn follow_set(&self, list_members: &[String]) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        list_members.iter().chain(self.dids.iter()).filter(|d| seen.insert((*d).clone())).cloned().collect()
    }

    /// The record body, with `$type` set.
    pub fn to_record(&self) -> Value {
        let mut record = serde_json::to_value(self).expect("settings serialise");
        record["$type"] = json!(SETTINGS_NSID);
        record
    }

    /// Reads a record body back. The `$type` field is not checked here, so the
    /// caller must have fetched it from the right collection.
    pub fn from_record(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).context("not a clyde space settings record")
    }
}

/// Reads the settings for a space from the bot's repo. `None` if none are stored.
pub async fn get(http: &reqwest::Client, s: &Session, space: &str) -> Result<Option<SpaceSettings>> {
    let reply = pds_get(
        http,
        s,
        "com.atproto.repo.getRecord",
        &[
            ("repo", s.did.clone()),
            ("collection", SETTINGS_NSID.into()),
            ("rkey", space.into()),
        ],
    )
    .await;
    match reply {
        Ok(record) => Ok(Some(SpaceSettings::from_record(&record["value"])?)),
        Err(e) if e.to_string().contains("RecordNotFound") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes the settings for a space to the bot's repo. In a dry run, validates
/// and returns `Write::DryRun` without sending the write.
pub async fn put(http: &reqwest::Client, s: &Session, settings: &SpaceSettings) -> Result<Write> {
    settings.validate()?;
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.putRecord",
        &json!({
            "repo": s.did,
            "collection": SETTINGS_NSID,
            "rkey": settings.space,
            "record": settings.to_record(),
        }),
    )
    .await?;
    Ok(Write::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SpaceSettings {
        SpaceSettings {
            space: "did:plc:space".into(),
            role_name: "Supporter".into(),
            list: "at://did:plc:bot/app.bsky.graph.list/3kabc".into(),
            dids: vec![],
            announce_channel: None,
            welcome_channel: None,
            log_channel: None,
            join_roles: vec![],
            log_messages: false,
            commands: vec![],
            welcome_message: None,
            farewell_channel: None,
            farewell_message: None,
            sticky_roles: false,
            sticky_role_blacklist: vec![],
            automod_words: vec![],
            automod_action: None,
            triggers: vec![],
        }
    }

    #[test]
    fn record_round_trips_with_type_and_camel_case_fields() {
        let record = sample().to_record();
        assert_eq!(record["$type"], SETTINGS_NSID);
        assert_eq!(record["roleName"], "Supporter");
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), sample());
    }

    #[test]
    fn validation_rejects_bad_fields() {
        let mut s = sample();
        s.space = "not-a-did".into();
        assert!(s.validate().is_err());
        let mut s = sample();
        s.role_name = "  ".into();
        assert!(s.validate().is_err());
        let mut s = sample();
        s.list = "https://bsky.app/profile/x/lists/y".into();
        assert!(s.validate().is_err());
        assert!(sample().validate().is_ok());
    }

    #[tokio::test]
    async fn dry_run_put_validates_and_sends_nothing() {
        let http = reqwest::Client::new();
        // Points nowhere: a dry run must not connect.
        let s = Session {
            jwt: "t".into(),
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
        };
        assert_eq!(put(&http, &s, &sample()).await.unwrap(), Write::DryRun);
        let mut bad = sample();
        bad.list = "nope".into();
        assert!(put(&http, &s, &bad).await.is_err());
    }

    #[test]
    fn follow_set_joins_list_and_explicit_dids_without_repeats() {
        let mut s = sample();
        s.dids = vec!["did:plc:a".into(), "did:plc:b".into()];
        let list = vec!["did:plc:b".to_string(), "did:plc:c".to_string()];
        assert_eq!(s.follow_set(&list), vec!["did:plc:b", "did:plc:c", "did:plc:a"]);
    }

    #[test]
    fn explicit_dids_must_be_dids() {
        let mut s = sample();
        s.dids = vec!["alice.example".into()];
        assert!(s.validate().is_err());
    }

    #[test]
    fn announce_channel_must_be_a_channel_space_ref() {
        let mut s = sample();
        s.announce_channel = Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into());
        assert!(s.validate().is_ok());
        s.announce_channel = Some("https://example.test/not-a-channel".into());
        assert!(s.validate().is_err());
    }
}
