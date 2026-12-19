//! Jetstream listener for `place.stream.livestream` records.
//!
//! Jetstream is Bluesky's public firehose relay with a collection filter. The
//! filter parameter is `wantedCollections` (the `collections` name is silently
//! ignored and floods the socket with every event). Resuming is done with
//! `cursor`, a Unix time in microseconds: the `time_us` of the last event
//! handled. The `cursor` field inside each event is a different, server-side
//! sequence number and is not the resume value.
//!
//! The cursor is saved after each handled event, so a restart neither replays
//! nor misses events. Reconnect overlap is covered by a bounded dedupe set on
//! the record's at-uri.

use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::path::Path;

pub const JETSTREAM_HOST: &str = "jetstream.us-east.bsky.network";
pub const LIVESTREAM_COLLECTION: &str = "place.stream.livestream";

/// What the listener does with one Jetstream message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A livestream record was created. Its at-uri is `at://{did}/{LIVESTREAM_COLLECTION}/{rkey}`.
    LivestreamCreated { did: String, rkey: String, title: Option<String>, url: Option<String>, ended_at: Option<String> },
    /// A livestream record was updated to say it has ended.
    LivestreamEnded { did: String, rkey: String },
    /// Anything else. Deletes carry no record and are ignored here.
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Microseconds since the Unix epoch. The value to save as the cursor.
    pub time_us: u64,
    pub action: Action,
}

impl Message {
    pub fn at_uri(did: &str, rkey: &str) -> String {
        format!("at://{did}/{LIVESTREAM_COLLECTION}/{rkey}")
    }
}

/// The subscribe URL, filtered to livestreams and resumed from `cursor` if given.
pub fn subscribe_url(host: &str, cursor: Option<u64>) -> String {
    let mut url = format!("wss://{host}/subscribe?wantedCollections={LIVESTREAM_COLLECTION}");
    if let Some(c) = cursor {
        url.push_str(&format!("&cursor={c}"));
    }
    url
}

/// Parses one Jetstream text frame. Returns `None` if it is not a usable event.
pub fn parse_message(raw: &str) -> Option<Message> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let time_us = v["time_us"].as_u64()?;
    let commit = &v["commit"];
    let is_livestream = v["kind"].as_str() == Some("commit") && commit["collection"].as_str() == Some(LIVESTREAM_COLLECTION);
    let is_livestream_create = is_livestream && commit["operation"].as_str() == Some("create");
    let is_livestream_ended = is_livestream
        && commit["operation"].as_str() == Some("update")
        && commit["record"]["endedAt"].as_str().is_some();
    let action = if is_livestream_ended {
        match (v["did"].as_str(), commit["rkey"].as_str()) {
            (Some(did), Some(rkey)) if !did.is_empty() && !rkey.is_empty() => {
                Action::LivestreamEnded { did: did.to_string(), rkey: rkey.to_string() }
            }
            _ => Action::Ignored,
        }
    } else if is_livestream_create {
        let record = &commit["record"];
        match (v["did"].as_str(), commit["rkey"].as_str()) {
            (Some(did), Some(rkey)) if !did.is_empty() && !rkey.is_empty() => Action::LivestreamCreated {
                did: did.to_string(),
                rkey: rkey.to_string(),
                title: record["title"].as_str().map(str::to_string),
                url: record["url"].as_str().map(str::to_string),
                ended_at: record["endedAt"].as_str().map(str::to_string),
            },
            _ => Action::Ignored,
        }
    } else {
        Action::Ignored
    };
    Some(Message { time_us, action })
}

/// Remembers the most recent at-uris so a reconnect overlap is not announced twice.
pub struct Seen {
    order: VecDeque<String>,
    set: HashSet<String>,
    capacity: usize,
}

impl Seen {
    pub fn new(capacity: usize) -> Self {
        Self { order: VecDeque::new(), set: HashSet::new(), capacity: capacity.max(1) }
    }

    /// Returns `true` if the key was not seen before.
    pub fn insert(&mut self, key: &str) -> bool {
        if self.set.contains(key) {
            return false;
        }
        self.set.insert(key.to_string());
        self.order.push_back(key.to_string());
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }
}

