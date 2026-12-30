//! Log lines for a space's log channels: messages, members, joins/leaves and
//! server changes, with per-category channels and ignore filters.

use crate::colibri::{self, Session, Write};
use crate::events::Change;
use crate::settings::SpaceSettings;
use anyhow::Result;

/// Which kind of event is being logged. Each category can have its own channel;
/// categories without one fall back to the single `logChannel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Message,
    Member,
    Join,
    Server,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Member => "member",
            Self::Join => "join/leave",
            Self::Server => "server",
        }
    }
}

/// The logging settings captured at start-up: split channels and ignore lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogConfig {
    pub default_channel: Option<String>,
    pub message_channel: Option<String>,
    pub member_channel: Option<String>,
    pub join_channel: Option<String>,
    pub server_channel: Option<String>,
    pub ignore_channels: Vec<String>,
    pub ignore_members: Vec<String>,
    pub ignore_prefixes: Vec<String>,
    pub log_messages: bool,
}

impl LogConfig {
    pub fn from_settings(settings: &SpaceSettings) -> Self {
        Self {
            default_channel: settings.log_channel.clone(),
            message_channel: settings.log_message_channel.clone(),
            member_channel: settings.log_member_channel.clone(),
            join_channel: settings.log_join_channel.clone(),
            server_channel: settings.log_server_channel.clone(),
            ignore_channels: settings.log_ignore_channels.clone(),
            ignore_members: settings.log_ignore_members.clone(),
            ignore_prefixes: settings.log_ignore_prefixes.clone(),
            log_messages: settings.log_messages,
        }
    }

    /// Whether any log channel is configured at all.
    pub fn has_channel(&self) -> bool {
        self.channel_for(Category::Message).is_some()
            || self.channel_for(Category::Member).is_some()
            || self.channel_for(Category::Join).is_some()
            || self.channel_for(Category::Server).is_some()
    }

    /// The channel for a category, falling back to the single default channel.
    pub fn channel_for(&self, category: Category) -> Option<&str> {
        let specific = match category {
            Category::Message => self.message_channel.as_deref(),
            Category::Member => self.member_channel.as_deref(),
            Category::Join => self.join_channel.as_deref(),
            Category::Server => self.server_channel.as_deref(),
        };
        specific.or(self.default_channel.as_deref())
    }

    pub fn is_ignored_channel(&self, channel: &str) -> bool {
        self.ignore_channels
            .iter()
            .any(|ignored| ignored == channel)
    }

    pub fn is_ignored_member(&self, member: &str) -> bool {
        self.ignore_members.iter().any(|ignored| ignored == member)
    }

    pub fn is_ignored_prefix(&self, text: &str) -> bool {
        let trimmed = text.trim_start();
        self.ignore_prefixes
            .iter()
            .any(|prefix| !prefix.is_empty() && trimmed.starts_with(prefix.as_str()))
    }

    /// The channel this event should be written to, or `None` when the event is
    /// ignored or no channel is configured for its category.
    pub fn target(
        &self,
        category: Category,
        channel: Option<&str>,
        member: Option<&str>,
        text: Option<&str>,
    ) -> Option<&str> {
        if channel.is_some_and(|channel| self.is_ignored_channel(channel)) {
            return None;
        }
        if member.is_some_and(|member| self.is_ignored_member(member)) {
            return None;
        }
        if text.is_some_and(|text| self.is_ignored_prefix(text)) {
            return None;
        }
        let target = self.channel_for(category)?;
        // Never echo message logs back into the channel the message came from.
        if category == Category::Message && channel == Some(target) {
            return None;
        }
        Some(target)
    }
}

/// One event to log: which category it belongs to, what it is about (for the
/// ignore lists), and the formatted line.
#[derive(Debug, Clone, Copy)]
pub struct LogEntry<'a> {
    pub category: Category,
    pub channel: Option<&'a str>,
    pub member: Option<&'a str>,
    pub text: Option<&'a str>,
    pub line: &'a str,
}

