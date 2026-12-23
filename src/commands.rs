//! Custom `!name` replies and keyword triggers. A member posts `!name` in a text
//! channel and the bot answers with the stored reply; a message matching a
//! trigger phrase gets that trigger's reply. Replies can use variables such as
//! `{user}`, `{space}`, `{channel.name}`, counts, `{random: a ~ b}`,
//! `{if: condition ? then : else}` and `{math: expression}`.

use crate::colibri::Role;
use crate::settings::{Command, Trigger, TriggerMode};
use crate::template;

/// The command name in a message like `!name` or `!name extra words`, lowercased.
/// `None` when the text does not start with `!` or has no name after it.
pub fn parse(text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix('!')?;
    if rest.starts_with(char::is_whitespace) {
        return None;
    }
    rest.split_whitespace().next().map(str::to_lowercase)
}

/// The stored command whose name appears in `text`, if there is one.
pub fn find_command<'a>(commands: &'a [Command], text: &str) -> Option<&'a Command> {
    let name = parse(text)?;
    commands.iter().find(|c| c.name == name)
}

/// Whether `text` matches the trigger's phrase using its match mode.
pub fn trigger_matches_text(trigger: &Trigger, text: &str) -> bool {
    let phrase = trigger.contains.trim().to_lowercase();
    if phrase.is_empty() {
        return false;
    }
    match trigger.mode {
        TriggerMode::Contains => text.to_lowercase().contains(&phrase),
        TriggerMode::Exact => text.trim().to_lowercase() == phrase,
        TriggerMode::Prefix => text.trim_start().to_lowercase().starts_with(&phrase),
    }
}

/// Whether the trigger is allowed in `channel`. An empty list means any channel.
pub fn trigger_matches_channel(trigger: &Trigger, channel: &str) -> bool {
    trigger.channels.is_empty() || trigger.channels.iter().any(|c| c == channel)
}

/// Whether a member holding `member_role_keys` may fire the trigger. An empty
/// role list means everyone; otherwise the member needs at least one listed
/// role, matched by name (case-insensitive) or record key.
pub fn trigger_allows_roles(
    trigger: &Trigger,
    member_role_keys: &[String],
    all_roles: &[Role],
) -> bool {
    if trigger.roles.is_empty() {
        return true;
    }
    if member_role_keys
        .iter()
        .any(|key| trigger.roles.iter().any(|allowed| allowed.trim() == key))
    {
        return true;
    }
    all_roles.iter().any(|role| {
        member_role_keys.contains(&role.rkey)
            && trigger.roles.iter().any(|allowed| {
                allowed.trim().eq_ignore_ascii_case(&role.name) || allowed.trim() == role.rkey
            })
    })
}

/// Triggers whose phrase matches `text` (in the trigger's mode) and whose
/// channel restriction allows `channel`, in stored order. Role restrictions
/// are checked separately with [`trigger_allows_roles`].
pub fn matching_triggers<'a>(
    triggers: &'a [Trigger],
    text: &str,
    channel: &str,
) -> Vec<&'a Trigger> {
    triggers
        .iter()
        .filter(|t| trigger_matches_channel(t, channel) && trigger_matches_text(t, text))
        .collect()
}

/// Readable role names for a member's role keys, keeping unknown keys as-is.
pub fn role_names_for(role_keys: &[String], roles: &[Role]) -> Vec<String> {
    let mut names: Vec<String> = role_keys
        .iter()
        .map(|key| {
            roles
                .iter()
                .find(|r| &r.rkey == key)
                .map(|r| r.name.clone())
                .unwrap_or_else(|| key.clone())
        })
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// Which extra lookups a reply template needs before rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplyNeeds {
    /// Fetch the author's roles and the role list for `{user.roles}` / `{user.role_count}`.
    pub author_roles: bool,
    /// Fetch the member list for the author's roles or `{member_count}`.
    pub members: bool,
    /// Fetch the role list for names or `{role_count}`.
    pub roles: bool,
    /// Fetch the text-channel list for `{channel_count}`.
    pub channels: bool,
}

