//! Custom `!name` replies. A member posts `!name` in a text channel and the bot answers with the stored reply.

use crate::settings::Command;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(name: &str, reply: &str) -> Command {
        Command { name: name.into(), reply: reply.into() }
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
}
