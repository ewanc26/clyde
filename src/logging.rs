//! Log lines for a space's log channel: membership, moderation and message events.

use crate::colibri::{self, Session, Write};
use crate::settings::SpaceSettings;
use anyhow::Result;

fn clip(text: &str) -> String {
    let short: String = text.chars().take(200).collect();
    let ellipsis = if text.chars().count() > 200 { "…" } else { "" };
    format!("{short}{ellipsis}")
}

/// The log line for a message in a text channel: who wrote it, where, and the start of the text.
pub fn message_line(did: &str, channel: &str, text: &str) -> String {
    let where_ = channel.rsplit('/').next().unwrap_or(channel);
    format!("💬 {did} in {where_}: {}", clip(text))
}

/// The log line for an edited message: the old text and the new text.
pub fn edit_line(did: &str, channel: &str, before: &str, after: &str) -> String {
    let where_ = channel.rsplit('/').next().unwrap_or(channel);
    format!("✏️ {did} in {where_} edited: {} → {}", clip(before), clip(after))
}

/// The log line for a deleted message, with its last known text when available.
pub fn delete_line(did: &str, channel: &str, text: Option<&str>) -> String {
    let where_ = channel.rsplit('/').next().unwrap_or(channel);
    match text {
        Some(text) => format!("🗑️ {did} in {where_} deleted: {}", clip(text)),
        None => format!("🗑️ {did} in {where_} deleted a message"),
    }
}

/// Posts `text` to the space's log channel. `None` means there is no log channel.
pub async fn log_line(http: &reqwest::Client, session: &Session, settings: &SpaceSettings, text: &str) -> Result<Option<Write>> {
    let Some(channel) = &settings.log_channel else { return Ok(None) };
    Ok(Some(colibri::post_message(http, session, channel, &format!("📝 {text}")).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SpaceSettings;

    #[test]
    fn a_space_without_a_log_channel_has_none() {
        let s = SpaceSettings {
            space: "did:plc:space".into(),
            role_name: "Supporter".into(),
            list: "at://did:plc:bot/app.bsky.graph.list/3kabc".into(),
            dids: vec![],
            announce_channel: None,
            welcome_channel: None,
            farewell_channel: None,
            log_channel: None,
            join_roles: vec![],
            log_messages: false,
            commands: vec![],
            welcome_message: None,
            farewell_message: None,
            sticky_roles: false,
            sticky_role_blacklist: vec![],
            automod_words: vec![],
            automod_action: None,
            triggers: vec![],
            reaction_roles: vec![],
            timed_roles: vec![],
            suggestions_channel: None,
            suggestions_log_channel: None,
            suggestions_anonymous: false,
            reports_channel: None,
            starboard_channel: None,
            starboard_emoji: None,
            starboard_threshold: None,
        };
        assert!(s.log_channel.is_none());
    }

    #[test]
    fn edit_and_delete_lines_name_the_author_channel_and_text() {
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4abc";
        assert_eq!(edit_line("did:plc:a", channel, "old", "new"), "✏️ did:plc:a in 3n4abc edited: old → new");
        assert_eq!(delete_line("did:plc:a", channel, Some("gone")), "🗑️ did:plc:a in 3n4abc deleted: gone");
        assert_eq!(delete_line("did:plc:a", channel, None), "🗑️ did:plc:a in 3n4abc deleted a message");
    }
}
