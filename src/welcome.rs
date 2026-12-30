//! Greetings: welcome and farewell messages for a space, with simple `{variable}`
//! templates like Carl-bot's greetings module.

use crate::colibri::{self, Session, Write};
use crate::settings::SpaceSettings;
use crate::{bluesky, template};
use anyhow::Result;
use std::time::Duration;

/// What a greeting calls a member whose handle cannot be found. Never their DID.
pub const UNKNOWN_MEMBER: &str = "a member";

/// How long a greeting waits for a handle before going ahead without one.
pub const HANDLE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// The greeting posted for a new member when no custom template is set.
pub fn welcome_text() -> &'static str {
    "👋 Welcome to the space! Say hello to everyone here."
}

/// The farewell posted when a member leaves and no custom template is set.
pub const DEFAULT_FAREWELL: &str = "👋 {user} left the space.";

/// Where to look up a member's handle.
#[derive(Clone, Copy)]
pub struct Lookup<'a> {
    pub bsky_api: &'a str,
    pub plc_url: &'a str,
}

/// The name to give `template` for a member: their handle, looked up only when
/// the template can use it. Falls back to [`UNKNOWN_MEMBER`].
pub async fn member_name(
    http: &reqwest::Client,
    lookup: Lookup<'_>,
    template: Option<&str>,
    did: &str,
) -> String {
    let wanted = template.is_some_and(uses_name);
    if wanted {
        let handle = bluesky::handle_of(http, lookup.bsky_api, lookup.plc_url, did);
        if let Ok(Some(handle)) = tokio::time::timeout(HANDLE_LOOKUP_TIMEOUT, handle).await {
            return handle;
        }
    }
    UNKNOWN_MEMBER.to_string()
}

