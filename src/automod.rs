//! Automod rules, log-only: they report a hit and never act on it.
//!
//! Two rules: a word list (case-insensitive, whole word) and spam throttling
//! (more than `max_messages` from one author within `window_ms`).

use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub words: Vec<String>,
    pub max_messages: usize,
    pub window_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Word(String),
    Spam { messages_in_window: usize },
}

/// Recent message times per author, for the spam rule.
#[derive(Default)]
pub struct History {
    times: HashMap<String, VecDeque<i64>>,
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
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Checks one message. Returns every rule it trips.
pub fn check(rules: &Rules, history: &mut History, author: &str, text: &str, now_ms: i64) -> Vec<Hit> {
    let mut hits = Vec::new();
    for word in words_in(text) {
        if rules.words.contains(&word) && !hits.contains(&Hit::Word(word.clone())) {
            hits.push(Hit::Word(word));
        }
    }
    let count = history.record(author, now_ms, rules.window_ms);
    if count > rules.max_messages {
        hits.push(Hit::Spam { messages_in_window: count });
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules { words: vec!["spamword".into()], max_messages: 3, window_ms: 10_000 }
    }

    #[test]
    fn word_match_is_case_insensitive_and_whole_word() {
        let mut h = History::default();
        let hits = check(&rules(), &mut h, "did:a", "Buy SPAMWORD now", 0);
        assert_eq!(hits, vec![Hit::Word("spamword".into())]);
        assert!(check(&rules(), &mut h, "did:a", "spamwords are fine", 1).is_empty());
    }

    #[test]
    fn spam_fires_past_the_limit_within_the_window_only() {
        let mut h = History::default();
        for t in 0..3 {
            assert!(check(&rules(), &mut h, "did:a", "hi", t * 100).is_empty());
        }
        assert_eq!(check(&rules(), &mut h, "did:a", "hi", 400), vec![Hit::Spam { messages_in_window: 4 }]);
        // Well after the window, the count resets.
        assert!(check(&rules(), &mut h, "did:a", "hi", 100_000).is_empty());
    }

    #[test]
    fn hit_descriptions_are_readable() {
        assert_eq!(describe_hits(&[Hit::Word("spamword".into())]), "word \"spamword\"");
        assert_eq!(describe_hits(&[Hit::Spam { messages_in_window: 6 }]), "6 messages in window");
    }

    #[test]
    fn spam_counts_each_author_separately() {
        let mut h = History::default();
        for t in 0..4 {
            check(&rules(), &mut h, "did:a", "hi", t);
        }
        assert!(check(&rules(), &mut h, "did:b", "hi", 5).is_empty());
    }
}
