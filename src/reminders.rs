//! `!remind`, `!reminders` and `!remind cancel`: parsing, caps and the message
//! posted when a reminder comes due. Reminder text lives only in the schedule
//! file, never in the public repo, and `!reminders` lists times and IDs rather
//! than the text, since replies are public.

use crate::duration::parse_duration;
use serde_json::{json, Value};

/// Most reminders one member may have pending at once.
pub const MAX_PER_MEMBER: usize = 10;
/// Longest delay a reminder may be set for: 30 days.
pub const MAX_DELAY_SECS: u64 = 30 * 24 * 60 * 60;
/// Longest reminder text, in characters.
pub const MAX_TEXT_CHARS: usize = 300;

pub const REMIND_USAGE: &str = "Usage: !remind DURATION TEXT (e.g. !remind 2h check the oven) | !reminders | !remind cancel ID";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemindCommand {
    Set { delay: String, text: String },
    List,
    Cancel(String),
    Usage,
}

/// Reads a `!remind`, `!reminders` or `!remind cancel` message. Returns `None`
/// for any other message, so ordinary chat is never mistaken for a reminder.
pub fn parse(text: &str) -> Option<RemindCommand> {
    let trimmed = text.trim();
    let body = trimmed.strip_prefix('!')?;
    let (name, rest) = match body.find(char::is_whitespace) {
        Some(i) => (&body[..i], body[i..].trim()),
        None => (body, ""),
    };
    match name.to_ascii_lowercase().as_str() {
        "reminders" => Some(RemindCommand::List),
        "remind" => {
            if rest.is_empty() {
                return Some(RemindCommand::Usage);
            }
            let (first, after) = match rest.find(char::is_whitespace) {
                Some(i) => (&rest[..i], rest[i..].trim()),
                None => (rest, ""),
            };
            if first.eq_ignore_ascii_case("cancel") {
                return Some(if after.is_empty() {
                    RemindCommand::Usage
                } else {
                    RemindCommand::Cancel(
                        after
                            .split_whitespace()
                            .next()
                            .unwrap_or_default()
                            .to_string(),
                    )
                });
            }
            if after.is_empty() {
                return Some(RemindCommand::Usage);
            }
            Some(RemindCommand::Set {
                delay: first.to_string(),
                text: after.to_string(),
            })
        }
        _ => None,
    }
}

/// Checks a new reminder against the caps and returns its delay in seconds.
pub fn validate_new(delay: &str, text: &str, pending_for_member: usize) -> Result<u64, String> {
    let seconds = parse_duration(delay).map_err(|e| format!("{e}"))?;
    if seconds > MAX_DELAY_SECS {
        return Err("reminders can be set for at most 30 days".into());
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("a reminder needs some text".into());
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!(
            "reminder text must be {MAX_TEXT_CHARS} characters or fewer"
        ));
    }
    if pending_for_member >= MAX_PER_MEMBER {
        return Err(format!(
            "you already have {MAX_PER_MEMBER} pending reminders; cancel one first"
        ));
    }
    Ok(seconds)
}

/// The reminder as posted in its channel: a line that mentions the member, with
/// a mention facet so Colibri links the member rather than showing plain text.
pub fn reminder_message(did: &str, text: &str) -> (String, Vec<Value>) {
    let prefix = "⏰ Reminder for ";
    let mention = format!("@{did}");
    let body = format!("{prefix}{mention}: {}", text.trim());
    let start = prefix.len();
    let end = start + mention.len();
    let facets = vec![json!({
        "index": { "byteStart": start, "byteEnd": end },
        "features": [{ "$type": "social.colibri.beta.richtext.facet#mention", "did": did }],
    })];
    (body, facets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_set_list_cancel_and_usage() {
        assert_eq!(
            parse("!remind 2h check the oven"),
            Some(RemindCommand::Set {
                delay: "2h".into(),
                text: "check the oven".into()
            })
        );
        assert_eq!(parse("!reminders"), Some(RemindCommand::List));
        assert_eq!(
            parse("!remind cancel 3abc"),
            Some(RemindCommand::Cancel("3abc".into()))
        );
        assert_eq!(parse("!remind"), Some(RemindCommand::Usage));
        assert_eq!(parse("!remind 2h"), Some(RemindCommand::Usage));
        assert_eq!(parse("!remind cancel"), Some(RemindCommand::Usage));
        assert_eq!(parse("hello !remind 2h later"), None);
        assert_eq!(parse("!ping"), None);
    }

    #[test]
    fn caps_delay_text_and_count() {
        assert_eq!(validate_new("1h", "tea", 0), Ok(3600));
        assert!(validate_new("31d", "tea", 0).is_err());
        assert!(validate_new("1h", "   ", 0).is_err());
        assert!(validate_new("1h", &"x".repeat(MAX_TEXT_CHARS + 1), 0).is_err());
        assert!(validate_new("1h", "tea", MAX_PER_MEMBER - 1).is_ok());
        assert!(validate_new("1h", "tea", MAX_PER_MEMBER).is_err());
        assert!(validate_new("soon", "tea", 0).is_err());
    }

    #[test]
    fn reminder_mentions_the_member_with_a_facet() {
        let (body, facets) = reminder_message("did:plc:abc", "check the oven");
        assert_eq!(body, "⏰ Reminder for @did:plc:abc: check the oven");
        let start = facets[0]["index"]["byteStart"].as_u64().unwrap() as usize;
        let end = facets[0]["index"]["byteEnd"].as_u64().unwrap() as usize;
        assert_eq!(&body[start..end], "@did:plc:abc");
        assert_eq!(facets[0]["features"][0]["did"], "did:plc:abc");
    }
}
