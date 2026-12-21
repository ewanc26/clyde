//! Checks the records clyde writes against clyde's own lexicons: the NSID matches,
//! required fields are present, every field is declared, and the formats and
//! known values the lexicon names are respected.

use clyde::cases::{Case, CaseAction};
use clyde::notes::Note;
use clyde::settings::SpaceSettings;
use clyde::suggestions::{Suggestion, SuggestionStatus};
use serde_json::Value;

const SETTINGS_LEXICON: &str = include_str!("../lexicons/uk/ewancroft/clyde/spaceSettings.json");
const CASE_LEXICON: &str = include_str!("../lexicons/uk/ewancroft/clyde/case.json");
const SUGGESTION_LEXICON: &str = include_str!("../lexicons/uk/ewancroft/clyde/suggestion.json");
const NOTE_LEXICON: &str = include_str!("../lexicons/uk/ewancroft/clyde/note.json");

/// Checks one record body against a lexicon's main record definition.
fn check_record(lexicon_text: &str, record: &Value) {
    let lexicon: Value = serde_json::from_str(lexicon_text).expect("lexicon is JSON");
    let id = lexicon["id"].as_str().expect("lexicon has an id");
    let main = &lexicon["defs"]["main"];
    assert_eq!(main["type"], "record", "{id} is a record");
    let schema = &main["record"];

    assert_eq!(record["$type"], id, "record $type matches {id}");

    let properties = schema["properties"]
        .as_object()
        .expect("record has properties");
    for required in schema["required"].as_array().into_iter().flatten() {
        let name = required.as_str().unwrap();
        assert!(
            record.get(name).is_some(),
            "{id}: required field {name} is missing"
        );
    }

    for (name, value) in record.as_object().unwrap() {
        if name == "$type" {
            continue;
        }
        let Some(spec) = properties.get(name) else {
            panic!("{id}: field {name} is not declared in the lexicon");
        };
        match spec["format"].as_str() {
            Some("did") => assert!(
                value.as_str().is_some_and(|v| v.starts_with("did:")),
                "{id}.{name} must be a DID"
            ),
            Some("at-uri") => assert!(
                value.as_str().is_some_and(|v| v.starts_with("at://")),
                "{id}.{name} must be an at-uri"
            ),
            _ => {}
        }
        if let Some(known) = spec["knownValues"].as_array() {
            assert!(
                known.contains(value),
                "{id}.{name} = {value} is not a known value"
            );
        }
        if let (Some(max), Some(text)) = (spec["maxLength"].as_u64(), value.as_str()) {
            assert!(
                text.len() as u64 <= max,
                "{id}.{name} is longer than {max} bytes"
            );
        }
    }
}

