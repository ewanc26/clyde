//! `!poll`: parsing, numbered emoji options, and the tally posted when an
//! optional duration ends. Votes are public reactions, and the poll says so.

use crate::duration::parse_duration;

pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 9;
pub const MAX_QUESTION_CHARS: usize = 200;
pub const MAX_OPTION_CHARS: usize = 100;

pub const POLL_USAGE: &str = "Usage: !poll [DURATION] QUESTION | option | option ... (2 to 9 options; votes are public reactions)";

const NUMBER_EMOJI: [&str; MAX_OPTIONS] = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    /// Seconds until the result is posted, or `None` for a poll with no automatic result.
    pub duration_secs: Option<u64>,
}

/// Reads a `!poll` message. Returns `None` for any other message, `Some(Err)`
/// for a malformed poll, and `Some(Ok)` for a valid one.
pub fn parse(text: &str) -> Option<Result<Poll, String>> {
    let body = text.trim().strip_prefix('!')?;
    let rest = match body.split_once(char::is_whitespace) {
        Some((name, rest)) if name.eq_ignore_ascii_case("poll") => rest.trim(),
        None if body.eq_ignore_ascii_case("poll") => "",
        _ => return None,
    };
    Some(parse_body(rest))
}

fn parse_body(rest: &str) -> Result<Poll, String> {
    if rest.is_empty() {
        return Err(POLL_USAGE.into());
    }
    // An optional leading duration: only when the first word parses as one and
    // something follows it, so a question that starts with a number still works.
    let (duration_secs, rest) = match rest.split_once(char::is_whitespace) {
        Some((first, after)) if !after.trim().is_empty() => match parse_duration(first) {
            Ok(secs) => (Some(secs), after.trim()),
            Err(_) => (None, rest),
        },
        _ => (None, rest),
    };
    let mut parts = rest.split('|').map(str::trim);
    let question = parts.next().unwrap_or_default().to_string();
    let options: Vec<String> = parts.map(str::to_string).collect();
    if question.is_empty() {
        return Err("a poll needs a question before the first |".into());
    }
    if question.chars().count() > MAX_QUESTION_CHARS {
        return Err(format!(
            "the question must be {MAX_QUESTION_CHARS} characters or fewer"
        ));
    }
    if options.len() < MIN_OPTIONS || options.len() > MAX_OPTIONS {
        return Err(format!(
            "a poll needs {MIN_OPTIONS} to {MAX_OPTIONS} options separated by |"
        ));
    }
    if options.iter().any(String::is_empty) {
        return Err("every option needs some text".into());
    }
    if options.iter().any(|o| o.chars().count() > MAX_OPTION_CHARS) {
        return Err(format!(
            "each option must be {MAX_OPTION_CHARS} characters or fewer"
        ));
    }
    if let Some(secs) = duration_secs {
        if secs > 30 * 24 * 60 * 60 {
            return Err("a poll can run for at most 30 days".into());
        }
    }
    Ok(Poll {
        question,
        options,
        duration_secs,
    })
}

/// The emoji for option `index` (0-based), in the order the options were given.
pub fn emoji_for(index: usize) -> Option<&'static str> {
    NUMBER_EMOJI.get(index).copied()
}

/// The poll as posted: the question, one numbered line per option, and a note
/// that votes are public reactions.
pub fn poll_message(poll: &Poll) -> String {
    let mut out = format!("📊 {}\n", poll.question);
    for (i, option) in poll.options.iter().enumerate() {
        if let Some(emoji) = emoji_for(i) {
            out.push_str(&format!("{emoji} {option}\n"));
        }
    }
    out.push_str("React with a number to vote. Votes are public reactions.");
    if poll.duration_secs.is_some() {
        out.push_str(" The result is posted when the poll ends.");
    }
    out
}

/// The result line for the given vote counts (one per option, same order).
/// Ties are listed together; a poll with no votes says so.
pub fn result_message(question: &str, options: &[String], counts: &[u64]) -> String {
    let total: u64 = counts.iter().sum();
    let mut out = format!("📊 Result: {question}\n");
    for (i, option) in options.iter().enumerate() {
        let count = counts.get(i).copied().unwrap_or(0);
        let emoji = emoji_for(i).unwrap_or("");
        out.push_str(&format!("{emoji} {option}: {count}\n"));
    }
    if total == 0 {
        out.push_str("No votes were cast.");
        return out;
    }
    let top = counts.iter().copied().max().unwrap_or(0);
    let winners: Vec<&str> = options
        .iter()
        .zip(counts)
        .filter(|(_, &c)| c == top)
        .map(|(o, _)| o.as_str())
        .collect();
    if winners.len() == 1 {
        out.push_str(&format!("Winner: {}", winners[0]));
    } else {
        out.push_str(&format!("Tie: {}", winners.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> Poll {
        parse(text).expect("a poll command").expect("a valid poll")
    }

    #[test]
    fn parses_a_poll_with_and_without_a_duration() {
        let p = ok("!poll Tea or coffee? | Tea | Coffee");
        assert_eq!(p.question, "Tea or coffee?");
        assert_eq!(p.options, vec!["Tea", "Coffee"]);
        assert_eq!(p.duration_secs, None);
        let timed = ok("!poll 1d Best day? | Mon | Fri");
        assert_eq!(timed.duration_secs, Some(86_400));
        assert_eq!(timed.question, "Best day?");
    }

    #[test]
    fn a_question_starting_with_a_number_is_not_a_duration() {
        let p = ok("!poll 2 cats or 3 dogs? | cats | dogs");
        assert_eq!(p.duration_secs, None);
        assert_eq!(p.question, "2 cats or 3 dogs?");
    }

    #[test]
    fn rejects_bad_polls_and_ignores_other_messages() {
        assert!(parse("!poll").unwrap().is_err());
        assert!(parse("!poll only a question").unwrap().is_err());
        assert!(parse("!poll Q | one").unwrap().is_err());
        let nine: Vec<String> = (1..=10).map(|i| format!("o{i}")).collect();
        assert!(parse(&format!("!poll Q | {}", nine.join(" | ")))
            .unwrap()
            .is_err());
        assert!(parse("!poll Q | a | ").unwrap().is_err());
        assert!(parse("!poll 40d Q | a | b").unwrap().is_err());
        assert!(parse("!polls are fun").is_none());
        assert!(parse("hi !poll Q | a | b").is_none());
    }

    #[test]
    fn numbers_the_options_and_says_votes_are_public() {
        let p = ok("!poll Q? | a | b | c");
        let text = poll_message(&p);
        assert!(text.contains("1️⃣ a"));
        assert!(text.contains("3️⃣ c"));
        assert!(text.contains("Votes are public reactions."));
    }

    #[test]
    fn tallies_winners_ties_and_empty_polls() {
        let opts: Vec<String> = vec!["a".into(), "b".into(), "c".into()];
        assert!(result_message("Q", &opts, &[3, 1, 0]).ends_with("Winner: a"));
        assert!(result_message("Q", &opts, &[2, 2, 0]).ends_with("Tie: a, b"));
        assert!(result_message("Q", &opts, &[0, 0, 0]).ends_with("No votes were cast."));
    }
}
