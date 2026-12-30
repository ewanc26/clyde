//! Per-member moderator notes. Each note is a `uk.ewancroft.clyde.note`
//! record in the bot account's repo, so notes survive restarts and can be
//! listed or removed later.

use crate::colibri::{pds_get, pds_post, Session, Write};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const NOTE_NSID: &str = "uk.ewancroft.clyde.note";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub space: String,
    pub subject: String,
    pub moderator: String,
    pub note: String,
    pub created_at: String,
}

/// A note read back from the bot's repo, with the record key needed to delete it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredNote {
    pub rkey: String,
    pub note: Note,
}

impl Note {
    pub fn validate(&self) -> Result<()> {
        if !self.space.starts_with("did:")
            || !self.subject.starts_with("did:")
            || !self.moderator.starts_with("did:")
        {
            bail!("space, subject and moderator must be DIDs");
        }
        if self.note.trim().is_empty() || self.note.chars().count() > 1000 {
            bail!("note must be 1 to 1000 characters");
        }
        Ok(())
    }

    pub fn to_record(&self) -> Value {
        let mut record = serde_json::to_value(self).expect("note serialises");
        record["$type"] = json!(NOTE_NSID);
        record
    }

    pub fn from_record(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).context("not a clyde note record")
    }
}

/// Writes a note record to the bot's repo. Gated by dry run.
pub async fn record(http: &reqwest::Client, s: &Session, note: &Note, rkey: &str) -> Result<Write> {
    note.validate()?;
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.putRecord",
        &json!({ "repo": s.did, "collection": NOTE_NSID, "rkey": rkey, "record": note.to_record() }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Deletes a note record from the bot's repo. Gated by dry run.
pub async fn delete(http: &reqwest::Client, s: &Session, rkey: &str) -> Result<Write> {
    if rkey.trim().is_empty() {
        bail!("note record key is empty");
    }
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.deleteRecord",
        &json!({ "repo": s.did, "collection": NOTE_NSID, "rkey": rkey }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Lists every note in the bot's repo, following pagination.
pub async fn list(http: &reqwest::Client, s: &Session) -> Result<Vec<StoredNote>> {
    let mut notes = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query = vec![
            ("repo", s.did.clone()),
            ("collection", NOTE_NSID.to_string()),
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
            let note = Note::from_record(&record["value"])?;
            notes.push(StoredNote { rkey, note });
        }
        match page["cursor"].as_str() {
            Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
            _ => break,
        }
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Note {
        Note {
            space: "did:plc:space".into(),
            subject: "did:plc:member".into(),
            moderator: "did:plc:bot".into(),
            note: "Warned about spamming links.".into(),
            created_at: "2026-12-19T20:00:00Z".into(),
        }
    }

    #[test]
    fn record_has_type_and_round_trips() {
        let r = sample().to_record();
        assert_eq!(r["$type"], NOTE_NSID);
        assert_eq!(r["createdAt"], "2026-12-19T20:00:00Z");
        assert_eq!(Note::from_record(&r).unwrap(), sample());
    }

    #[test]
    fn validation_rejects_bad_fields() {
        let mut bad = sample();
        bad.subject = "not-a-did".into();
        assert!(bad.validate().is_err());
        let mut bad = sample();
        bad.note = "   ".into();
        assert!(bad.validate().is_err());
        let mut bad = sample();
        bad.note = "x".repeat(1001);
        assert!(bad.validate().is_err());
    }

    #[tokio::test]
    async fn dry_run_record_and_delete_send_nothing() {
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
            record(&http, &s, &sample(), "3knote").await.unwrap(),
            Write::DryRun
        );
        assert_eq!(delete(&http, &s, "3knote").await.unwrap(), Write::DryRun);
        assert!(delete(&http, &s, " ").await.is_err());
    }
}
