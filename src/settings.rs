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

/// What happens when a member reaches the warning threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WarnAction {
    Kick,
    Ban,
    Tempban,
}

impl WarnAction {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "kick" => Some(Self::Kick),
            "ban" => Some(Self::Ban),
            "tempban" => Some(Self::Tempban),
            _ => None,
        }
    }
}

/// How a reaction-role binding reacts to reactions on its panel message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReactionRoleMode {
    /// Adding the reaction grants the role; removing it takes the role away.
    Normal,
    /// Adding the reaction takes the role away; removing it grants the role.
    Reversed,
    /// Adding the reaction grants the role; removing it leaves the role in place.
    Verify,
    /// Only one role from the panel can be held at a time.
    Unique,
    /// The first reaction on the panel binds the member's role; later ones are ignored.
    Binding,
}

impl ReactionRoleMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "reversed" => Some(Self::Reversed),
            "verify" => Some(Self::Verify),
            "unique" => Some(Self::Unique),
            "binding" => Some(Self::Binding),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Reversed => "reversed",
            Self::Verify => "verify",
            Self::Unique => "unique",
            Self::Binding => "binding",
        }
    }
}

/// One reaction-role binding: `emoji` on `message` in `channel` grants `role`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactionRole {
    /// Channel space-ref that the panel message lives in.
    pub channel: String,
    /// Record key of the panel message in that channel.
    pub message: String,
    pub emoji: String,
    /// Role name, matched against the space's roles when clyde starts.
    pub role: String,
    #[serde(default = "default_reaction_mode")]
    pub mode: ReactionRoleMode,
}

fn default_reaction_mode() -> ReactionRoleMode {
    ReactionRoleMode::Normal
}

/// A role granted to a new member after `delay_seconds`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimedRole {
    pub role: String,
    pub delay_seconds: u64,
}

fn default_enabled() -> bool {
    true
}

fn enabled_default(enabled: &bool) -> bool {
    *enabled
}

/// A repeating message posted to a channel every `interval_seconds`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repeater {
    /// Lowercase letters, digits, `-` and `_`, 1 to 32 characters.
    pub name: String,
    /// Channel space-ref to post in.
    pub channel: String,
    /// Message template to post, 1 to 2000 characters.
    pub text: String,
    /// Seconds between posts, at least 1.
    pub interval_seconds: u64,
    /// Whether the rendered text is parsed as Markdown-like markup into Colibri facets. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rich: bool,
    /// Whether the repeater is active. Defaults to true when absent.
    #[serde(default = "default_enabled", skip_serializing_if = "enabled_default")]
    pub enabled: bool,
}

/// How an external feed is fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FeedKind {
    /// An RSS or Atom feed fetched over HTTP.
    #[default]
    Rss,
    /// Posts from a Bluesky account, announced via Jetstream.
    Bluesky,
}

impl FeedKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "rss" | "atom" => Some(Self::Rss),
            "bluesky" | "bsky" => Some(Self::Bluesky),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rss => "rss",
            Self::Bluesky => "bluesky",
        }
    }
}

/// An external feed subscription posted into a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Feed {
    /// Lowercase letters, digits, `-` and `_`, 1 to 32 characters.
    pub name: String,
    /// `rss` (RSS or Atom) or `bluesky` (account posts).
    pub kind: FeedKind,
    /// Feed URL for RSS/Atom, or account handle or DID for Bluesky.
    pub source: String,
    /// Channel space-ref to post new items in.
    pub channel: String,
    /// Optional text mentioned with each new item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention: Option<String>,
    /// Optional role name mentioned with each new item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Whether the feed subscription is active. Defaults to true when absent.
    #[serde(default = "default_enabled", skip_serializing_if = "enabled_default")]
    pub enabled: bool,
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
    /// Default channel (space-ref) for all log categories. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_channel: Option<String>,
    /// Channel (space-ref) for message create/edit/delete logs. Falls back to `log_channel`. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_message_channel: Option<String>,
    /// Channel (space-ref) for role changes, member updates and moderation logs. Falls back to `log_channel`. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_member_channel: Option<String>,
    /// Channel (space-ref) for joins and leaves. Falls back to `log_channel`. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_join_channel: Option<String>,
    /// Channel (space-ref) for channel and role server changes. Falls back to `log_channel`. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_server_channel: Option<String>,
    /// Channels whose events are never logged. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log_ignore_channels: Vec<String>,
    /// Members whose events are never logged. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log_ignore_members: Vec<String>,
    /// Message prefixes that are never logged. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log_ignore_prefixes: Vec<String>,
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
    /// Message posted to the farewell channel when a member is banned, instead of the goodbye. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ban_message: Option<String>,
    /// Channel (space-ref) where birthday messages are posted. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birthday_channel: Option<String>,
    /// Custom birthday message template. `{mention}` mentions the member. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birthday_message: Option<String>,
    /// Re-grant roles a member held before leaving, if they rejoin within 30 days. Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sticky_roles: bool,
    /// Roles (by name) that sticky roles never restores. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sticky_role_blacklist: Vec<String>,
    /// Warnings (inside the window) that trigger the warning action, counted as every Nth. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_threshold: Option<u32>,
    /// What happens at the threshold. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_action: Option<WarnAction>,
    /// How long a threshold tempban lasts, in seconds. Needed when the action is `tempban`. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_tempban_secs: Option<u64>,
    /// Only warnings newer than this many seconds count towards the threshold. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_window_secs: Option<u64>,
    /// Channels automod skips. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automod_ignore_channels: Vec<String>,
    /// Members automod skips. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automod_ignore_members: Vec<String>,
    /// Role names whose holders automod skips. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automod_ignore_roles: Vec<String>,
    /// Whether members whose roles grant `role.manage` are skipped by automod. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automod_ignore_moderators: bool,
    /// Whether the automod caps rule (mostly capitals) is on. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automod_caps: bool,
    /// Whether the automod link rule (more than a few links in one message) is on. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automod_links: bool,
    /// Messages from one author allowed in the spam window before the spam rule fires. Default 5. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automod_spam_max: Option<usize>,
    /// Identical messages one author may send inside the spam window before the duplicate rule fires. Off when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automod_duplicates: Option<usize>,
    /// Members and roles one message may mention before the mention rule fires. Off when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automod_mentions: Option<usize>,
    /// Length of the spam window in seconds. Default 10. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automod_spam_window_secs: Option<u64>,
    /// Extra automod word-list entries for this space. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automod_words: Vec<String>,
    /// What automod does on a hit. Absent means log only. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automod_action: Option<AutomodAction>,
    /// Keyword triggers: a message containing `contains` gets `reply`. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<Trigger>,
    /// Reaction-role bindings on panel messages. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reaction_roles: Vec<ReactionRole>,
    /// Join roles granted after a delay. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timed_roles: Vec<TimedRole>,
    /// Repeating messages posted to channels on a schedule. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeaters: Vec<Repeater>,
    /// External feed subscriptions posted to channels. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds: Vec<Feed>,
    /// Whether members earn XP from messages and can use `!rank` / `!leaderboard`. Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub levels_enabled: bool,
    /// Minimum XP per eligible message. Absent means 15.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels_xp_min: Option<u64>,
    /// Maximum XP per eligible message. Absent means 25.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels_xp_max: Option<u64>,
    /// Seconds between XP awards for one member. Absent means 60.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels_cooldown_seconds: Option<u64>,
    /// Role rewards granted when a member reaches a level. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels_rewards: Vec<LevelReward>,
    /// Channel space-refs where no XP is earned. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels_ignore_channels: Vec<String>,
    /// Role names whose holders earn no XP. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels_ignore_roles: Vec<String>,
    /// XP scaling for a channel or a role. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels_multipliers: Vec<LevelMultiplier>,
    /// Channel (space-ref) where `!suggest` posts suggestions. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions_channel: Option<String>,
    /// Channel (space-ref) where suggestion decisions are logged. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions_log_channel: Option<String>,
    /// Hide the author on posted suggestions. Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suggestions_anonymous: bool,
    /// Channel (space-ref) where member `!report` reports are posted. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports_channel: Option<String>,
    /// Channel (space-ref) where starred messages are echoed. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starboard_channel: Option<String>,
    /// Emoji that counts as a star. Absent means `⭐`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starboard_emoji: Option<String>,
    /// Stars needed before a message is echoed. Absent means 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starboard_threshold: Option<u64>,
}

