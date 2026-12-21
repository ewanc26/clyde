//! Livestream announcements: when an account a space follows goes live, post a
//! message to the space's announcement channel.
//!
//! # Verified Streamplace live rule (2026-12-19)
//!
//! `place.stream.livestream` has no separate "is live" field. Streamplace's
//! [lexicon](https://stream.place/docs/lex-reference/place-stream-livestream)
//! defines `endedAt` as the end of the stream, and its `getLiveUsers` response
//! contains records without it. Real records from `sleepytealcoder.com` confirm
//! both sides: `3n4zpcqks7o25` is listed live with no `endedAt`, a `lastSeenAt`
//! that advances while the stream is flowing, and `idleTimeoutSeconds: 300`;
//! `3n4ksml4sst22` has `endedAt` set to the same instant as its last heartbeat.
//!
//! Streamplace updates `lastSeenAt` from its per-segment heartbeat, and its
//! [idle-timeout finalizer](https://tangled.org/stream.place/streamplace/commit/bb8ffbbe4dc799870d12e256f9f13bafd0bf5ba9)
//! writes `endedAt` once that heartbeat goes stale; `idleTimeoutSeconds: 0`
//! disables the timeout. The Bluesky app uses a stricter display rule (a fresh
//! heartbeat *and* no `endedAt`) for its LIVE badge, but Clyde follows
//! Streamplace's record rule: announce a create with no `endedAt`, and treat an
//! update that sets it as the end.

use crate::bluesky;
use crate::colibri::{self, Session, Write};
use crate::jetstream::Livestream;
use crate::settings::SpaceSettings;
use anyhow::Result;

/// A livestream is live until Streamplace writes `endedAt` onto its record.
/// The module docs record the real streams this rule was checked against.
pub fn is_live(livestream: &Livestream) -> bool {
    livestream.ended_at.is_none()
}

/// The text posted for a livestream.
pub fn message_text(livestream: &Livestream) -> String {
    let title = livestream
        .title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} is live", livestream.did));
    match &livestream.url {
        Some(url) if !url.is_empty() => format!("🔴 {title}\n{url}"),
        _ => format!("🔴 {title}"),
    }
}

/// Posts the announcement if the space has a channel set and the streamer is followed.
/// `None` means nothing was due: no channel, or the account is not followed.
pub async fn announce(
    http: &reqwest::Client,
    session: &Session,
    settings: &SpaceSettings,
    bsky_api: &str,
    livestream: &Livestream,
) -> Result<Option<Write>> {
    let Some(channel) = &settings.announce_channel else {
        return Ok(None);
    };
    if !is_live(livestream) {
        return Ok(None);
    }
    let members = bluesky::fetch_list_members(http, bsky_api, &settings.list).await?;
    if !settings.follow_set(&members).contains(&livestream.did) {
        return Ok(None);
    }
    Ok(Some(
        colibri::post_message(http, session, channel, &message_text(livestream)).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(title: Option<&str>, url: Option<&str>) -> Livestream {
        Livestream {
            did: "did:plc:streamer".into(),
            uri: "at://did:plc:streamer/place.stream.livestream/1".into(),
            title: title.map(Into::into),
            url: url.map(Into::into),
            ended_at: None,
        }
    }

    #[test]
    fn an_ended_stream_is_not_live() {
        let mut ended = stream(Some("Old show"), None);
        assert!(is_live(&ended));
        ended.ended_at = Some("2026-12-19T02:00:00.000Z".into());
        assert!(!is_live(&ended));
    }

    #[test]
    fn text_has_the_title_and_the_url() {
        assert_eq!(
            message_text(&stream(Some("Friday show"), Some("https://s.example/x"))),
            "🔴 Friday show\nhttps://s.example/x"
        );
    }

    #[test]
    fn text_falls_back_to_the_did_without_a_title_or_url() {
        assert_eq!(
            message_text(&stream(None, None)),
            "🔴 did:plc:streamer is live"
        );
        assert_eq!(
            message_text(&stream(Some("  "), Some(""))),
            "🔴 did:plc:streamer is live"
        );
    }
}
