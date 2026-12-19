//! Custom `!name` replies and keyword triggers. A member posts `!name` in a text
//! channel and the bot answers with the stored reply; a message containing a
//! trigger phrase gets that trigger's reply. Replies can use `{user}`, `{space}`
//! and `{random: a ~ b}` variables.

use crate::settings::{Command, Trigger};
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

/// The reply stored for the command in `text`, if there is one.
pub fn reply<'a>(commands: &'a [Command], text: &str) -> Option<&'a str> {
    let name = parse(text)?;
    commands.iter().find(|c| c.name == name).map(|c| c.reply.as_str())
}

/// The reply for the first trigger phrase contained in `text` (case-insensitive).
pub fn trigger_reply<'a>(triggers: &'a [Trigger], text: &str) -> Option<&'a str> {
    let lower = text.to_lowercase();
    triggers.iter().find(|t| lower.contains(&t.contains.to_lowercase())).map(|t| t.reply.as_str())
}

/// Substitutes the variables available in a custom reply.
pub fn render_reply(template: &str, author: &str, space: &str) -> String {
    template::render(
        template,
        &[("user", author), ("mention", author), ("did", author), ("space", space), ("server", space)],
    )
}

/// A short built-in `!help` reply listing the custom commands in the space.
pub fn help_text(commands: &[Command]) -> String {
    if commands.is_empty() {
        return "No custom commands are set for this space.".into();
    }
    let mut names: Vec<String> = commands.iter().map(|c| format!("!{}", c.name)).collect();
    names.sort();
    format!("Commands: {}", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(name: &str, reply: &str) -> Command {
        Command { name: name.into(), reply: reply.into() }
    }

    fn trigger(contains: &str, reply: &str) -> Trigger {
        Trigger { contains: contains.into(), reply: reply.into() }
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
    fn finds_the_reply_for_a_known_command_only() {
        let commands = vec![cmd("rules", "Be kind.")];
        assert_eq!(reply(&commands, "!rules"), Some("Be kind."));
        assert_eq!(reply(&commands, "!unknown"), None);
        assert_eq!(reply(&commands, "no bang"), None);
    }

    #[test]
    fn triggers_match_case_insensitively_inside_a_message() {
        let triggers = vec![trigger("hello", "Hi!"), trigger("rules", "Read them.")];
        assert_eq!(trigger_reply(&triggers, "well HELLO there"), Some("Hi!"));
        assert_eq!(trigger_reply(&triggers, "nothing here"), None);
    }

    #[test]
    fn reply_variables_substitute_and_help_lists_commands() {
        assert_eq!(render_reply("Hi {user} from {space}", "did:plc:a", "did:plc:s"), "Hi did:plc:a from did:plc:s");
        let commands = vec![cmd("rules", "x"), cmd("about", "y")];
        assert_eq!(help_text(&commands), "Commands: !about, !rules");
        assert!(help_text(&[]).contains("No custom commands"));
    }
}
