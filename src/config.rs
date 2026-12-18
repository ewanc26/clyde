//! Settings read from environment variables.

use anyhow::{bail, Context, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Bot account handle or DID.
    pub bot_identifier: String,
    /// Bot account password. Never logged.
    pub bot_password: String,
    /// DID of the Colibri space to manage.
    pub space_did: String,
    /// Bluesky list: a `bsky.app` list URL or an `at://` list URI.
    pub list: String,
    /// Role name to grant, matched exactly.
    pub role_name: String,
    /// Invite link, used once if the bot is not yet a member.
    pub invite: Option<String>,
    /// Minutes between full reconciliations.
    pub reconcile_minutes: u64,
    /// Optional sandbox overrides.
    pub pds_url: Option<String>,
    pub appview: Option<String>,
}

fn optional(get: &impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn required(get: &impl Fn(&str) -> Option<String>, name: &str) -> Result<String> {
    optional(get, name).with_context(|| format!("Missing required environment variable {name}"))
}

/// Parses settings from a lookup function, so tests can pass a fixed map.
pub fn parse_config(get: impl Fn(&str) -> Option<String>) -> Result<Config> {
    let space_did = required(&get, "COLIBRI_BOT_SPACE_DID")?;
    if !is_did(&space_did) {
        bail!("COLIBRI_BOT_SPACE_DID must be a DID, got \"{space_did}\"");
    }
    let minutes_raw = optional(&get, "COLIBRI_BOT_RECONCILE_MINUTES").unwrap_or_else(|| "15".into());
    let reconcile_minutes: u64 = minutes_raw
        .parse()
        .ok()
        .filter(|m| *m >= 1)
        .with_context(|| format!("COLIBRI_BOT_RECONCILE_MINUTES must be at least 1, got \"{minutes_raw}\""))?;

    Ok(Config {
        bot_identifier: required(&get, "COLIBRI_BOT_HANDLE")?,
        bot_password: required(&get, "COLIBRI_BOT_PASSWORD")?,
        space_did,
        list: required(&get, "COLIBRI_BOT_LIST")?,
        role_name: optional(&get, "COLIBRI_BOT_ROLE_NAME").unwrap_or_else(|| "Supporter".into()),
        invite: optional(&get, "COLIBRI_BOT_INVITE"),
        reconcile_minutes,
        pds_url: optional(&get, "COLIBRI_BOT_PDS_URL"),
        appview: optional(&get, "COLIBRI_BOT_APPVIEW"),
    })
}

/// Reads settings from the process environment.
pub fn from_env() -> Result<Config> {
    parse_config(|name| std::env::var(name).ok())
}

fn is_did(s: &str) -> bool {
    let mut parts = s.splitn(3, ':');
    parts.next() == Some("did")
        && parts.next().is_some_and(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_lowercase()))
        && parts.next().is_some_and(|id| !id.is_empty())
}
