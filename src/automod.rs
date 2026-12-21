//! Automod rules, log-only: they report a hit and never act on it.
//!
//! Rules: a word list (case-insensitive, whole word), spam throttling (more than
//! `max_messages` from one author within `window_ms`), and two opt-in rules:
//! caps (mostly capital letters in a long message) and links (more than
//! `MAX_LINKS` links in one message).

/// Links allowed in one message before the link rule fires.
pub const MAX_LINKS: usize = 3;
/// Letters needed before the caps rule is checked at all, so "OK" is never caps.
const CAPS_MIN_LETTERS: usize = 12;
/// Share of letters that must be capitals for the caps rule to fire.
const CAPS_RATIO: f64 = 0.8;

use crate::colibri::Role;
use crate::utility::has_role_manage;
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub words: Vec<String>,
    pub max_messages: usize,
    pub window_ms: i64,
    /// Whether the caps rule is on.
    pub caps: bool,
    /// Whether the link rule is on.
    pub links: bool,
    /// The most identical messages one author may send inside the window; `None` turns the rule off.
    pub duplicates: Option<usize>,
    /// The most distinct members and roles one message may mention; `None` turns the rule off.
    pub mentions: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Word(String),
    Spam {
        messages_in_window: usize,
    },
    Caps,
    Links {
        count: usize,
    },
    /// The same message sent `count` times inside the window.
    Duplicates {
        count: usize,
    },
    /// One message mentioning `count` members and roles.
    Mentions {
        count: usize,
    },
}

/// Who and where automod leaves alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exemptions {
    pub channels: Vec<String>,
    pub members: Vec<String>,
    /// Role names (matched case-insensitively) whose holders are skipped.
    pub roles: Vec<String>,
    /// Whether holders of a role that grants `role.manage` are skipped.
    pub moderators: bool,
}

impl Exemptions {
    /// Whether any exemption looks at the author's roles, so the caller knows to fetch them.
    pub fn needs_roles(&self) -> bool {
        !self.roles.is_empty() || self.moderators
    }

    /// Whether a channel or an author's DID alone exempts the message. Needs no role lookup.
    pub fn exempt_without_roles(&self, channel: &str, author: &str) -> bool {
        self.channels.iter().any(|c| c == channel) || self.members.iter().any(|m| m == author)
    }

    /// Whether the author's roles exempt the message.
    pub fn exempt_by_roles(&self, author_roles: &[String], all_roles: &[Role]) -> bool {
        if self.moderators && has_role_manage(author_roles, all_roles) {
            return true;
        }
        all_roles.iter().any(|role| {
            author_roles.contains(&role.rkey)
                && self
                    .roles
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&role.name))
        })
    }
}

/// Recent message times per author, for the spam rule.
#[derive(Default)]
pub struct History {
    times: HashMap<String, VecDeque<i64>>,
    texts: HashMap<String, VecDeque<(i64, String)>>,
}

impl History {
    /// Records a message at `now_ms` and returns how many from this author fall in the window.
    pub fn record(&mut self, author: &str, now_ms: i64, window_ms: i64) -> usize {
        let q = self.times.entry(author.to_string()).or_default();
        q.push_back(now_ms);
        while q.front().is_some_and(|t| now_ms - t > window_ms) {
            q.pop_front();
        }
        q.len()
    }
}

impl History {
    /// Records a message and returns how many identical ones (ignoring case and spacing) this author
    /// sent inside the window, counting this one. Empty text is never a duplicate.
    pub fn record_text(&mut self, author: &str, text: &str, now_ms: i64, window_ms: i64) -> usize {
        let normal = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if normal.is_empty() {
            return 0;
        }
        let q = self.texts.entry(author.to_string()).or_default();
        while q.front().is_some_and(|(t, _)| now_ms - t > window_ms) {
            q.pop_front();
        }
        q.push_back((now_ms, normal.clone()));
        q.iter().filter(|(_, t)| *t == normal).count()
    }
}

