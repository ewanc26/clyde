//! Greetings: welcome and farewell messages for a space, with simple `{variable}`
//! templates like Carl-bot's greetings module.

use crate::colibri::{self, Session, Write};
use crate::settings::SpaceSettings;
use crate::template;
use anyhow::Result;

/// The greeting posted for a new member when no custom template is set.
pub fn welcome_text() -> &'static str {
    "👋 Welcome to the space! Say hello to everyone here."
}

/// The farewell posted when a member leaves and no custom template is set.
pub const DEFAULT_FAREWELL: &str = "👋 {user} left the space.";

/// Renders a greeting template with the variables available in this context.
pub fn render(template: &str, space: &str, did: &str) -> String {
    template::render(
        template,
        &[
            ("user", did),
            ("mention", did),
            ("did", did),
            ("space", space),
            ("server", space),
        ],
    )
}

/// The welcome message for a member, custom template or the default.
pub fn welcome_for(settings: &SpaceSettings, did: &str) -> String {
    preview(&settings.space, settings.welcome_message.as_deref(), did)
}

/// Renders a welcome preview for `!testgreet` without posting to the welcome channel.
pub fn preview(space: &str, welcome_message: Option<&str>, did: &str) -> String {
    match welcome_message {
        Some(custom) => render(custom, space, did),
        None => welcome_text().to_string(),
    }
}

/// The farewell message for a member, custom template or the default.
pub fn farewell_for(settings: &SpaceSettings, did: &str) -> String {
    let custom = settings
        .farewell_message
        .as_deref()
        .unwrap_or(DEFAULT_FAREWELL);
    render(custom, &settings.space, did)
}

pub const DEFAULT_BAN: &str = "🔨 {user} was banned.";

/// The message for a ban: the custom ban message, or the default.
pub fn ban_for(settings: &SpaceSettings, did: &str) -> String {
    let custom = settings.ban_message.as_deref().unwrap_or(DEFAULT_BAN);
    render(custom, &settings.space, did)
}

/// Posts the ban message to the farewell channel. `None` means there is no farewell channel.
pub async fn announce_ban(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    did: &str,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.farewell_channel else {
        return Ok(None);
    };
    Ok(Some(
        colibri::post_message(http, session, channel, &ban_for(settings, did)).await?,
    ))
}

/// Posts the greeting if the space has a welcome channel. `None` means there is no channel.
pub async fn welcome(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    did: &str,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.welcome_channel else {
        return Ok(None);
    };
    Ok(Some(
        colibri::post_message(http, session, channel, &welcome_for(settings, did)).await?,
    ))
}

/// Posts the farewell if the space has a farewell channel. `None` means there is no channel.
pub async fn farewell(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    did: &str,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.farewell_channel else {
        return Ok(None);
    };
    Ok(Some(
        colibri::post_message(http, session, channel, &farewell_for(settings, did)).await?,
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn ban_message_uses_the_custom_text_or_the_default() {
        let mut s = settings();
        assert_eq!(ban_for(&s, "did:plc:x"), "🔨 did:plc:x was banned.");
        s.ban_message = Some("Removed: {user}".into());
        assert_eq!(ban_for(&s, "did:plc:x"), "Removed: did:plc:x");
    }

    use super::*;
    use crate::colibri::Session;
    use crate::settings::SpaceSettings;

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
            log_messages: false,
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
    fn the_greeting_is_not_empty() {
        assert!(!welcome_text().trim().is_empty());
    }

    #[test]
    fn custom_templates_substitute_member_and_space() {
        let mut s = settings();
        s.welcome_message = Some("Welcome {user} to {space}!".into());
        assert_eq!(
            welcome_for(&s, "did:plc:a"),
            "Welcome did:plc:a to did:plc:space!"
        );
        s.farewell_message = Some("Bye {mention}".into());
        assert_eq!(farewell_for(&s, "did:plc:a"), "Bye did:plc:a");
    }

    #[test]
    fn defaults_apply_without_custom_templates() {
        let s = settings();
        assert_eq!(welcome_for(&s, "did:plc:a"), welcome_text());
        assert_eq!(
            farewell_for(&s, "did:plc:a"),
            "👋 did:plc:a left the space."
        );
    }

    #[test]
    fn preview_renders_custom_templates_or_the_default() {
        assert_eq!(
            preview("did:plc:s", Some("Hi {user} in {space}"), "did:plc:a"),
            "Hi did:plc:a in did:plc:s"
        );
        assert_eq!(preview("did:plc:s", None, "did:plc:a"), welcome_text());
    }

    #[tokio::test]
    async fn farewell_without_a_channel_posts_nothing() {
        let http = reqwest::Client::new();
        let s = Session {
            jwt: "t".into(),
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
        };
        assert_eq!(
            farewell(&http, &s, &settings(), "did:plc:a").await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn dry_run_greetings_send_nothing() {
        let http = reqwest::Client::new();
        let s = Session {
            jwt: "t".into(),
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
        };
        let mut cfg = settings();
        cfg.welcome_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into());
        cfg.farewell_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222h".into());
        assert_eq!(
            welcome(&http, &s, &cfg, "did:plc:a").await.unwrap(),
            Some(Write::DryRun)
        );
        assert_eq!(
            farewell(&http, &s, &cfg, "did:plc:a").await.unwrap(),
            Some(Write::DryRun)
        );
    }
}
