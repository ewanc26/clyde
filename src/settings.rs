//! Per-space settings, stored as a record in the bot account's own repo.
//!
//! The record uses the NSID `uk.ewancroft.clyde.spaceSettings` (schema in
//! `lexicons/`), and its record key is the space DID. Reads and writes go to
//! the bot's PDS, not to Colibri.

use crate::colibri::{pds_get, pds_post, Session, Write};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const SETTINGS_NSID: &str = "uk.ewancroft.clyde.spaceSettings";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceSettings {
    /// DID of the space. Also the record key.
    pub space: String,
    /// Role to grant, matched exactly by name.
    pub role_name: String,
    /// AT-URI of the Bluesky list whose members get the role.
    pub list: String,
}

impl SpaceSettings {
    /// Checks the fields before anything is written.
    pub fn validate(&self) -> Result<()> {
        if !self.space.starts_with("did:") {
            bail!("space must be a DID, got \"{}\"", self.space);
        }
        if self.role_name.trim().is_empty() || self.role_name.chars().count() > 100 {
            bail!("roleName must be 1 to 100 characters");
        }
        if !self.list.starts_with("at://") {
            bail!("list must be an at:// URI, got \"{}\"", self.list);
        }
        Ok(())
    }

    /// The record body, with `$type` set.
    pub fn to_record(&self) -> Value {
        let mut record = serde_json::to_value(self).expect("settings serialise");
        record["$type"] = json!(SETTINGS_NSID);
        record
    }

    /// Reads a record body back. The `$type` field is not checked here, so the
    /// caller must have fetched it from the right collection.
    pub fn from_record(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).context("not a clyde space settings record")
    }
}

/// Reads the settings for a space from the bot's repo. `None` if none are stored.
pub async fn get(http: &reqwest::Client, s: &Session, space: &str) -> Result<Option<SpaceSettings>> {
    let reply = pds_get(
        http,
        s,
        "com.atproto.repo.getRecord",
        &[
            ("repo", s.did.clone()),
            ("collection", SETTINGS_NSID.into()),
            ("rkey", space.into()),
        ],
    )
    .await;
    match reply {
        Ok(record) => Ok(Some(SpaceSettings::from_record(&record["value"])?)),
        Err(e) if e.to_string().contains("RecordNotFound") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes the settings for a space to the bot's repo. In a dry run, validates
/// and returns `Write::DryRun` without sending the write.
pub async fn put(http: &reqwest::Client, s: &Session, settings: &SpaceSettings) -> Result<Write> {
    settings.validate()?;
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    pds_post(
        http,
        s,
        "com.atproto.repo.putRecord",
        &json!({
            "repo": s.did,
            "collection": SETTINGS_NSID,
            "rkey": settings.space,
            "record": settings.to_record(),
        }),
    )
    .await?;
    Ok(Write::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SpaceSettings {
        SpaceSettings {
            space: "did:plc:space".into(),
            role_name: "Supporter".into(),
            list: "at://did:plc:bot/app.bsky.graph.list/3kabc".into(),
        }
    }

    #[test]
    fn record_round_trips_with_type_and_camel_case_fields() {
        let record = sample().to_record();
        assert_eq!(record["$type"], SETTINGS_NSID);
        assert_eq!(record["roleName"], "Supporter");
        assert_eq!(SpaceSettings::from_record(&record).unwrap(), sample());
    }

    #[test]
    fn validation_rejects_bad_fields() {
        let mut s = sample();
        s.space = "not-a-did".into();
        assert!(s.validate().is_err());
        let mut s = sample();
        s.role_name = "  ".into();
        assert!(s.validate().is_err());
        let mut s = sample();
        s.list = "https://bsky.app/profile/x/lists/y".into();
        assert!(s.validate().is_err());
        assert!(sample().validate().is_ok());
    }

    #[tokio::test]
    async fn dry_run_put_validates_and_sends_nothing() {
        let http = reqwest::Client::new();
        // Points nowhere: a dry run must not connect.
        let s = Session {
            jwt: "t".into(),
            did: "did:plc:bot".into(),
            pds: "http://127.0.0.1:1".into(),
            appview_did: crate::colibri::DEFAULT_APPVIEW_DID.into(),
            dry_run: true,
        };
        assert_eq!(put(&http, &s, &sample()).await.unwrap(), Write::DryRun);
        let mut bad = sample();
        bad.list = "nope".into();
        assert!(put(&http, &s, &bad).await.is_err());
    }
}