/// Scans a reply template for variables that need network lookups.
pub fn reply_needs(template: &str) -> ReplyNeeds {
    let author_roles = template.contains("user.roles") || template.contains("user.role_count");
    ReplyNeeds {
        author_roles,
        members: author_roles || template.contains("member_count"),
        roles: author_roles || template.contains("role_count"),
        channels: template.contains("channel_count"),
    }
}

/// Extra data fetched for a reply before rendering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyData {
    pub author_roles: Option<Vec<String>>,
    pub member_count: Option<usize>,
    pub role_count: Option<usize>,
    pub channel_count: Option<usize>,
}

/// Everything a custom reply template can refer to.
pub struct ReplyContext<'a> {
    pub author: &'a str,
    /// The author's handle, for `{user}` and `{mention}`.
    pub author_name: &'a str,
    pub space: &'a str,
    pub channel: &'a str,
    pub channel_name: Option<&'a str>,
    pub author_roles: Option<&'a [String]>,
    pub member_count: Option<usize>,
    pub role_count: Option<usize>,
    pub channel_count: Option<usize>,
}

/// Substitutes the variables available in a custom reply. Variables whose
/// data was not fetched or is unknown are left as written.
pub fn render_reply(template: &str, ctx: &ReplyContext<'_>) -> String {
    let mut vars: Vec<(&str, String)> = vec![
        ("user", ctx.author_name.to_string()),
        ("mention", ctx.author_name.to_string()),
        ("did", ctx.author.to_string()),
        ("user.did", ctx.author.to_string()),
        ("space", ctx.space.to_string()),
        ("server", ctx.space.to_string()),
        ("channel", ctx.channel.to_string()),
    ];
    if let Some(id) = ctx.channel.rsplit('/').next().filter(|id| !id.is_empty()) {
        vars.push(("channel.id", id.to_string()));
    }
    if let Some(name) = ctx.channel_name.filter(|name| !name.is_empty()) {
        vars.push(("channel.name", name.to_string()));
    }
    if let Some(roles) = ctx.author_roles {
        let joined = if roles.is_empty() {
            "none".to_string()
        } else {
            roles.join(", ")
        };
        vars.push(("user.roles", joined));
        vars.push(("user.role_count", roles.len().to_string()));
    }
    if let Some(count) = ctx.member_count {
        vars.push(("member_count", count.to_string()));
    }
    if let Some(count) = ctx.role_count {
        vars.push(("role_count", count.to_string()));
    }
    if let Some(count) = ctx.channel_count {
        vars.push(("channel_count", count.to_string()));
    }
    let refs: Vec<(&str, &str)> = vars
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    template::render(template, &refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::TriggerMode;

    fn cmd(name: &str, reply: &str) -> Command {
        Command {
            name: name.into(),
            reply: reply.into(),
            rich: false,
        }
    }

    fn trigger(contains: &str, reply: &str) -> Trigger {
        Trigger {
            contains: contains.into(),
            reply: reply.into(),
            mode: TriggerMode::Contains,
            channels: vec![],
            roles: vec![],
            rich: false,
        }
    }

    fn role(rkey: &str, name: &str) -> Role {
        Role {
            rkey: rkey.into(),
            name: name.into(),
            default: false,
            permissions: vec![],
            position: 0,
            protected: false,
        }
    }

    #[test]
    fn parses_the_name_after_the_bang() {
        assert_eq!(parse("!rules"), Some("rules".into()));
        assert_eq!(parse("  !Rules please"), Some("rules".into()));
        assert_eq!(parse("rules"), None);
        assert_eq!(parse("!"), None);
        assert_eq!(parse("! spaced"), None);
    }

    #[test]
    fn finds_the_command_for_a_known_name_only() {
        let commands = vec![cmd("rules", "Be kind.")];
        assert_eq!(find_command(&commands, "!rules").unwrap().reply, "Be kind.");
        assert!(find_command(&commands, "!unknown").is_none());
        assert!(find_command(&commands, "no bang").is_none());
    }

    #[test]
    fn triggers_support_contains_exact_and_prefix_modes() {
        let contains = trigger("hello", "Hi!");
        assert!(trigger_matches_text(&contains, "well HELLO there"));
        assert!(!trigger_matches_text(&contains, "nothing here"));

        let mut exact = trigger("hello", "Hi!");
        exact.mode = TriggerMode::Exact;
        assert!(trigger_matches_text(&exact, "  Hello  "));
        assert!(!trigger_matches_text(&exact, "well hello there"));

        let mut prefix = trigger("help", "Ask away");
        prefix.mode = TriggerMode::Prefix;
        assert!(trigger_matches_text(&prefix, "  help me please"));
        assert!(!trigger_matches_text(&prefix, "please help"));
    }

    #[test]
    fn trigger_channel_restrictions_filter_matches() {
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";
        let other = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4b";
        let mut t = trigger("hello", "Hi!");
        assert!(trigger_matches_channel(&t, channel));
        t.channels = vec![channel.into()];
        assert!(trigger_matches_channel(&t, channel));
        assert!(!trigger_matches_channel(&t, other));

        let triggers = vec![trigger("hello", "Hi!"), t];
        let matched = matching_triggers(&triggers, "hello there", other);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].channels.len(), 0);
    }

    #[test]
    fn trigger_role_restrictions_accept_names_or_keys() {
        let roles = vec![role("mods", "Moderator"), role("members", "Members")];
        let mut t = trigger("hello", "Hi!");
        assert!(trigger_allows_roles(&t, &[], &roles));
        t.roles = vec!["moderator".into()];
        assert!(trigger_allows_roles(&t, &["mods".into()], &roles));
        assert!(!trigger_allows_roles(&t, &["members".into()], &roles));
        t.roles = vec!["mods".into()];
        assert!(trigger_allows_roles(&t, &["mods".into()], &roles));
        t.roles = vec!["Missing".into()];
        assert!(!trigger_allows_roles(&t, &["mods".into()], &roles));
    }

    #[test]
    fn reply_variables_substitute_and_unknown_tokens_stay() {
        let roles = vec!["Members".to_string(), "Supporter".to_string()];
        let ctx = ReplyContext {
            author: "did:plc:a",
            author_name: "ada.test",
            space: "did:plc:s",
            channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a",
            channel_name: Some("general"),
            author_roles: Some(&roles),
            member_count: Some(12),
            role_count: Some(4),
            channel_count: Some(7),
        };
        assert_eq!(
            render_reply("{user} {mention} {did} {user.did}", &ctx),
            "ada.test ada.test did:plc:a did:plc:a"
        );
        assert_eq!(
            render_reply("Hi {user} from {space} in {channel.name}", &ctx),
            "Hi ada.test from did:plc:s in general"
        );
        assert_eq!(
            render_reply("{user.roles} ({user.role_count})", &ctx),
            "Members, Supporter (2)"
        );
        assert_eq!(
            render_reply("{member_count}/{role_count}/{channel_count}", &ctx),
            "12/4/7"
        );
        assert_eq!(render_reply("{channel.id}", &ctx), "3n4a");
        assert_eq!(render_reply("Keep {unknown}", &ctx), "Keep {unknown}");

        let bare = ReplyContext {
            author: "did:plc:a",
            author_name: "ada.test",
            space: "did:plc:s",
            channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a",
            channel_name: None,
            author_roles: None,
            member_count: None,
            role_count: None,
            channel_count: None,
        };
        assert_eq!(
            render_reply("{user.roles} {channel.name}", &bare),
            "{user.roles} {channel.name}"
        );
    }

    #[test]
    fn reply_needs_detects_extra_lookups() {
        let plain = reply_needs("Hi {user} in {channel}");
        assert_eq!(plain, ReplyNeeds::default());
        let roles = reply_needs("{user.roles} {user.role_count}");
        assert!(roles.author_roles && roles.members && roles.roles && !roles.channels);
        let counts = reply_needs("{member_count} {role_count} {channel_count}");
        assert!(!counts.author_roles && counts.members && counts.roles && counts.channels);
    }

    #[test]
    fn role_names_keep_unknown_keys_and_are_sorted() {
        let roles = vec![role("mods", "Moderator"), role("members", "Members")];
        assert_eq!(
            role_names_for(&["mods".into(), "missing".into(), "members".into()], &roles),
            vec![
                "Members".to_string(),
                "missing".to_string(),
                "Moderator".to_string()
            ]
        );
    }
}