#[test]
fn settings_record_matches_its_lexicon_with_every_optional_field_set() {
    let settings = SpaceSettings {
        space: "did:plc:space".into(),
        role_name: "Supporter".into(),
        list: "at://did:plc:bot/app.bsky.graph.list/3kabc".into(),
        dids: vec!["did:plc:extra".into()],
        announce_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into(),
        ),
        welcome_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222h".into(),
        ),
        log_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222i".into(),
        ),
        log_message_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222o".into(),
        ),
        log_member_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222p".into(),
        ),
        log_join_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222q".into(),
        ),
        log_server_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222r".into(),
        ),
        log_ignore_channels: vec![
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222s".into(),
        ],
        log_ignore_members: vec!["did:plc:ignored".into()],
        log_ignore_prefixes: vec!["!".into(), "/".into()],
        join_roles: vec!["Member".into()],
        log_messages: false,
        warn_threshold: Some(3),
        warn_action: Some(clyde::settings::WarnAction::Tempban),
        warn_tempban_secs: Some(86_400),
        warn_window_secs: Some(604_800),
        automod_ignore_channels: vec![
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222t".into(),
        ],
        automod_ignore_members: vec!["did:plc:trusted".into()],
        automod_ignore_roles: vec!["Regulars".into()],
        automod_ignore_moderators: true,
        automod_caps: false,
        automod_links: false,
        automod_spam_max: None,
        automod_duplicates: Some(3),
        automod_mentions: Some(5),
        automod_spam_window_secs: None,
        commands: vec![clyde::settings::Command {
            name: "rules".into(),
            reply: "Be kind to each other.".into(),
            rich: true,
        }],
        welcome_message: Some("Welcome {user}".into()),
        farewell_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222j".into(),
        ),
        farewell_message: Some("Bye {user}".into()),
        ban_message: None,
        birthday_channel: None,
        birthday_message: None,
        sticky_roles: true,
        sticky_role_blacklist: vec!["Owner".into()],
        automod_words: vec!["spamword".into()],
        automod_action: Some(clyde::settings::AutomodAction::Hide),
        triggers: vec![clyde::settings::Trigger {
            contains: "hello".into(),
            reply: "Hi {user}!".into(),
            mode: clyde::settings::TriggerMode::Exact,
            channels: vec![
                "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into(),
            ],
            roles: vec!["Member".into()],
            rich: true,
        }],
        reaction_roles: vec![clyde::settings::ReactionRole {
            channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into(),
            message: "3n4panel".into(),
            emoji: "🎨".into(),
            role: "Artist".into(),
            mode: clyde::settings::ReactionRoleMode::Unique,
        }],
        timed_roles: vec![clyde::settings::TimedRole {
            role: "Member".into(),
            delay_seconds: 3600,
        }],
        repeaters: vec![clyde::settings::Repeater {
            name: "daily-rules".into(),
            channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into(),
            text: "# Hello {space}".into(),
            interval_seconds: 86_400,
            rich: true,
            enabled: false,
        }],
        feeds: vec![
            clyde::settings::Feed {
                name: "blog".into(),
                kind: clyde::settings::FeedKind::Rss,
                source: "https://example.test/feed.xml".into(),
                channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g"
                    .into(),
                mention: Some("@updates".into()),
                role: Some("Supporter".into()),
                enabled: true,
            },
            clyde::settings::Feed {
                name: "alice".into(),
                kind: clyde::settings::FeedKind::Bluesky,
                source: "alice.bsky.social".into(),
                channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g"
                    .into(),
                mention: None,
                role: None,
                enabled: false,
            },
        ],
        levels_enabled: true,
        levels_xp_min: Some(10),
        levels_xp_max: Some(30),
        levels_cooldown_seconds: Some(45),
        levels_rewards: vec![clyde::settings::LevelReward {
            level: 5,
            role: "Supporter".into(),
        }],
        levels_ignore_channels: vec!["at:space/quiet".into()],
        levels_ignore_roles: vec!["Muted".into()],
        levels_multipliers: vec![
            clyde::settings::LevelMultiplier {
                channel: Some("at:space/boost".into()),
                role: None,
                percent: 150,
            },
            clyde::settings::LevelMultiplier {
                channel: None,
                role: Some("Supporter".into()),
                percent: 200,
            },
        ],
        suggestions_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222k".into(),
        ),
        suggestions_log_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222l".into(),
        ),
        suggestions_anonymous: true,
        reports_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222n".into(),
        ),
        starboard_channel: Some(
            "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222m".into(),
        ),
        starboard_emoji: Some("🌟".into()),
        starboard_threshold: Some(5),
    };
    settings.validate().unwrap();
    check_record(SETTINGS_LEXICON, &settings.to_record());
}

#[test]
fn settings_record_matches_its_lexicon_with_optional_fields_left_out() {
    let settings = SpaceSettings {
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
        join_roles: vec!["Member".into()],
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
    };
    check_record(SETTINGS_LEXICON, &settings.to_record());
}

#[test]
fn case_record_matches_its_lexicon_for_every_action() {
    for action in [
        CaseAction::Warn,
        CaseAction::Kick,
        CaseAction::Ban,
        CaseAction::Unban,
        CaseAction::Softban,
        CaseAction::Tempban,
    ] {
        let case = Case {
            space: "did:plc:space".into(),
            action,
            subject: "did:plc:member".into(),
            moderator: "did:plc:bot".into(),
            reason: Some("spam".into()),
            created_at: "2026-12-18T20:00:00Z".into(),
        };
        check_record(CASE_LEXICON, &case.to_record());
    }
}

#[test]
fn case_record_without_a_reason_matches_its_lexicon() {
    let case = Case {
        space: "did:plc:space".into(),
        action: CaseAction::Warn,
        subject: "did:plc:member".into(),
        moderator: "did:plc:bot".into(),
        reason: None,
        created_at: "2026-12-18T20:00:00Z".into(),
    };
    check_record(CASE_LEXICON, &case.to_record());
}

#[test]
fn suggestion_record_matches_its_lexicon() {
    let suggestion = Suggestion {
        space: "did:plc:space".into(),
        channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222k".into(),
        message: "3n4suggestmsg".into(),
        author: "did:plc:alice".into(),
        text: "Add a monthly community call".into(),
        status: SuggestionStatus::Open,
        reason: None,
        created_at: "2026-12-19T20:00:00Z".into(),
    };
    suggestion.validate().unwrap();
    check_record(SUGGESTION_LEXICON, &suggestion.to_record());

    let mut decided = suggestion;
    decided.status = SuggestionStatus::Approved;
    decided.reason = Some("great idea".into());
    decided.validate().unwrap();
    check_record(SUGGESTION_LEXICON, &decided.to_record());
}

#[test]
fn note_record_matches_its_lexicon() {
    let note = Note {
        space: "did:plc:space".into(),
        subject: "did:plc:member".into(),
        moderator: "did:plc:bot".into(),
        note: "Warned about spamming links.".into(),
        created_at: "2026-12-19T20:00:00Z".into(),
    };
    note.validate().unwrap();
    check_record(NOTE_LEXICON, &note.to_record());
}