/// Whether a template refers to `user` or `mention` inside braces, on their own
/// or in a condition. `{user.did}` and `{user.roles}` do not need the handle.
fn uses_name(template: &str) -> bool {
    let mut depth = 0usize;
    let mut word = String::new();
    for ch in template.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '.' {
            word.push(ch);
            continue;
        }
        if depth > 0 && (word == "user" || word == "mention") {
            return true;
        }
        word.clear();
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

/// Renders a greeting template with the variables available in this context.
/// `{user}` and `{mention}` are `name`; only `{did}` is the DID.
pub fn render(template: &str, space: &str, did: &str, name: &str) -> String {
    template::render(
        template,
        &[
            ("user", name),
            ("mention", name),
            ("did", did),
            ("space", space),
            ("server", space),
        ],
    )
}

/// The welcome message for a member, custom template or the default.
pub fn welcome_for(settings: &SpaceSettings, did: &str, name: &str) -> String {
    preview(
        &settings.space,
        settings.welcome_message.as_deref(),
        did,
        name,
    )
}

/// Renders a welcome preview for `!testgreet` without posting to the welcome channel.
pub fn preview(space: &str, welcome_message: Option<&str>, did: &str, name: &str) -> String {
    match welcome_message {
        Some(custom) => render(custom, space, did, name),
        None => welcome_text().to_string(),
    }
}

/// The farewell message for a member, custom template or the default.
pub fn farewell_for(settings: &SpaceSettings, did: &str, name: &str) -> String {
    render(farewell_template(settings), &settings.space, did, name)
}

fn farewell_template(settings: &SpaceSettings) -> &str {
    settings
        .farewell_message
        .as_deref()
        .unwrap_or(DEFAULT_FAREWELL)
}

pub const DEFAULT_BAN: &str = "🔨 {user} was banned.";

/// The message for a ban: the custom ban message, or the default.
pub fn ban_for(settings: &SpaceSettings, did: &str, name: &str) -> String {
    render(ban_template(settings), &settings.space, did, name)
}

fn ban_template(settings: &SpaceSettings) -> &str {
    settings.ban_message.as_deref().unwrap_or(DEFAULT_BAN)
}

/// Posts the ban message to the farewell channel. `None` means there is no farewell channel.
pub async fn announce_ban(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    lookup: Lookup<'_>,
    did: &str,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.farewell_channel else {
        return Ok(None);
    };
    let name = member_name(http, lookup, Some(ban_template(settings)), did).await;
    let text = ban_for(settings, did, &name);
    Ok(Some(
        colibri::post_message(http, session, channel, &text).await?,
    ))
}

/// Posts the greeting if the space has a welcome channel. `None` means there is no channel.
pub async fn welcome(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    lookup: Lookup<'_>,
    did: &str,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.welcome_channel else {
        return Ok(None);
    };
    let name = member_name(http, lookup, settings.welcome_message.as_deref(), did).await;
    let text = welcome_for(settings, did, &name);
    Ok(Some(
        colibri::post_message(http, session, channel, &text).await?,
    ))
}

/// Posts the farewell if the space has a farewell channel. `None` means there is no channel.
pub async fn farewell(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    lookup: Lookup<'_>,
    did: &str,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.farewell_channel else {
        return Ok(None);
    };
    let name = member_name(http, lookup, Some(farewell_template(settings)), did).await;
    let text = farewell_for(settings, did, &name);
    Ok(Some(
        colibri::post_message(http, session, channel, &text).await?,
    ))
}

#[cfg(test)]
mod tests {

    #[test]
    fn only_templates_that_use_the_name_need_a_handle() {
        for yes in [
            "Hi {user}",
            "{mention}!",
            "{if: user == a ? x : y}",
            "{random: hi {user} ~ yo}",
        ] {
            assert!(uses_name(yes), "{yes}");
        }
        for no in [
            "Ask other users",
            "{user.did} {user.roles}",
            "the user {did}",
        ] {
            assert!(!uses_name(no), "{no}");
        }
    }
    #[test]
    fn ban_message_uses_the_custom_text_or_the_default() {
        let mut s = settings();
        assert_eq!(ban_for(&s, "did:plc:x", "x.test"), "🔨 x.test was banned.");
        s.ban_message = Some("Removed: {user}".into());
        assert_eq!(ban_for(&s, "did:plc:x", "x.test"), "Removed: x.test");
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
            welcome_for(&s, "did:plc:a", "a.test"),
            "Welcome a.test to did:plc:space!"
        );
        s.farewell_message = Some("Bye {mention}".into());
        assert_eq!(farewell_for(&s, "did:plc:a", "a.test"), "Bye a.test");
    }

    #[test]
    fn defaults_apply_without_custom_templates() {
        let s = settings();
        assert_eq!(welcome_for(&s, "did:plc:a", "a.test"), welcome_text());
        assert_eq!(
            farewell_for(&s, "did:plc:a", "a.test"),
            "👋 a.test left the space."
        );
    }

    #[test]
    fn preview_renders_custom_templates_or_the_default() {
        assert_eq!(
            preview(
                "did:plc:s",
                Some("Hi {user} ({did}) in {space}"),
                "did:plc:a",
                "a.test"
            ),
            "Hi a.test (did:plc:a) in did:plc:s"
        );
        assert_eq!(
            preview("did:plc:s", None, "did:plc:a", "a.test"),
            welcome_text()
        );
    }

    #[tokio::test]
    async fn farewell_without_a_channel_posts_nothing() {
        let http = reqwest::Client::new();
        let s = Session {
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
        };
        assert_eq!(
            farewell(&http, &s, &settings(), NO_LOOKUP, "did:plc:a")
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn dry_run_greetings_send_nothing() {
        let http = reqwest::Client::new();
        let s = Session {
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
        };
        let mut cfg = settings();
        cfg.welcome_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into());
        cfg.farewell_channel =
            Some("at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222h".into());
        assert_eq!(
            welcome(&http, &s, &cfg, NO_LOOKUP, "did:plc:a")
                .await
                .unwrap(),
            Some(Write::DryRun)
        );
        assert_eq!(
            farewell(&http, &s, &cfg, NO_LOOKUP, "did:plc:a")
                .await
                .unwrap(),
            Some(Write::DryRun)
        );
    }

    use crate::atp::test_support::{read_request_target, write_response};

    /// An address nothing listens on, so a lookup fails at once.
    const NOWHERE: &str = "http://127.0.0.1:1";
    const NO_LOOKUP: Lookup<'static> = Lookup {
        bsky_api: NOWHERE,
        plc_url: NOWHERE,
    };

    /// A one-shot public AppView that answers `getProfile` with `body`.
    async fn profile_server(status: &'static str, body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            read_request_target(&mut socket).await;
            write_response(&mut socket, status, body).await;
        });
        base
    }

    async fn name(status: &'static str, body: &'static str) -> String {
        let api = profile_server(status, body).await;
        let lookup = Lookup {
            bsky_api: &api,
            plc_url: NOWHERE,
        };
        member_name(
            &reqwest::Client::new(),
            lookup,
            Some("Hi {user}"),
            "did:plc:a",
        )
        .await
    }

    #[tokio::test]
    async fn a_member_is_named_by_handle_and_never_by_did() {
        let found = r#"{"did":"did:plc:a","handle":"a.test"}"#;
        assert_eq!(name("200 OK", found).await, "a.test");
        let invalid = r#"{"did":"did:plc:a","handle":"handle.invalid"}"#;
        assert_eq!(name("200 OK", invalid).await, UNKNOWN_MEMBER);
        let odd = r#"{"did":"did:plc:a","handle":"did:plc:a"}"#;
        assert_eq!(name("200 OK", odd).await, UNKNOWN_MEMBER);
        let missing = r#"{"error":"InvalidRequest"}"#;
        assert_eq!(name("400 Bad Request", missing).await, UNKNOWN_MEMBER);
    }

    #[tokio::test]
    async fn a_template_without_the_member_looks_nothing_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let lookup = Lookup {
            bsky_api: &api,
            plc_url: NOWHERE,
        };
        member_name(
            &reqwest::Client::new(),
            lookup,
            Some("Welcome to {space}!"),
            "did:plc:a",
        )
        .await;
        let wait = tokio::time::timeout(Duration::from_millis(200), listener.accept());
        assert!(wait.await.is_err(), "no lookup expected");
    }

    /// A public AppView with no profile for anyone, which resolves every handle
    /// to `owner`, and a PLC directory where `did:plc:a` claims `a.test`.
    async fn no_profile_server(owner: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (target, ..) = read_request_target(&mut socket).await;
                let (status, body) = if target.contains("getProfile") {
                    (
                        "400 Bad Request",
                        r#"{"error":"InvalidRequest"}"#.to_string(),
                    )
                } else if target.contains("resolveHandle") {
                    ("200 OK", format!(r#"{{"did":"{owner}"}}"#))
                } else {
                    let doc = r#"{"id":"did:plc:a","alsoKnownAs":["at://a.test"]}"#;
                    ("200 OK", doc.to_string())
                };
                write_response(&mut socket, status, &body).await;
            }
        });
        base
    }

    #[tokio::test]
    async fn without_a_profile_the_document_handle_is_used_only_if_it_resolves_back() {
        for (owner, expected) in [("did:plc:a", "a.test"), ("did:plc:other", UNKNOWN_MEMBER)] {
            let base = no_profile_server(owner).await;
            let lookup = Lookup {
                bsky_api: &base,
                plc_url: &base,
            };
            let http = reqwest::Client::new();
            let name = member_name(&http, lookup, Some("{user}"), "did:plc:a").await;
            assert_eq!(name, expected);
        }
    }
}