/// Scales XP earned in a channel or by holders of a role: exactly one of `channel` and `role` is set.
/// `percent` is a whole number because records have no floats: 100 is unchanged, 150 is 1.5x.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelMultiplier {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub percent: u64,
}

/// A role granted when a member reaches `level`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelReward {
    /// Level at which the reward is granted, at least 1.
    pub level: u64,
    /// Role name, matched against the space's roles when clyde starts.
    pub role: String,
}

/// How a trigger's phrase is matched against a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TriggerMode {
    /// The phrase appears anywhere in the message.
    #[default]
    Contains,
    /// The whole message, trimmed, equals the phrase.
    Exact,
    /// The message starts with the phrase.
    Prefix,
}

impl TriggerMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "contains" => Some(Self::Contains),
            "exact" => Some(Self::Exact),
            "prefix" => Some(Self::Prefix),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Contains => "contains",
            Self::Exact => "exact",
            Self::Prefix => "prefix",
        }
    }

    fn is_contains(&self) -> bool {
        *self == Self::Contains
    }
}

/// One keyword trigger: a message matching `contains` (case-insensitive) gets `reply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    pub contains: String,
    pub reply: String,
    /// How `contains` is matched against a message. Defaults to contains.
    #[serde(default, skip_serializing_if = "TriggerMode::is_contains")]
    pub mode: TriggerMode,
    /// Channels (space-refs) the trigger is limited to. Empty means any channel. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<String>,
    /// Roles (names or keys) a member must hold for the trigger. Empty means everyone. Optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    /// Whether the reply is parsed as Markdown-like markup into Colibri facets. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rich: bool,
}

/// One custom reply: a member posts `!name` and the bot posts `reply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// Lowercase letters, digits, `-` and `_`, 1 to 32 characters.
    pub name: String,
    /// Text to post, 1 to 500 characters.
    pub reply: String,
    /// Whether the reply is parsed as Markdown-like markup into Colibri facets. Optional.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rich: bool,
}

impl SpaceSettings {
    /// XP range and cooldown for message XP, with defaults applied.
    /// Where XP is ignored or scaled.
    pub fn levels_controls(&self) -> crate::levels::Controls {
        crate::levels::Controls {
            ignore_channels: self.levels_ignore_channels.clone(),
            ignore_roles: self.levels_ignore_roles.clone(),
            multipliers: self
                .levels_multipliers
                .iter()
                .filter_map(|m| {
                    let target = match (&m.channel, &m.role) {
                        (Some(c), None) => crate::levels::Target::Channel(c.clone()),
                        (None, Some(r)) => crate::levels::Target::Role(r.clone()),
                        _ => return None,
                    };
                    Some(crate::levels::Multiplier {
                        target,
                        percent: m.percent,
                    })
                })
                .collect(),
        }
    }

    pub fn levels_rules(&self) -> crate::levels::Rules {
        crate::levels::Rules {
            xp_min: self.levels_xp_min.unwrap_or(crate::levels::DEFAULT_XP_MIN),
            xp_max: self.levels_xp_max.unwrap_or(crate::levels::DEFAULT_XP_MAX),
            cooldown_seconds: self
                .levels_cooldown_seconds
                .unwrap_or(crate::levels::DEFAULT_COOLDOWN_SECONDS),
        }
        .normalized()
    }