/// Posts `entry` to the configured channel for its category, honouring the
/// ignore lists and the session's dry-run flag. `None` means nothing was posted
/// (ignored or no channel configured).
pub async fn log_event(
    http: &reqwest::Client,
    session: &Session,
    config: &LogConfig,
    entry: LogEntry<'_>,
) -> Result<Option<Write>> {
    let Some(channel) = config.target(entry.category, entry.channel, entry.member, entry.text)
    else {
        return Ok(None);
    };
    Ok(Some(
        colibri::post_message(http, session, channel, &format!("📝 {}", entry.line)).await?,
    ))
}

fn clip(text: &str) -> String {
    let short: String = text.chars().take(200).collect();
    let ellipsis = if text.chars().count() > 200 {
        "…"
    } else {
        ""
    };
    format!("{short}{ellipsis}")
}

fn short_channel(channel: &str) -> &str {
    channel.rsplit('/').next().unwrap_or(channel)
}

/// The log line for a message in a text channel: who wrote it, where, and the start of the text.
pub fn message_line(did: &str, channel: &str, text: &str) -> String {
    format!("💬 {did} in {}: {}", short_channel(channel), clip(text))
}

/// The log line for an edited message: the old text and the new text.
pub fn edit_line(did: &str, channel: &str, before: &str, after: &str) -> String {
    format!(
        "✏️ {did} in {} edited: {} → {}",
        short_channel(channel),
        clip(before),
        clip(after)
    )
}

/// The log line for a deleted message, with its last known text when available.
pub fn delete_line(did: &str, channel: &str, text: Option<&str>) -> String {
    match text {
        Some(text) => format!(
            "🗑️ {did} in {} deleted: {}",
            short_channel(channel),
            clip(text)
        ),
        None => format!("🗑️ {did} in {} deleted a message", short_channel(channel)),
    }
}

/// The log line for a member joining the space.
pub fn join_line(did: &str) -> String {
    format!("joined: {did}")
}

/// The log line for a member leaving the space.
pub fn leave_line(did: &str) -> String {
    format!("left: {did}")
}

/// The log line for a member update that did not change their roles.
pub fn member_update_line(did: &str) -> String {
    format!("member updated: {did}")
}

/// The log line for role changes on one member. Role labels are names when known.
pub fn role_change_line(did: &str, added: &[String], removed: &[String]) -> String {
    if added.is_empty() && removed.is_empty() {
        return member_update_line(did);
    }
    let mut parts = Vec::new();
    if !added.is_empty() {
        parts.push(format!("+{}", added.join(", ")));
    }
    if !removed.is_empty() {
        parts.push(format!("-{}", removed.join(", ")));
    }
    format!("roles changed for {did}: {}", parts.join(" "))
}

/// The log line for a moderation action (ban, unban, kick).
pub fn moderation_line(
    action: &str,
    subject: &str,
    moderator: &str,
    reason: Option<&str>,
) -> String {
    let by = if moderator.trim().is_empty() {
        String::new()
    } else {
        format!(" by {moderator}")
    };
    let suffix = reason
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(|reason| format!(": {}", clip(reason)))
        .unwrap_or_default();
    format!("{action} {subject}{by}{suffix}")
}

/// The log line for a channel being created, updated or deleted.
pub fn channel_event_line(change: Change, channel: &str, name: Option<&str>) -> String {
    let where_ = short_channel(channel);
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("channel {}: {name} ({where_})", change.past_tense()),
        None => format!("channel {}: {where_}", change.past_tense()),
    }
}