/// Reads the saved cursor. A missing file means no cursor yet.
pub fn load_cursor(path: &Path) -> Result<Option<u64>> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let value = text.trim();
            if value.is_empty() {
                return Ok(None);
            }
            value
                .parse()
                .map(Some)
                .with_context(|| format!("cursor file {} does not hold a number", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("could not read {}", path.display())),
    }
}

/// Writes the cursor to a temporary file, then renames it over the old one,
/// so a crash mid-write never leaves a truncated cursor.
pub fn save_cursor(path: &Path, cursor: u64) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{cursor}\n")).with_context(|| format!("could not write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("could not replace {}", path.display()))?;
    Ok(())
}

/// Connects and handles messages until the socket closes or errors.
///
/// `on_livestream` is called once per new at-uri. The cursor is saved after
/// each message is handled.
/// A livestream record that was created, ready to announce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Livestream {
    pub did: String,
    pub uri: String,
    pub title: Option<String>,
    pub url: Option<String>,
    /// Set when the record already says the stream has ended. Such a stream is not live.
    pub ended_at: Option<String>,
}

/// What the listener reports to its caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Created(Livestream),
    Ended { uri: String },
}

pub async fn listen(
    host: &str,
    cursor_path: &Path,
    seen: &mut Seen,
    on_event: &tokio::sync::mpsc::UnboundedSender<Event>,
    ca_file: Option<&str>,
) -> Result<()> {
    let cursor = load_cursor(cursor_path)?;
    let url = subscribe_url(host, cursor);
    let connector = tokio_tungstenite::Connector::Rustls(crate::tls::client_config(ca_file)?);
    let (socket, _) = tokio_tungstenite::connect_async_tls_with_config(url.as_str(), None, false, Some(connector))
        .await
        .map_err(|e| anyhow!("jetstream connect failed: {e}"))?;
    let (_writer, mut reader) = socket.split();

    while let Some(frame) = reader.next().await {
        let text = match frame? {
            tokio_tungstenite::tungstenite::Message::Text(text) => text,
            tokio_tungstenite::tungstenite::Message::Close(_) => break,
            _ => continue,
        };
        let Some(message) = parse_message(text.as_str()) else { continue };
        match &message.action {
            Action::LivestreamCreated { did, rkey, title, url, ended_at } => {
                let uri = Message::at_uri(did, rkey);
                if seen.insert(&uri) {
                    let livestream = Livestream { did: did.clone(), uri, title: title.clone(), url: url.clone(), ended_at: ended_at.clone() };
                    let _ = on_event.send(Event::Created(livestream));
                }
            }
            Action::LivestreamEnded { did, rkey } => {
                let _ = on_event.send(Event::Ended { uri: Message::at_uri(did, rkey) });
            }
            Action::Ignored => {}
        }
        save_cursor(cursor_path, message.time_us)?;
    }
    Err(anyhow!("jetstream socket closed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_on_wanted_collections_and_resumes_with_cursor() {
        assert_eq!(
            subscribe_url(JETSTREAM_HOST, None),
            "wss://jetstream.us-east.bsky.network/subscribe?wantedCollections=place.stream.livestream"
        );
        assert_eq!(
            subscribe_url(JETSTREAM_HOST, Some(1_797_626_857_705_406)),
            "wss://jetstream.us-east.bsky.network/subscribe?wantedCollections=place.stream.livestream&cursor=1797626857705406"
        );
    }

    #[test]
    fn parses_a_livestream_create() {
        let raw = r#"{"did":"did:plc:abc","time_us":1797626913585304,"kind":"commit","cursor":29001287074,
            "commit":{"rev":"r","operation":"create","collection":"place.stream.livestream","rkey":"3kxyz","record":{}}}"#;
        assert_eq!(
            parse_message(raw),
            Some(Message {
                time_us: 1_797_626_913_585_304,
                action: Action::LivestreamCreated { did: "did:plc:abc".into(), rkey: "3kxyz".into(), title: None, url: None, ended_at: None },
            })
        );
    }

    #[test]
    fn an_update_that_sets_endedAt_is_a_livestream_ended_event() {
        let raw = r#"{"did":"did:plc:abc","time_us":5,"kind":"commit",
            "commit":{"operation":"update","collection":"place.stream.livestream","rkey":"3kxyz",
            "record":{"title":"t","createdAt":"2026-12-19T02:00:00.000Z","endedAt":"2026-12-19T03:00:00.000Z"}}}"#;
        assert_eq!(
            parse_message(raw),
            Some(Message { time_us: 5, action: Action::LivestreamEnded { did: "did:plc:abc".into(), rkey: "3kxyz".into() } })
        );
    }

    #[test]
    fn parses_a_simulated_streamplace_livestream_event() {
        // A Jetstream envelope carrying a full place.stream.livestream record, shaped
        // as the Streamplace lexicon describes it (title, url, createdAt, lastSeenAt).
        let raw = r#"{"did":"did:plc:streamer","time_us":1797643000000001,"kind":"commit","cursor":29100000001,
            "commit":{"rev":"3ksim","operation":"create","collection":"place.stream.livestream","rkey":"3ksimstream",
            "cid":"bafysim","record":{"$type":"place.stream.livestream","title":"Sandbox test stream",
            "url":"https://stream.example.test/streamer","createdAt":"2026-12-19T02:10:00.000Z",
            "lastSeenAt":"2026-12-19T02:10:05.000Z"}}}"#;
        assert_eq!(
            parse_message(raw),
            Some(Message {
                time_us: 1_797_643_000_000_001,
                action: Action::LivestreamCreated {
                    did: "did:plc:streamer".into(),
                    rkey: "3ksimstream".into(),
                    title: Some("Sandbox test stream".into()),
                    url: Some("https://stream.example.test/streamer".into()),
                    ended_at: None,
                },
            })
        );
    }

    #[test]
    fn deletes_updates_and_other_collections_are_ignored_but_still_advance_the_cursor() {
        let delete = r#"{"did":"did:plc:abc","time_us":5,"kind":"commit","commit":{"operation":"delete","collection":"place.stream.livestream","rkey":"x"}}"#;
        let update = r#"{"did":"did:plc:abc","time_us":6,"kind":"commit","commit":{"operation":"update","collection":"place.stream.livestream","rkey":"x","record":{}}}"#;
        let post = r#"{"did":"did:plc:abc","time_us":7,"kind":"commit","commit":{"operation":"create","collection":"app.bsky.feed.post","rkey":"x"}}"#;
        let identity = r#"{"did":"did:plc:abc","time_us":8,"kind":"identity"}"#;
        for (raw, time_us) in [(delete, 5), (update, 6), (post, 7), (identity, 8)] {
            assert_eq!(parse_message(raw), Some(Message { time_us, action: Action::Ignored }));
        }
    }

    #[test]
    fn junk_and_messages_without_time_are_skipped() {
        assert_eq!(parse_message("not json"), None);
        assert_eq!(parse_message(r#"{"kind":"commit"}"#), None);
    }

    #[test]
    fn seen_rejects_repeats_and_forgets_the_oldest_past_capacity() {
        let mut seen = Seen::new(2);
        assert!(seen.insert("a"));
        assert!(!seen.insert("a"));
        assert!(seen.insert("b"));
        assert!(seen.insert("c")); // evicts "a"
        assert!(seen.insert("a"));
    }

    #[test]
    fn cursor_round_trips_and_a_missing_file_is_no_cursor() {
        let dir = std::env::temp_dir().join(format!("clyde-jetstream-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cursor");
        let _ = std::fs::remove_file(&path);
        assert_eq!(load_cursor(&path).unwrap(), None);
        save_cursor(&path, 42).unwrap();
        assert_eq!(load_cursor(&path).unwrap(), Some(42));
        save_cursor(&path, 43).unwrap();
        assert_eq!(load_cursor(&path).unwrap(), Some(43));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