    /// The starboard emoji, falling back to the default when unset.
    pub fn starboard_emoji(&self) -> &str {
        self.starboard_emoji
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .unwrap_or(crate::starboard::DEFAULT_EMOJI)
    }

    /// The starboard threshold, falling back to the default when unset.
    pub fn starboard_threshold(&self) -> u64 {
        self.starboard_threshold
            .unwrap_or(crate::starboard::DEFAULT_THRESHOLD)
            .max(1)
    }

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
            ("logMessageChannel", &self.log_message_channel),
            ("logMemberChannel", &self.log_member_channel),
            ("logJoinChannel", &self.log_join_channel),
            ("logServerChannel", &self.log_server_channel),
            ("suggestionsChannel", &self.suggestions_channel),
            ("suggestionsLogChannel", &self.suggestions_log_channel),
            ("reportsChannel", &self.reports_channel),
            ("starboardChannel", &self.starboard_channel),
            ("birthdayChannel", &self.birthday_channel),
        ] {
            if let Some(channel) = channel {
                if !channel.starts_with("at:space/") {
                    bail!("{field} must be a channel space-ref, got \"{channel}\"");
                }
            }
        }
        if let Some(max) = self.automod_duplicates {
            if !(1..=20).contains(&max) {
                bail!("automodDuplicates must be 1 to 20, got {max}");
            }
        }
        if let Some(max) = self.automod_mentions {
            if !(1..=100).contains(&max) {
                bail!("automodMentions must be 1 to 100, got {max}");
            }
        }
        if let Some(max) = self.automod_spam_max {
            if !(1..=100).contains(&max) {
                bail!("automodSpamMax must be 1 to 100, got {max}");
            }
        }
        if let Some(secs) = self.automod_spam_window_secs {
            if !(1..=3600).contains(&secs) {
                bail!("automodSpamWindowSecs must be 1 to 3600, got {secs}");
            }
        }
        if let Some(bad) = self.dids.iter().find(|d| !d.starts_with("did:")) {
            bail!("dids must all be DIDs, got \"{bad}\"");
        }
        let mut ignored_channels = std::collections::BTreeSet::new();
        for channel in &self.log_ignore_channels {
            if !channel.starts_with("at:space/") {
                bail!("logIgnoreChannels entries must be channel space-refs, got \"{channel}\"");
            }
            if !ignored_channels.insert(channel) {
                bail!("ignored log channel \"{channel}\" is listed twice");
            }
        }
        if let Some(count) = self.warn_threshold {
            if !(1..=100).contains(&count) {
                bail!("warnThreshold must be 1 to 100, got {count}");
            }
            if self.warn_action.is_none() {
                bail!("warnThreshold needs a warnAction (kick, ban or tempban)");
            }
        }
        if self.warn_action.is_some() && self.warn_threshold.is_none() {
            bail!("warnAction needs a warnThreshold");
        }
        if self.warn_action == Some(WarnAction::Tempban) && self.warn_tempban_secs.is_none() {
            bail!("a tempban warnAction needs warnTempbanSecs");
        }
        if let Some(secs) = self.warn_tempban_secs {
            if !(1..=31_536_000).contains(&secs) {
                bail!("warnTempbanSecs must be 1 to 31536000, got {secs}");
            }
        }
        if let Some(secs) = self.warn_window_secs {
            if !(60..=31_536_000).contains(&secs) {
                bail!("warnWindowSecs must be 60 to 31536000, got {secs}");
            }
        }
        let mut exempt_channels = std::collections::BTreeSet::new();
        for channel in &self.automod_ignore_channels {
            if !channel.starts_with("at:space/") {
                bail!(
                    "automodIgnoreChannels entries must be channel space-refs, got \"{channel}\""
                );
            }
            if !exempt_channels.insert(channel) {
                bail!("automod-exempt channel \"{channel}\" is listed twice");
            }
        }
        let mut exempt_members = std::collections::BTreeSet::new();
        for did in &self.automod_ignore_members {
            if !did.starts_with("did:") {
                bail!("automodIgnoreMembers entries must be DIDs, got \"{did}\"");
            }
            if !exempt_members.insert(did) {
                bail!("automod-exempt member \"{did}\" is listed twice");
            }
        }
        let mut exempt_roles = std::collections::BTreeSet::new();
        for role in &self.automod_ignore_roles {
            if role.trim().is_empty() || role.chars().count() > 100 {
                bail!("automodIgnoreRoles entries must be 1 to 100 characters, got \"{role}\"");
            }
            if !exempt_roles.insert(role.to_lowercase()) {
                bail!("automod-exempt role \"{role}\" is listed twice");
            }
        }
        let mut ignored_members = std::collections::BTreeSet::new();
        for did in &self.log_ignore_members {
            if !did.starts_with("did:") {
                bail!("logIgnoreMembers entries must be DIDs, got \"{did}\"");
            }
            if !ignored_members.insert(did) {
                bail!("ignored log member \"{did}\" is listed twice");
            }
        }
        let mut ignored_prefixes = std::collections::BTreeSet::new();
        for prefix in &self.log_ignore_prefixes {
            if prefix.trim().is_empty() || prefix.chars().count() > 100 {
                bail!("logIgnorePrefixes entries must be 1 to 100 characters, got \"{prefix}\"");
            }
            if !ignored_prefixes.insert(prefix) {
                bail!("ignored log prefix \"{prefix}\" is listed twice");
            }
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
                && c.name.chars().all(|ch| {
                    ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_'
                });
            if !valid {
                bail!(
                    "command name must be 1 to 32 lowercase letters, digits, - or _, got \"{}\"",
                    c.name
                );
            }
            if !names.insert(&c.name) {
                bail!("command \"{}\" is listed twice", c.name);
            }
            if c.reply.trim().is_empty() || c.reply.chars().count() > 500 {
                bail!(
                    "the reply for command \"{}\" must be 1 to 500 characters",
                    c.name
                );
            }
        }
        for (field, message) in [
            ("welcomeMessage", &self.welcome_message),
            ("farewellMessage", &self.farewell_message),
            ("banMessage", &self.ban_message),
            ("birthdayMessage", &self.birthday_message),
        ] {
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
                bail!(
                    "trigger phrases must be 1 to 100 characters, got \"{}\"",
                    t.contains
                );
            }
            if !phrases.insert(phrase.to_lowercase()) {
                bail!("trigger \"{}\" is listed twice", t.contains);
            }
            if t.reply.trim().is_empty() || t.reply.chars().count() > 500 {
                bail!(
                    "the reply for trigger \"{}\" must be 1 to 500 characters",
                    t.contains
                );
            }
            let mut trigger_channels = std::collections::BTreeSet::new();
            for channel in &t.channels {
                if !channel.starts_with("at:space/") {
                    bail!(
                        "trigger \"{}\" channels must be channel space-refs, got \"{channel}\"",
                        t.contains
                    );
                }
                if !trigger_channels.insert(channel) {
                    bail!(
                        "trigger \"{}\" channel \"{channel}\" is listed twice",
                        t.contains
                    );
                }
            }
            let mut trigger_roles = std::collections::BTreeSet::new();
            for role in &t.roles {
                if role.trim().is_empty() || role.chars().count() > 100 {
                    bail!(
                        "trigger \"{}\" roles must be 1 to 100 characters, got \"{role}\"",
                        t.contains
                    );
                }
                if !trigger_roles.insert(role.to_lowercase()) {
                    bail!("trigger \"{}\" role \"{role}\" is listed twice", t.contains);
                }
            }
        }
        let mut timed_names = std::collections::BTreeSet::new();
        for tr in &self.timed_roles {
            if tr.role.trim().is_empty() || tr.role.chars().count() > 100 {
                bail!(
                    "timedRoles role names must be 1 to 100 characters, got \"{}\"",
                    tr.role
                );
            }
            if tr.delay_seconds == 0 {
                bail!("timed role \"{}\" delay must be at least 1 second", tr.role);
            }
            if !timed_names.insert(&tr.role) {
                bail!("timed role \"{}\" is listed twice", tr.role);
            }
        }
        let mut repeater_names = std::collections::BTreeSet::new();
        for r in &self.repeaters {
            let valid = !r.name.is_empty()
                && r.name.chars().count() <= 32
                && r.name.chars().all(|ch| {
                    ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_'
                });
            if !valid {
                bail!(
                    "repeater name must be 1 to 32 lowercase letters, digits, - or _, got \"{}\"",
                    r.name
                );
            }
            if !repeater_names.insert(&r.name) {
                bail!("repeater \"{}\" is listed twice", r.name);
            }
            if !r.channel.starts_with("at:space/") {
                bail!(
                    "repeater \"{}\" channel must be a channel space-ref, got \"{}\"",
                    r.name,
                    r.channel
                );
            }
            if r.text.trim().is_empty() || r.text.chars().count() > 2000 {
                bail!(
                    "the text for repeater \"{}\" must be 1 to 2000 characters",
                    r.name
                );
            }
            if r.interval_seconds == 0 {
                bail!("repeater \"{}\" interval must be at least 1 second", r.name);
            }
        }
        if self.feeds.len() > 100 {
            bail!("feeds must have at most 100 entries");
        }
        let mut feed_names = std::collections::BTreeSet::new();
        for f in &self.feeds {
            let valid = !f.name.is_empty()
                && f.name.chars().count() <= 32
                && f.name.chars().all(|ch| {
                    ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_'
                });
            if !valid {
                bail!(
                    "feed name must be 1 to 32 lowercase letters, digits, - or _, got \"{}\"",
                    f.name
                );
            }
            if !feed_names.insert(&f.name) {
                bail!("feed \"{}\" is listed twice", f.name);
            }
            if !f.channel.starts_with("at:space/") {
                bail!(
                    "feed \"{}\" channel must be a channel space-ref, got \"{}\"",
                    f.name,
                    f.channel
                );
            }
            let source = f.source.trim();
            if source.is_empty() || source.chars().count() > 500 {
                bail!("feed \"{}\" source must be 1 to 500 characters", f.name);
            }
            if source.chars().any(char::is_whitespace) {
                bail!("feed \"{}\" source must not contain whitespace", f.name);
            }
            match f.kind {
                FeedKind::Rss => {
                    if !(source.starts_with("http://") || source.starts_with("https://")) {
                        bail!("RSS/Atom feed \"{}\" source must be an http(s) URL", f.name);
                    }
                }
                FeedKind::Bluesky => {
                    if source.starts_with("http://")
                        || source.starts_with("https://")
                        || source.contains('/')
                    {
                        bail!(
                            "Bluesky feed \"{}\" source must be an account handle or DID",
                            f.name
                        );
                    }
                }
            }
            if let Some(mention) = &f.mention {
                if mention.trim().is_empty() || mention.chars().count() > 200 {
                    bail!("feed \"{}\" mention must be 1 to 200 characters", f.name);
                }
            }
            if let Some(role) = &f.role {
                if role.trim().is_empty() || role.chars().count() > 100 {
                    bail!("feed \"{}\" role must be 1 to 100 characters", f.name);
                }
            }
        }
        if self.levels_xp_min == Some(0) {
            bail!("levelsXpMin must be at least 1");
        }
        if self.levels_xp_max == Some(0) {
            bail!("levelsXpMax must be at least 1");
        }
        if let (Some(min), Some(max)) = (self.levels_xp_min, self.levels_xp_max) {
            if min > max {
                bail!("levelsXpMin ({min}) must not be greater than levelsXpMax ({max})");
            }
        }
        if self.levels_cooldown_seconds == Some(0) {
            bail!("levelsCooldownSeconds must be at least 1");
        }
        let mut ignored = std::collections::BTreeSet::new();
        for channel in &self.levels_ignore_channels {
            if channel.trim().is_empty() || channel.chars().count() > 300 {
                bail!("levelsIgnoreChannels entries must be 1 to 300 characters");
            }
            if !ignored.insert(channel) {
                bail!("XP-ignored channel \"{channel}\" is listed twice");
            }
        }
        let mut ignored_roles = std::collections::BTreeSet::new();
        for role in &self.levels_ignore_roles {
            if role.trim().is_empty() || role.chars().count() > 100 {
                bail!("levelsIgnoreRoles entries must be 1 to 100 characters, got \"{role}\"");
            }
            if !ignored_roles.insert(role.to_lowercase()) {
                bail!("XP-ignored role \"{role}\" is listed twice");
            }
        }
        if self.levels_multipliers.len() > 50 {
            bail!("levelsMultipliers has at most 50 entries");
        }
        let mut scaled = std::collections::BTreeSet::new();
        for m in &self.levels_multipliers {
            let key = match (&m.channel, &m.role) {
                (Some(c), None) if !c.trim().is_empty() && c.chars().count() <= 300 => {
                    format!("c:{c}")
                }
                (None, Some(r)) if !r.trim().is_empty() && r.chars().count() <= 100 => {
                    format!("r:{}", r.to_lowercase())
                }
                _ => bail!(
                    "each levelsMultipliers entry needs exactly one non-empty channel or role"
                ),
            };
            if !(crate::levels::MIN_PERCENT..=crate::levels::MAX_PERCENT).contains(&m.percent) {
                bail!(
                    "levelsMultipliers percent must be {} to {}, got {}",
                    crate::levels::MIN_PERCENT,
                    crate::levels::MAX_PERCENT,
                    m.percent
                );
            }
            if !scaled.insert(key) {
                bail!("a levelsMultipliers target is listed twice");
            }
        }
        let mut reward_levels = std::collections::BTreeSet::new();
        for reward in &self.levels_rewards {
            if reward.level == 0 {
                bail!("level reward level must be at least 1");
            }
            if !reward_levels.insert(reward.level) {
                bail!("level reward for level {} is listed twice", reward.level);
            }
            if reward.role.trim().is_empty() || reward.role.chars().count() > 100 {
                bail!(
                    "level reward role names must be 1 to 100 characters, got \"{}\"",
                    reward.role
                );
            }
        }
        let mut seen_bindings = std::collections::BTreeSet::new();
        for rr in &self.reaction_roles {
            if !rr.channel.starts_with("at:space/") {
                bail!(
                    "reactionRole channel must be a channel space-ref, got \"{}\"",
                    rr.channel
                );
            }
            if rr.message.trim().is_empty()
                || rr.message.contains('/')
                || rr.message.chars().count() > 200
            {
                bail!(
                    "reactionRole message must be a record key, got \"{}\"",
                    rr.message
                );
            }
            if rr.emoji.trim().is_empty() || rr.emoji.chars().count() > 64 {
                bail!(
                    "reactionRole emoji must be 1 to 64 characters, got \"{}\"",
                    rr.emoji
                );
            }
            if rr.role.trim().is_empty() || rr.role.chars().count() > 100 {
                bail!(
                    "reactionRole role names must be 1 to 100 characters, got \"{}\"",
                    rr.role
                );
            }
            if !seen_bindings.insert((
                rr.channel.as_str(),
                rr.message.as_str(),
                rr.emoji.as_str(),
                rr.role.as_str(),
            )) {
                bail!(
                    "reaction role for {} on {} with {} is listed twice",
                    rr.role,
                    rr.message,
                    rr.emoji
                );
            }
        }
        if let Some(emoji) = &self.starboard_emoji {
            if emoji.trim().is_empty() || emoji.chars().count() > 64 {
                bail!("starboardEmoji must be 1 to 64 characters, got \"{emoji}\"");
            }
        }
        if self.starboard_threshold == Some(0) {
            bail!("starboardThreshold must be at least 1");
        }
        Ok(())
    }

    /// The accounts this space follows: the list's members plus the explicit DIDs, without repeats.
    pub fn follow_set(&self, list_members: &[String]) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        list_members
            .iter()
            .chain(self.dids.iter())
            .filter(|d| seen.insert((*d).clone()))
            .cloned()
            .collect()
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
pub async fn get(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
) -> Result<Option<SpaceSettings>> {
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
        Err(e) if crate::atp::has_code(&e, "RecordNotFound") => Ok(None),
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
    #[test]
    fn spam_limits_are_bounded() {
        let mut s = sample();
        s.automod_spam_max = Some(0);
        assert!(s.validate().is_err());
        s.automod_spam_max = Some(5);
        s.automod_spam_window_secs = Some(3601);
        assert!(s.validate().is_err());
        s.automod_spam_window_secs = Some(30);
        assert!(s.validate().is_ok());
    }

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
            log_message_channel: None,
            log_member_channel: None,
            log_join_channel: None,
            log_server_channel: None,
            log_ignore_channels: vec![],
            log_ignore_members: vec![],
            log_ignore_prefixes: vec![],
            join_roles: vec![],
            log_messages: false,
            warn_threshold: None,
            warn_action: None,
            warn_tempban_secs: None,
            warn_window_secs: None,
            automod_ignore_channels: vec![],
            automod_ignore_members: vec![],
            automod_ignore_roles: vec![],
            automod_ignore_moderators: false,
            automod_caps: false,
            automod_links: false,
            automod_spam_max: None,
            automod_duplicates: None,
            automod_mentions: None,
            automod_spam_window_secs: None,
            commands: vec![],
            welcome_message: None,
            farewell_channel: None,
            farewell_message: None,
            ban_message: None,
            birthday_channel: None,
            birthday_message: None,
            sticky_roles: false,
            sticky_role_blacklist: vec![],
            automod_words: vec![],
            automod_action: None,
            triggers: vec![],
            reaction_roles: vec![],
            timed_roles: vec![],
            repeaters: vec![],
            feeds: vec![],
            levels_enabled: false,
            levels_xp_min: None,
            levels_xp_max: None,
            levels_cooldown_seconds: None,
            levels_rewards: vec![],
            levels_ignore_channels: vec![],
            levels_ignore_roles: vec![],
            levels_multipliers: vec![],
            suggestions_channel: None,
            suggestions_log_channel: None,
            suggestions_anonymous: false,
            reports_channel: None,
            starboard_channel: None,
            starboard_emoji: None,
            starboard_threshold: None,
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
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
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
        assert_eq!(
            s.follow_set(&list),
            vec!["did:plc:b", "did:plc:c", "did:plc:a"]
        );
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
        s.announce_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into());
        assert!(s.validate().is_ok());
        s.announce_channel = Some("https://example.test/not-a-channel".into());
        assert!(s.validate().is_err());
    }

    #[test]
    fn reaction_roles_and_timed_roles_validate() {
        let mut s = sample();
        s.reaction_roles.push(ReactionRole {
            channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4a".into(),
            message: "3n4msg".into(),
            emoji: "🎨".into(),
            role: "Artist".into(),
            mode: ReactionRoleMode::Normal,
        });
        s.timed_roles.push(TimedRole {
            role: "Member".into(),
            delay_seconds: 60,
        });
        assert!(s.validate().is_ok());

        let mut bad = s.clone();
        bad.reaction_roles[0].emoji = "  ".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.timed_roles[0].delay_seconds = 0;
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.timed_roles.push(TimedRole {
            role: "Member".into(),
            delay_seconds: 10,
        });
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.suggestions_channel = Some("nope".into());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn split_log_channels_and_ignore_lists_validate() {
        let mut s = sample();
        let channel = "at:space/did:plc:space/social.colibri.beta.channel.text/3n4log";
        s.log_channel = Some(channel.into());
        s.log_message_channel = Some(channel.into());
        s.log_member_channel = Some(channel.into());
        s.log_join_channel = Some(channel.into());
        s.log_server_channel = Some(channel.into());
        s.log_ignore_channels = vec![channel.into()];
        s.log_ignore_members = vec!["did:plc:noisy".into()];
        s.log_ignore_prefixes = vec!["!".into(), "/".into()];
        assert!(s.validate().is_ok());

        let mut bad = s.clone();
        bad.log_message_channel = Some("not-a-channel".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_member_channel = Some("nope".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_join_channel = Some("nope".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_server_channel = Some("nope".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_ignore_channels = vec!["nope".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_ignore_channels = vec![channel.into(), channel.into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_ignore_members = vec!["alice.example".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_ignore_members = vec!["did:plc:a".into(), "did:plc:a".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_ignore_prefixes = vec!["  ".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.log_ignore_prefixes = vec!["!".into(), "!".into()];
        assert!(bad.validate().is_err());
    }

    #[test]
    fn warn_threshold_settings_validate_and_round_trip() {
        let mut s = sample();
        s.warn_threshold = Some(3);
        s.warn_action = Some(WarnAction::Tempban);
        s.warn_tempban_secs = Some(86_400);
        s.warn_window_secs = Some(604_800);
        s.validate().unwrap();
        let record = s.to_record();
        assert_eq!(record["warnAction"], "tempban");
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), s);

        let mut bad = s.clone();
        bad.warn_threshold = Some(0);
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.warn_action = None;
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.warn_threshold = None;
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.warn_tempban_secs = None;
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.warn_window_secs = Some(30);
        assert!(bad.validate().is_err());
        let mut kick = s;
        kick.warn_action = Some(WarnAction::Kick);
        kick.warn_tempban_secs = None;
        kick.validate().unwrap();

        assert!(sample().to_record().get("warnThreshold").is_none());
    }

    #[test]
    fn automod_exemptions_validate_and_round_trip() {
        let mut s = sample();
        s.automod_ignore_channels =
            vec!["at:space/did:plc:space/social.colibri.beta.channel.text/a".into()];
        s.automod_ignore_members = vec!["did:plc:trusted".into()];
        s.automod_ignore_roles = vec!["Regulars".into()];
        s.automod_ignore_moderators = true;
        s.validate().unwrap();
        let record = s.to_record();
        assert_eq!(record["automodIgnoreMembers"][0], "did:plc:trusted");
        assert_eq!(record["automodIgnoreModerators"], true);
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), s);

        let mut bad = s.clone();
        bad.automod_ignore_channels = vec!["general".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.automod_ignore_members = vec!["alice.example".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.automod_ignore_members = vec!["did:plc:a".into(), "did:plc:a".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.automod_ignore_roles = vec!["Regulars".into(), "regulars".into()];
        assert!(bad.validate().is_err());
        let mut bad = s;
        bad.automod_ignore_roles = vec![" ".into()];
        assert!(bad.validate().is_err());

        assert!(sample()
            .to_record()
            .get("automodIgnoreModerators")
            .is_none());
    }

    #[test]
    fn command_and_trigger_extensions_validate_and_round_trip() {
        let channel = "at:space/did:plc:space/social.colibri.beta.channel.text/3n4a";
        let mut s = sample();
        s.commands.push(Command {
            name: "rules".into(),
            reply: "# Rules\n- Be kind".into(),
            rich: true,
        });
        s.triggers.push(Trigger {
            contains: "hello".into(),
            reply: "Hi {user}".into(),
            mode: TriggerMode::Exact,
            channels: vec![channel.into()],
            roles: vec!["Moderator".into()],
            rich: true,
        });
        assert!(s.validate().is_ok());
        let record = s.to_record();
        assert_eq!(record["commands"][0]["rich"], true);
        assert_eq!(record["triggers"][0]["mode"], "exact");
        assert_eq!(record["triggers"][0]["channels"][0], channel);
        assert_eq!(record["triggers"][0]["roles"][0], "Moderator");
        assert_eq!(record["triggers"][0]["rich"], true);
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), s);

        let legacy = json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc",
            "commands": [{ "name": "rules", "reply": "Be kind." }],
            "triggers": [{ "contains": "hello", "reply": "Hi" }]
        });
        let decoded = SpaceSettings::from_record(&legacy).unwrap();
        assert!(!decoded.commands[0].rich);
        assert_eq!(decoded.triggers[0].mode, TriggerMode::Contains);
        assert!(decoded.triggers[0].channels.is_empty());
        assert!(decoded.triggers[0].roles.is_empty());
        assert!(!decoded.triggers[0].rich);

        let command = Command {
            name: "x".into(),
            reply: "y".into(),
            rich: false,
        };
        assert!(serde_json::to_value(command).unwrap().get("rich").is_none());
        let trigger = Trigger {
            contains: "x".into(),
            reply: "y".into(),
            mode: TriggerMode::Contains,
            channels: vec![],
            roles: vec![],
            rich: false,
        };
        let trigger = serde_json::to_value(trigger).unwrap();
        for field in ["mode", "channels", "roles", "rich"] {
            assert!(trigger.get(field).is_none(), "default {field} is omitted");
        }

        let mut bad = s.clone();
        bad.triggers[0].channels = vec!["not-a-channel".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.triggers[0].channels.push(channel.into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.triggers[0].roles = vec!["  ".into()];
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.triggers[0].roles = vec!["Moderator".into(), "moderator".into()];
        assert!(bad.validate().is_err());
    }

    #[test]
    fn levels_settings_validate_round_trip_and_fall_back_to_defaults() {
        let mut s = sample();
        assert_eq!(
            s.levels_rules(),
            crate::levels::Rules {
                xp_min: 15,
                xp_max: 25,
                cooldown_seconds: 60
            }
        );
        let legacy = json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc"
        });
        let decoded = SpaceSettings::from_record(&legacy).unwrap();
        assert!(!decoded.levels_enabled);
        assert!(decoded.levels_rewards.is_empty());

        s.levels_enabled = true;
        s.levels_xp_min = Some(10);
        s.levels_xp_max = Some(30);
        s.levels_cooldown_seconds = Some(45);
        s.levels_rewards.push(LevelReward {
            level: 1,
            role: "Supporter".into(),
        });
        s.levels_rewards.push(LevelReward {
            level: 5,
            role: "Regular".into(),
        });
        assert!(s.validate().is_ok());
        assert_eq!(
            s.levels_rules(),
            crate::levels::Rules {
                xp_min: 10,
                xp_max: 30,
                cooldown_seconds: 45
            }
        );
        let record = s.to_record();
        assert_eq!(record["levelsEnabled"], true);
        assert_eq!(record["levelsXpMin"], 10);
        assert_eq!(record["levelsXpMax"], 30);
        assert_eq!(record["levelsCooldownSeconds"], 45);
        assert_eq!(record["levelsRewards"][0]["level"], 1);
        assert_eq!(record["levelsRewards"][0]["role"], "Supporter");
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), s);

        let mut bad = s.clone();
        bad.levels_xp_min = Some(0);
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.levels_xp_max = Some(0);
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.levels_xp_min = Some(50);
        bad.levels_xp_max = Some(25);
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.levels_cooldown_seconds = Some(0);
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.levels_rewards[0].level = 0;
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.levels_rewards.push(LevelReward {
            level: 5,
            role: "Other".into(),
        });
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.levels_rewards[0].role = "  ".into();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn repeaters_validate_and_round_trip_with_backward_compatible_defaults() {
        let channel = "at:space/did:plc:space/social.colibri.beta.channel.text/3n4general";
        let mut s = sample();
        s.repeaters.push(Repeater {
            name: "daily-rules".into(),
            channel: channel.into(),
            text: "Rules: {space}".into(),
            interval_seconds: 86_400,
            rich: true,
            enabled: true,
        });
        assert!(s.validate().is_ok());
        let record = s.to_record();
        assert_eq!(record["repeaters"][0]["name"], "daily-rules");
        assert_eq!(record["repeaters"][0]["channel"], channel);
        assert_eq!(record["repeaters"][0]["text"], "Rules: {space}");
        assert_eq!(record["repeaters"][0]["intervalSeconds"], 86_400);
        assert_eq!(record["repeaters"][0]["rich"], true);
        assert!(
            record["repeaters"][0].get("enabled").is_none(),
            "enabled=true is omitted"
        );
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), s);

        let legacy = json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc"
        });
        assert!(SpaceSettings::from_record(&legacy)
            .unwrap()
            .repeaters
            .is_empty());

        let legacy_repeater = json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc",
            "repeaters": [{ "name": "old", "channel": channel, "text": "Hi", "intervalSeconds": 60 }]
        });
        let decoded = SpaceSettings::from_record(&legacy_repeater).unwrap();
        assert!(!decoded.repeaters[0].rich);
        assert!(decoded.repeaters[0].enabled);
        let mut disabled = s.clone();
        disabled.repeaters[0].enabled = false;
        assert_eq!(disabled.to_record()["repeaters"][0]["enabled"], false);
        assert_eq!(
            SpaceSettings::from_record(&disabled.to_record()).unwrap(),
            disabled
        );

        let mut bad = s.clone();
        bad.repeaters[0].name = "Bad Name".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.repeaters.push(Repeater {
            name: "daily-rules".into(),
            ..s.repeaters[0].clone()
        });
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.repeaters[0].channel = "nope".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.repeaters[0].text = "  ".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.repeaters[0].interval_seconds = 0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn reports_channel_must_be_a_channel_space_ref() {
        let mut s = sample();
        s.reports_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4rep".into());
        assert!(s.validate().is_ok());
        s.reports_channel = Some("https://example.test/not-a-channel".into());
        assert!(s.validate().is_err());
    }

    #[test]
    fn starboard_settings_validate_and_fall_back_to_defaults() {
        let mut s = sample();
        assert_eq!(s.starboard_emoji(), "⭐");
        assert_eq!(s.starboard_threshold(), 3);
        s.starboard_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4sb".into());
        s.starboard_emoji = Some("🌟".into());
        s.starboard_threshold = Some(5);
        assert!(s.validate().is_ok());
        assert_eq!(s.starboard_emoji(), "🌟");
        assert_eq!(s.starboard_threshold(), 5);

        let mut bad = s.clone();
        bad.starboard_channel = Some("nope".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.starboard_emoji = Some("  ".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.starboard_threshold = Some(0);
        assert!(bad.validate().is_err());
    }

    #[test]
    fn feeds_validate_round_trip_and_default_to_absent() {
        let channel = "at:space/did:plc:space/social.colibri.beta.channel.text/3n4feed";
        let mut s = sample();
        s.feeds.push(Feed {
            name: "blog".into(),
            kind: FeedKind::Rss,
            source: "https://example.test/feed.xml".into(),
            channel: channel.into(),
            mention: Some("@updates".into()),
            role: Some("Supporter".into()),
            enabled: true,
        });
        s.feeds.push(Feed {
            name: "alice".into(),
            kind: FeedKind::Bluesky,
            source: "alice.bsky.social".into(),
            channel: channel.into(),
            mention: None,
            role: None,
            enabled: false,
        });
        assert!(s.validate().is_ok());
        let record = s.to_record();
        assert_eq!(record["feeds"][0]["kind"], "rss");
        assert_eq!(record["feeds"][1]["kind"], "bluesky");
        assert!(
            record["feeds"][0].get("enabled").is_none(),
            "enabled=true is omitted"
        );
        assert_eq!(record["feeds"][1]["enabled"], false);
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), s);

        let legacy = json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc"
        });
        assert!(SpaceSettings::from_record(&legacy)
            .unwrap()
            .feeds
            .is_empty());

        let legacy_feed = json!({
            "space": "did:plc:space",
            "roleName": "Supporter",
            "list": "at://did:plc:bot/app.bsky.graph.list/3kabc",
            "feeds": [{
                "name": "blog",
                "kind": "rss",
                "source": "https://example.test/feed.xml",
                "channel": channel
            }]
        });
        let decoded = SpaceSettings::from_record(&legacy_feed).unwrap();
        assert!(decoded.feeds[0].enabled);

        let mut bad = s.clone();
        bad.feeds[0].name = "Bad Name".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.feeds[1].name = "blog".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.feeds[0].channel = "nope".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.feeds[0].source = "ftp://example.test/feed".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.feeds[1].source = "https://bsky.app/profile/alice".into();
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.feeds[0].mention = Some("  ".into());
        assert!(bad.validate().is_err());
        let mut bad = s.clone();
        bad.feeds[0].role = Some("  ".into());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn xp_controls_validate_round_trip_and_convert() {
        let mut s = sample();
        assert_eq!(s.levels_controls(), crate::levels::Controls::default());
        s.levels_ignore_channels = vec!["at:space/quiet".into()];
        s.levels_ignore_roles = vec!["Muted".into()];
        s.levels_multipliers = vec![
            LevelMultiplier {
                channel: Some("at:space/boost".into()),
                role: None,
                percent: 150,
            },
            LevelMultiplier {
                channel: None,
                role: Some("Supporter".into()),
                percent: 200,
            },
        ];
        s.validate().unwrap();
        let record = s.to_record();
        assert_eq!(record["levelsMultipliers"][1]["percent"], 200);
        let decoded: SpaceSettings = serde_json::from_value(record).unwrap();
        assert_eq!(decoded, s);
        assert_eq!(
            decoded
                .levels_controls()
                .percent("at:space/boost", &["supporter".into()]),
            Some(300)
        );
        assert_eq!(
            decoded.levels_controls().percent("at:space/quiet", &[]),
            None
        );

        let mut bad = s.clone();
        bad.levels_multipliers[0].percent = 9;
        assert!(bad.validate().is_err());
        bad.levels_multipliers[0].percent = 501;
        assert!(bad.validate().is_err());
        let mut both = s.clone();
        both.levels_multipliers[0].role = Some("X".into());
        assert!(both.validate().is_err());
        let mut neither = s.clone();
        neither.levels_multipliers[0].channel = None;
        assert!(neither.validate().is_err());
        let mut twice = s.clone();
        twice.levels_multipliers.push(LevelMultiplier {
            channel: None,
            role: Some("SUPPORTER".into()),
            percent: 120,
        });
        assert!(twice.validate().is_err());
        let mut dup = s.clone();
        dup.levels_ignore_roles.push("muted".into());
        assert!(dup.validate().is_err());
        let mut empty = s.clone();
        empty.levels_ignore_channels = vec![" ".into()];
        assert!(empty.validate().is_err());
    }

    #[test]
    fn duplicate_and_mention_limits_validate_and_round_trip() {
        let mut s = sample();
        s.automod_duplicates = Some(3);
        s.automod_mentions = Some(5);
        s.validate().unwrap();
        let record = s.to_record();
        assert_eq!(record["automodDuplicates"], 3);
        assert_eq!(record["automodMentions"], 5);
        let decoded: SpaceSettings = serde_json::from_value(record).unwrap();
        assert_eq!(decoded, s);
        s.automod_duplicates = Some(0);
        assert!(s.validate().is_err());
        s.automod_duplicates = Some(21);
        assert!(s.validate().is_err());
        s.automod_duplicates = None;
        s.automod_mentions = Some(0);
        assert!(s.validate().is_err());
        s.automod_mentions = Some(101);
        assert!(s.validate().is_err());
    }
}