/// The log line for a role being created, updated or deleted.
pub fn role_event_line(change: Change, rkey: &str, name: Option<&str>) -> String {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("role {}: {name} ({rkey})", change.past_tense()),
        None => format!("role {}: {rkey}", change.past_tense()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SpaceSettings;

    const DEFAULT: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3ndefault";
    const MESSAGE: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3nmessage";
    const MEMBER: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3nmember";
    const JOIN: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3njoin";
    const SERVER: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3nserver";
    const IGNORED: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3nignored";
    const CHANNEL: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";

    fn settings() -> SpaceSettings {
        SpaceSettings {
            space: "did:plc:space".into(),
            role_name: "Supporter".into(),
            list: "at://did:plc:bot/app.bsky.graph.list/3kabc".into(),
            dids: vec![],
            announce_channel: None,
            welcome_channel: None,
            farewell_channel: None,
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
    fn a_space_without_a_log_channel_has_none() {
        let s = settings();
        let config = LogConfig::from_settings(&s);
        assert!(!config.has_channel());
        for category in [
            Category::Message,
            Category::Member,
            Category::Join,
            Category::Server,
        ] {
            assert_eq!(config.channel_for(category), None);
        }
    }

    #[test]
    fn split_channels_fall_back_to_the_single_log_channel() {
        let mut s = settings();
        s.log_channel = Some(DEFAULT.into());
        s.log_message_channel = Some(MESSAGE.into());
        let config = LogConfig::from_settings(&s);
        assert!(config.has_channel());
        assert_eq!(config.channel_for(Category::Message), Some(MESSAGE));
        assert_eq!(config.channel_for(Category::Member), Some(DEFAULT));
        assert_eq!(config.channel_for(Category::Join), Some(DEFAULT));
        assert_eq!(config.channel_for(Category::Server), Some(DEFAULT));

        s.log_member_channel = Some(MEMBER.into());
        s.log_join_channel = Some(JOIN.into());
        s.log_server_channel = Some(SERVER.into());
        let config = LogConfig::from_settings(&s);
        assert_eq!(config.channel_for(Category::Message), Some(MESSAGE));
        assert_eq!(config.channel_for(Category::Member), Some(MEMBER));
        assert_eq!(config.channel_for(Category::Join), Some(JOIN));
        assert_eq!(config.channel_for(Category::Server), Some(SERVER));

        // A split channel works even without the default channel.
        s.log_channel = None;
        let config = LogConfig::from_settings(&s);
        assert!(config.has_channel());
        assert_eq!(config.channel_for(Category::Message), Some(MESSAGE));
    }

    #[test]
    fn ignore_lists_suppress_matching_events() {
        let mut s = settings();
        s.log_channel = Some(DEFAULT.into());
        s.log_message_channel = Some(MESSAGE.into());
        s.log_ignore_channels = vec![IGNORED.into()];
        s.log_ignore_members = vec!["did:plc:noisy".into()];
        s.log_ignore_prefixes = vec!["!".into(), "/".into()];
        let config = LogConfig::from_settings(&s);

        assert_eq!(
            config.target(
                Category::Message,
                Some(IGNORED),
                Some("did:plc:a"),
                Some("hello")
            ),
            None
        );
        assert_eq!(
            config.target(
                Category::Message,
                Some(CHANNEL),
                Some("did:plc:noisy"),
                Some("hello")
            ),
            None
        );
        assert_eq!(
            config.target(
                Category::Message,
                Some(CHANNEL),
                Some("did:plc:a"),
                Some("!help")
            ),
            None
        );
        assert_eq!(
            config.target(
                Category::Message,
                Some(CHANNEL),
                Some("did:plc:a"),
                Some("  !help")
            ),
            None
        );
        assert_eq!(
            config.target(
                Category::Message,
                Some(CHANNEL),
                Some("did:plc:a"),
                Some("/rules")
            ),
            None
        );
        assert_eq!(
            config.target(
                Category::Message,
                Some(CHANNEL),
                Some("did:plc:a"),
                Some("hello !")
            ),
            Some(MESSAGE)
        );
        // Never echo message logs into the channel the message came from.
        assert_eq!(
            config.target(
                Category::Message,
                Some(MESSAGE),
                Some("did:plc:a"),
                Some("hello")
            ),
            None
        );
        assert_eq!(
            config.target(Category::Join, None, Some("did:plc:noisy"), None),
            None
        );
        assert_eq!(
            config.target(Category::Join, None, Some("did:plc:a"), None),
            Some(DEFAULT)
        );
        assert_eq!(
            config.target(Category::Server, Some(IGNORED), None, None),
            None
        );
        assert_eq!(
            config.target(Category::Server, Some(CHANNEL), None, None),
            Some(DEFAULT)
        );
    }

    #[test]
    fn message_edit_and_delete_lines_name_the_author_channel_and_text() {
        assert_eq!(
            message_line("did:plc:a", CHANNEL, "hello"),
            "💬 did:plc:a in 3n4a: hello"
        );
        assert_eq!(
            edit_line("did:plc:a", CHANNEL, "old", "new"),
            "✏️ did:plc:a in 3n4a edited: old → new"
        );
        assert_eq!(
            delete_line("did:plc:a", CHANNEL, Some("gone")),
            "🗑️ did:plc:a in 3n4a deleted: gone"
        );
        assert_eq!(
            delete_line("did:plc:a", CHANNEL, None),
            "🗑️ did:plc:a in 3n4a deleted a message"
        );
    }

    #[test]
    fn member_join_leave_and_update_lines_are_formatted() {
        assert_eq!(join_line("did:plc:a"), "joined: did:plc:a");
        assert_eq!(leave_line("did:plc:a"), "left: did:plc:a");
        assert_eq!(member_update_line("did:plc:a"), "member updated: did:plc:a");
        assert_eq!(
            role_change_line("did:plc:a", &["Supporter".into()], &["Member".into()]),
            "roles changed for did:plc:a: +Supporter -Member"
        );
        assert_eq!(
            role_change_line("did:plc:a", &["Supporter".into()], &[]),
            "roles changed for did:plc:a: +Supporter"
        );
        assert_eq!(
            role_change_line("did:plc:a", &[], &["Member".into()]),
            "roles changed for did:plc:a: -Member"
        );
        assert_eq!(
            role_change_line("did:plc:a", &[], &[]),
            "member updated: did:plc:a"
        );
    }

    #[test]
    fn moderation_channel_and_role_lines_are_formatted() {
        assert_eq!(
            moderation_line("ban", "did:plc:a", "did:plc:m", Some("spam")),
            "ban did:plc:a by did:plc:m: spam"
        );
        assert_eq!(
            moderation_line("unban", "did:plc:a", "did:plc:m", None),
            "unban did:plc:a by did:plc:m"
        );
        assert_eq!(
            moderation_line("kick", "did:plc:a", "did:plc:m", Some("  ")),
            "kick did:plc:a by did:plc:m"
        );
        assert_eq!(
            channel_event_line(Change::Create, CHANNEL, Some("general")),
            "channel created: general (3n4a)"
        );
        assert_eq!(
            channel_event_line(Change::Update, CHANNEL, Some("")),
            "channel updated: 3n4a"
        );
        assert_eq!(
            channel_event_line(Change::Delete, CHANNEL, None),
            "channel deleted: 3n4a"
        );
        assert_eq!(
            role_event_line(Change::Create, "3role", Some("Moderator")),
            "role created: Moderator (3role)"
        );
        assert_eq!(
            role_event_line(Change::Update, "3role", Some("Moderator")),
            "role updated: Moderator (3role)"
        );
        assert_eq!(
            role_event_line(Change::Delete, "3role", None),
            "role deleted: 3role"
        );
    }

    #[tokio::test]
    async fn dry_run_log_event_returns_dry_run_and_sends_nothing() {
        let http = reqwest::Client::new();
        // Points nowhere: a dry run must not connect.
        let session = Session {
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
        };
        let mut s = settings();
        s.log_channel = Some(DEFAULT.into());
        s.log_ignore_members = vec!["did:plc:ignored".into()];
        let config = LogConfig::from_settings(&s);
        let entry = LogEntry {
            category: Category::Member,
            channel: None,
            member: Some("did:plc:a"),
            text: None,
            line: "ban did:plc:a by did:plc:m",
        };
        assert_eq!(
            log_event(&http, &session, &config, entry).await.unwrap(),
            Some(Write::DryRun)
        );

        let ignored = LogEntry {
            member: Some("did:plc:ignored"),
            ..entry
        };
        assert_eq!(
            log_event(&http, &session, &config, ignored).await.unwrap(),
            None
        );
    }
}
