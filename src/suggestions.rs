//! Per-space suggestions. A member uses `!suggest TEXT`; clyde posts it to the
//! space's suggestions channel with vote reactions and stores a
//! `uk.ewancroft.clyde.suggestion` record in its own repo so moderators can
//! review and decide on it later.

use crate::colibri::{pds_get, pds_post, Session, Write};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const SUGGESTION_NSID: &str = "uk.ewancroft.clyde.suggestion";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SuggestionStatus {
    Open,
    Approved,
    Denied,
    Considered,
    Implemented,
}

impl SuggestionStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "open" => Some(Self::Open),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            "considered" => Some(Self::Considered),
            "implemented" => Some(Self::Implemented),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Considered => "considered",
            Self::Implemented => "implemented",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub space: String,
    pub channel: String,
    /// Record key of the bot's suggestion message in the suggestions channel.
    pub message: String,
    pub author: String,
    pub text: String,
    pub status: SuggestionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at: String,
}

/// A suggestion read back from the bot's repo, with its record key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSuggestion {
    pub rkey: String,
    pub suggestion: Suggestion,
}

impl Suggestion {
    pub fn validate(&self) -> Result<()> {
        if !self.space.starts_with("did:") || !self.author.starts_with("did:") {
            bail!("space and author must be DIDs");
        }
        if !self.channel.starts_with("at:space/") {
            bail!(
                "channel must be a channel space-ref, got \"{}\"",
                self.channel
            );
        }
        if self.message.trim().is_empty() || self.message.contains('/') {
            bail!("message must be a record key, got \"{}\"", self.message);
        }
        if self.text.trim().is_empty() || self.text.chars().count() > 1000 {
            bail!("suggestion text must be 1 to 1000 characters");
        }
        if self
            .reason
            .as_ref()
            .is_some_and(|r| r.chars().count() > 512)
        {
            bail!("reason must be at most 512 characters");
        }
        Ok(())
    }

    pub fn to_record(&self) -> Value {
        let mut record = serde_json::to_value(self).expect("suggestion serialises");
        record["$type"] = json!(SUGGESTION_NSID);
        record
    }

    pub fn from_record(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).context("not a clyde suggestion record")
    }
}

/// The text after `!suggest`, or `None` if the message is not a suggestion.
pub fn suggestion_text(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("!suggest")?;
    if rest.is_empty() {
        return Some("");
    }
    if rest.starts_with(char::is_whitespace) {
        Some(rest.trim())
    } else {
        None
    }
}

/// Writes a suggestion record to the bot's repo. Gated by dry run.
pub async fn record(
    http: &reqwest::Client,
    s: &Session,
    suggestion: &Suggestion,
    rkey: &str,
) -> Result<Write> {
    suggestion.validate()?;
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.putRecord",
        &json!({ "repo": s.did, "collection": SUGGESTION_NSID, "rkey": rkey, "record": suggestion.to_record() }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Reads one suggestion record, or `None` if it does not exist.
pub async fn get(http: &reqwest::Client, s: &Session, rkey: &str) -> Result<Option<Suggestion>> {
    let reply = pds_get(
        http,
        s,
        "com.atproto.repo.getRecord",
        &[
            ("repo", s.did.clone()),
            ("collection", SUGGESTION_NSID.into()),
            ("rkey", rkey.into()),
        ],
    )
    .await;
    match reply {
        Ok(record) => Ok(Some(Suggestion::from_record(&record["value"])?)),
        Err(e) if crate::atp::has_code(&e, "RecordNotFound") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Lists every suggestion in the bot's repo, following pagination.
pub async fn list(http: &reqwest::Client, s: &Session) -> Result<Vec<StoredSuggestion>> {
    let mut suggestions = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query = vec![
            ("repo", s.did.clone()),
            ("collection", SUGGESTION_NSID.to_string()),
            ("limit", "100".to_string()),
        ];
        if let Some(c) = &cursor {
            query.push(("cursor", c.clone()));
        }
        let page = pds_get(http, s, "com.atproto.repo.listRecords", &query).await?;
        for record in page["records"].as_array().into_iter().flatten() {
            let rkey = record["uri"]
                .as_str()
                .and_then(|uri| uri.rsplit('/').next())
                .unwrap_or_default()
                .to_string();
            if rkey.is_empty() {
                continue;
            }
            let suggestion = Suggestion::from_record(&record["value"])?;
            suggestions.push(StoredSuggestion { rkey, suggestion });
        }
        match page["cursor"].as_str() {
            Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
            _ => break,
        }
    }
    Ok(suggestions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Suggestion {
        Suggestion {
            space: "did:plc:space".into(),
            channel: "at:space/did:plc:space/social.colibri.beta.channel.text/3n4xxmp2s222g".into(),
            message: "3n4suggestmsg".into(),
            author: "did:plc:alice".into(),
            text: "Add a monthly community call".into(),
            status: SuggestionStatus::Open,
            reason: None,
            created_at: "2026-12-19T20:00:00Z".into(),
        }
    }

    #[test]
    fn suggestion_text_parses_the_bang_command() {
        assert_eq!(
            suggestion_text("!suggest a new channel"),
            Some("a new channel")
        );
        assert_eq!(
            suggestion_text("  !suggest   spaced idea "),
            Some("spaced idea")
        );
        assert_eq!(suggestion_text("!suggest"), Some(""));
        assert_eq!(suggestion_text("!suggested thing"), None);
        assert_eq!(suggestion_text("please suggest this"), None);
    }

    #[test]
    fn record_round_trips_and_validates_fields() {
        let r = sample().to_record();
        assert_eq!(r["$type"], SUGGESTION_NSID);
        assert_eq!(r["status"], "open");
        assert_eq!(Suggestion::from_record(&r).unwrap(), sample());

        let mut bad = sample();
        bad.channel = "nope".into();
        assert!(bad.validate().is_err());
        let mut bad = sample();
        bad.text = "   ".into();
        assert!(bad.validate().is_err());
        let mut bad = sample();
        bad.reason = Some("x".repeat(513));
        assert!(bad.validate().is_err());
    }

    #[test]
    fn status_round_trips_lowercase() {
        for status in [
            SuggestionStatus::Open,
            SuggestionStatus::Approved,
            SuggestionStatus::Denied,
            SuggestionStatus::Considered,
            SuggestionStatus::Implemented,
        ] {
            assert_eq!(SuggestionStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(SuggestionStatus::parse("nope"), None);
    }

    #[tokio::test]
    async fn dry_run_record_sends_nothing() {
        let http = reqwest::Client::new();
        let s = Session {
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
        };
        assert_eq!(
            record(&http, &s, &sample(), "3n4suggestmsg").await.unwrap(),
            Write::DryRun
        );
    }
}
