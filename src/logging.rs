//! Log lines for a space's log channel: membership and moderation actions.

use crate::colibri::{self, Session, Write};
use crate::settings::SpaceSettings;
use anyhow::Result;

/// Posts `text` to the space's log channel. `None` means there is no log channel.
/// The log line for a message in a text channel: who wrote it, where, and the start of the text.
pub fn message_line(did: &str, channel: &str, text: &str) -> String {
    let short: String = text.chars().take(200).collect();
    let ellipsis = if text.chars().count() > 200 { "…" } else { "" };
    let where_ = channel.rsplit('/').next().unwrap_or(channel);
    format!("💬 {did} in {where_}: {short}{ellipsis}")
}

pub async fn log_line(http: &reqwest::Client, session: &Session, settings: &SpaceSettings, text: &str) -> Result<Option<Write>> {
    let Some(channel) = &settings.log_channel else { return Ok(None) };
    Ok(Some(colibri::post_message(http, session, channel, &format!("📝 {text}")).await?))
}

#[cfg(test)]
mod tests {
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
            log_channel: None,
            join_roles: vec![],
            log_messages: false,
            commands: vec![],
        };
        assert!(s.log_channel.is_none());
    }
}
