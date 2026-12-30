//! The moderation case log. Each warn, kick, ban, unban or softban clyde performs gets a
//! `uk.ewancroft.clyde.case` record in the bot account's own repo (schema in
//! `lexicons/`). The record key is a hex microsecond timestamp, so cases sort by time.

use crate::colibri::{pds_get, pds_post, Session, Write};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const CASE_NSID: &str = "uk.ewancroft.clyde.case";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaseAction {
    Warn,
    Kick,
    Ban,
    Unban,
    Softban,
    Tempban,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Case {
    pub space: String,
    pub action: CaseAction,
    pub subject: String,
    pub moderator: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at: String,
}

/// A case read back from the repo, with the record key needed to delete it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCase {
    pub rkey: String,
    pub case: Case,
}

impl Case {
    pub fn validate(&self) -> Result<()> {
        if !self.space.starts_with("did:") || !self.subject.starts_with("did:") {
            bail!("space and subject must be DIDs");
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
        let mut record = serde_json::to_value(self).expect("case serialises");
        record["$type"] = json!(CASE_NSID);
        record
    }

    /// Reads a case body back from a repo record's value.
    pub fn from_record(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).context("not a clyde case record")
    }
}

/// Record key: the current time in microseconds, as hex. Sortable and valid as an rkey.
pub fn rkey_now() -> String {
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros())
        .unwrap_or_default();
    format!("{micros:x}")
}

/// Writes a case record to the bot's repo. Gated by dry run like every other write.
pub async fn record(http: &reqwest::Client, s: &Session, case: &Case, rkey: &str) -> Result<Write> {
    case.validate()?;
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.putRecord",
        &json!({ "repo": s.did, "collection": CASE_NSID, "rkey": rkey, "record": case.to_record() }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Deletes a case record from the bot's repo. Gated by dry run.
pub async fn delete(http: &reqwest::Client, s: &Session, rkey: &str) -> Result<Write> {
    if rkey.trim().is_empty() {
        bail!("case record key is empty");
    }
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.deleteRecord",
        &json!({ "repo": s.did, "collection": CASE_NSID, "rkey": rkey }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Lists every case record in the bot's repo, following pagination.
pub async fn list(http: &reqwest::Client, s: &Session) -> Result<Vec<StoredCase>> {
    let mut cases = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query = vec![
            ("repo", s.did.clone()),
            ("collection", CASE_NSID.to_string()),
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
            let case = Case::from_record(&record["value"])?;
            cases.push(StoredCase { rkey, case });
        }
        match page["cursor"].as_str() {
            Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
            _ => break,
        }
    }
    Ok(cases)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Case {
        Case {
            space: "did:plc:space".into(),
            action: CaseAction::Ban,
            subject: "did:plc:member".into(),
            moderator: "did:plc:bot".into(),
            reason: Some("spam".into()),
            created_at: "2026-12-18T20:00:00Z".into(),
        }
    }

    #[test]
    fn record_has_type_and_lowercase_action() {
        let r = sample().to_record();
        assert_eq!(r["$type"], CASE_NSID);
        assert_eq!(r["action"], "ban");
        assert_eq!(r["createdAt"], "2026-12-18T20:00:00Z");
        assert_eq!(Case::from_record(&r).unwrap(), sample());
    }

    #[test]
    fn reason_is_optional_and_length_checked() {
        let mut c = sample();
        c.reason = None;
        assert!(c.to_record().get("reason").is_none());
        c.reason = Some("x".repeat(513));
        assert!(c.validate().is_err());
    }

    #[test]
    fn rkeys_are_hex_and_valid() {
        let k = rkey_now();
        assert!(!k.is_empty() && k.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[tokio::test]
    async fn dry_run_delete_sends_nothing() {
        let http = reqwest::Client::new();
        let s = Session {
            client: None,
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
            modules: None,
        };
        assert_eq!(delete(&http, &s, "3kabc").await.unwrap(), Write::DryRun);
        assert!(delete(&http, &s, " ").await.is_err());
    }
}