/// Splits text into lowercase words of letters, digits and apostrophes.
fn words_in(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// A short human-readable description of the hits, used in case reasons and logs.
pub fn describe_hits(hits: &[Hit]) -> String {
    hits.iter()
        .map(|h| match h {
            Hit::Word(w) => format!("word \"{w}\""),
            Hit::Spam { messages_in_window } => format!("{messages_in_window} messages in window"),
            Hit::Caps => "mostly capitals".to_string(),
            Hit::Links { count } => format!("{count} links"),
            Hit::Duplicates { count } => format!("the same message {count} times"),
            Hit::Mentions { count } => format!("{count} mentions"),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Checks one message. Returns every rule it trips.
pub fn check(
    rules: &Rules,
    history: &mut History,
    author: &str,
    text: &str,
    mentions: usize,
    now_ms: i64,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    for word in words_in(text) {
        if rules.words.contains(&word) && !hits.contains(&Hit::Word(word.clone())) {
            hits.push(Hit::Word(word));
        }
    }
    let count = history.record(author, now_ms, rules.window_ms);
    if count > rules.max_messages {
        hits.push(Hit::Spam {
            messages_in_window: count,
        });
    }
    if let Some(max) = rules.duplicates {
        let count = history.record_text(author, text, now_ms, rules.window_ms);
        if count > max {
            hits.push(Hit::Duplicates { count });
        }
    }
    if let Some(max) = rules.mentions {
        if mentions > max {
            hits.push(Hit::Mentions { count: mentions });
        }
    }
    if rules.caps && is_mostly_caps(text) {
        hits.push(Hit::Caps);
    }
    if rules.links {
        let links = link_count(text);
        if links > MAX_LINKS {
            hits.push(Hit::Links { count: links });
        }
    }
    hits
}

/// True for a message with at least `CAPS_MIN_LETTERS` letters, `CAPS_RATIO` of them capitals.
pub fn is_mostly_caps(text: &str) -> bool {
    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() < CAPS_MIN_LETTERS {
        return false;
    }
    let upper = letters.iter().filter(|c| c.is_uppercase()).count();
    upper as f64 / letters.len() as f64 >= CAPS_RATIO
}

/// How many words in the text look like links (`http://`, `https://` or `www.`).
pub fn link_count(text: &str) -> usize {
    text.split_whitespace()
        .filter(|w| {
            let w = w.to_lowercase();
            w.starts_with("http://") || w.starts_with("https://") || w.starts_with("www.")
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules {
            words: vec!["spamword".into()],
            max_messages: 3,
            window_ms: 10_000,
            caps: true,
            links: true,
            duplicates: None,
            mentions: None,
        }
    }

    #[test]
    fn word_match_is_case_insensitive_and_whole_word() {
        let mut h = History::default();
        let hits = check(&rules(), &mut h, "did:a", "Buy SPAMWORD now", 0, 0);
        assert_eq!(hits, vec![Hit::Word("spamword".into())]);
        assert!(check(&rules(), &mut h, "did:a", "spamwords are fine", 0, 1).is_empty());
    }

    #[test]
    fn spam_fires_past_the_limit_within_the_window_only() {
        let mut h = History::default();
        for t in 0..3 {
            assert!(check(&rules(), &mut h, "did:a", "hi", 0, t * 100).is_empty());
        }
        assert_eq!(
            check(&rules(), &mut h, "did:a", "hi", 0, 400),
            vec![Hit::Spam {
                messages_in_window: 4
            }]
        );
        // Well after the window, the count resets.
        assert!(check(&rules(), &mut h, "did:a", "hi", 0, 100_000).is_empty());
    }

    #[test]
    fn caps_needs_a_long_message_that_is_mostly_capitals() {
        assert!(is_mostly_caps("THIS IS ALL SHOUTING AT YOU"));
        assert!(!is_mostly_caps("OK"));
        assert!(!is_mostly_caps("This is mostly lower case text."));
    }

    #[test]
    fn links_fire_only_past_the_limit_and_only_when_the_rule_is_on() {
        let four = "a https://x.example b https://y.example c https://z.example d www.w.example";
        assert_eq!(link_count(four), 4);
        let mut h = History::default();
        assert_eq!(
            check(&rules(), &mut h, "did:a", four, 0, 0),
            vec![Hit::Links { count: 4 }]
        );
        let off = Rules {
            links: false,
            caps: false,
            ..rules()
        };
        assert!(check(&off, &mut h, "did:b", four, 0, 0).is_empty());
        assert!(check(&off, &mut h, "did:b", "THIS IS ALL SHOUTING AT YOU", 0, 1).is_empty());
    }

    #[test]
    fn hit_descriptions_are_readable() {
        assert_eq!(
            describe_hits(&[Hit::Word("spamword".into())]),
            "word \"spamword\""
        );
        assert_eq!(
            describe_hits(&[Hit::Spam {
                messages_in_window: 6
            }]),
            "6 messages in window"
        );
    }

    #[test]
    fn spam_counts_each_author_separately() {
        let mut h = History::default();
        for t in 0..4 {
            check(&rules(), &mut h, "did:a", "hi", 0, t);
        }
        assert!(check(&rules(), &mut h, "did:b", "hi", 0, 5).is_empty());
    }

    fn role(rkey: &str, name: &str, permissions: &[&str]) -> Role {
        Role {
            rkey: rkey.into(),
            name: name.into(),
            default: false,
            permissions: permissions.iter().map(|p| p.to_string()).collect(),
            position: 1,
            protected: false,
        }
    }

    #[test]
    fn channel_and_member_exemptions_need_no_roles() {
        let ex = Exemptions {
            channels: vec!["at:space/a".into()],
            members: vec!["did:plc:trusted".into()],
            ..Default::default()
        };
        assert!(ex.exempt_without_roles("at:space/a", "did:plc:x"));
        assert!(ex.exempt_without_roles("at:space/b", "did:plc:trusted"));
        assert!(!ex.exempt_without_roles("at:space/b", "did:plc:x"));
        assert!(!ex.needs_roles());
    }

    #[test]
    fn role_exemptions_match_by_name_without_regard_to_case() {
        let roles = vec![role("r1", "Regulars", &[]), role("r2", "Other", &[])];
        let ex = Exemptions {
            roles: vec!["regulars".into()],
            ..Default::default()
        };
        assert!(ex.needs_roles());
        assert!(ex.exempt_by_roles(&["r1".into()], &roles));
        assert!(!ex.exempt_by_roles(&["r2".into()], &roles));
        assert!(!ex.exempt_by_roles(&[], &roles));
    }

    #[test]
    fn moderators_are_exempt_only_when_the_setting_is_on() {
        let roles = vec![
            role("mod", "Mods", &["role.manage"]),
            role("plain", "Plain", &[]),
        ];
        let on = Exemptions {
            moderators: true,
            ..Default::default()
        };
        assert!(on.needs_roles());
        assert!(on.exempt_by_roles(&["mod".into()], &roles));
        assert!(!on.exempt_by_roles(&["plain".into()], &roles));
        assert!(!Exemptions::default().exempt_by_roles(&["mod".into()], &roles));
    }

    #[test]
    fn duplicate_rule_counts_identical_messages_inside_the_window() {
        let strict = Rules {
            duplicates: Some(2),
            max_messages: 100,
            ..rules()
        };
        let mut h = History::default();
        assert!(check(&strict, &mut h, "did:a", "Buy now", 0, 0).is_empty());
        assert!(check(&strict, &mut h, "did:a", "buy   NOW", 0, 100).is_empty());
        assert_eq!(
            check(&strict, &mut h, "did:a", " buy now ", 0, 200),
            vec![Hit::Duplicates { count: 3 }]
        );
        // Different text, another author and an expired window do not count.
        assert!(check(&strict, &mut h, "did:a", "something else", 0, 300).is_empty());
        assert!(check(&strict, &mut h, "did:b", "buy now", 0, 300).is_empty());
        assert!(check(&strict, &mut h, "did:a", "buy now", 0, 100_000).is_empty());
        // Off by default; empty text never counts.
        let mut h = History::default();
        for t in 0..6 {
            assert!(check(
                &Rules {
                    max_messages: 100,
                    ..rules()
                },
                &mut h,
                "did:c",
                "same",
                0,
                t
            )
            .is_empty());
        }
        let mut h = History::default();
        for t in 0..6 {
            assert!(check(
                &Rules {
                    duplicates: Some(1),
                    max_messages: 100,
                    ..rules()
                },
                &mut h,
                "did:d",
                "   ",
                0,
                t
            )
            .is_empty());
        }
    }

    #[test]
    fn mention_rule_trips_above_the_limit_only() {
        let limited = Rules {
            mentions: Some(3),
            ..rules()
        };
        let mut h = History::default();
        assert!(check(&limited, &mut h, "did:a", "hi", 3, 0).is_empty());
        assert_eq!(
            check(&limited, &mut h, "did:a", "hi", 4, 1),
            vec![Hit::Mentions { count: 4 }]
        );
        assert!(check(
            &Rules {
                mentions: None,
                ..limited.clone()
            },
            &mut h,
            "did:a",
            "hi",
            50,
            2
        )
        .is_empty());
        assert_eq!(
            describe_hits(&[Hit::Duplicates { count: 3 }, Hit::Mentions { count: 9 }]),
            "the same message 3 times; 9 mentions"
        );
    }
}
