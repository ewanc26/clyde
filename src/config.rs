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
    /// DID of the Colibri AppView, with its service fragment. Default is production.
    pub appview_did: String,
    /// PLC directory used to resolve DIDs. Default is plc.directory.
    pub plc_url: String,
    /// Host of the events socket. Default is production.
    pub events_host: String,
    /// Extra CA certificate (PEM) to trust, for sandboxes with a private CA.
    pub ca_file: Option<String>,
    /// When true, every write is logged as "would ..." and not sent.
    pub dry_run: bool,
    /// Bluesky AppView used for list members and handles. Default is production.
    pub bsky_api: String,
}

fn optional(get: &impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    get(name)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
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
    let minutes_raw =
        optional(&get, "COLIBRI_BOT_RECONCILE_MINUTES").unwrap_or_else(|| "15".into());
    let reconcile_minutes: u64 =
        minutes_raw
            .parse()
            .ok()
            .filter(|m| *m >= 1)
            .with_context(|| {
                format!("COLIBRI_BOT_RECONCILE_MINUTES must be at least 1, got \"{minutes_raw}\"")
            })?;

    Ok(Config {
        bot_identifier: required(&get, "COLIBRI_BOT_HANDLE")?,
        bot_password: required(&get, "COLIBRI_BOT_PASSWORD")?,
        space_did,
        list: required(&get, "COLIBRI_BOT_LIST")?,
        role_name: optional(&get, "COLIBRI_BOT_ROLE_NAME").unwrap_or_else(|| "Supporter".into()),
        invite: optional(&get, "COLIBRI_BOT_INVITE"),
        reconcile_minutes,
        pds_url: optional(&get, "COLIBRI_BOT_PDS_URL"),
        appview_did: optional(&get, "COLIBRI_BOT_APPVIEW")
            .unwrap_or_else(|| crate::colibri::DEFAULT_APPVIEW_DID.into()),
        plc_url: optional(&get, "COLIBRI_BOT_PLC_URL").unwrap_or_else(|| crate::PLC_URL.into()),
        events_host: optional(&get, "COLIBRI_BOT_EVENTS_HOST")
            .unwrap_or_else(|| crate::events::EVENTS_HOST.into()),
        ca_file: optional(&get, "COLIBRI_BOT_CA_FILE"),
        dry_run: parse_dry_run(optional(&get, "COLIBRI_BOT_DRY_RUN"))?,
        bsky_api: optional(&get, "COLIBRI_BOT_BSKY_API")
            .unwrap_or_else(|| crate::bluesky::PUBLIC_APPVIEW.into()),
    })
}

/// Reads settings from the process environment.
pub fn from_env() -> Result<Config> {
    parse_config(|name| std::env::var(name).ok())
}

/// Reads `COLIBRI_BOT_DRY_RUN`. Unset means off. Anything unrecognised is an error,
/// so a typo cannot silently leave writes switched on.
pub fn parse_dry_run(value: Option<String>) -> Result<bool> {
    match value.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("0" | "false" | "no" | "off") => Ok(false),
        Some("1" | "true" | "yes" | "on") => Ok(true),
        Some(other) => bail!("COLIBRI_BOT_DRY_RUN must be true or false, got \"{other}\""),
    }
}

fn is_did(s: &str) -> bool {
    let mut parts = s.splitn(3, ':');
    parts.next() == Some("did")
        && parts
            .next()
            .is_some_and(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_lowercase()))
        && parts.next().is_some_and(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_defaults_off_and_rejects_typos() {
        assert!(!parse_dry_run(None).unwrap());
        assert!(!parse_dry_run(Some("false".into())).unwrap());
        assert!(parse_dry_run(Some("TRUE".into())).unwrap());
        assert!(parse_dry_run(Some("1".into())).unwrap());
        assert!(parse_dry_run(Some("ture".into())).is_err());
    }

    fn base(k: &str) -> Option<String> {
        match k {
            "COLIBRI_BOT_SPACE_DID" => Some("did:plc:space".to_string()),
            "COLIBRI_BOT_HANDLE" => Some("bot.test".to_string()),
            "COLIBRI_BOT_PASSWORD" => Some("pw".to_string()),
            "COLIBRI_BOT_LIST" => Some("at://did:plc:x/app.bsky.graph.list/1".to_string()),
            _ => None,
        }
    }

    #[test]
    fn endpoints_default_to_production() {
        let cfg = parse_config(base).unwrap();
        assert_eq!(cfg.plc_url, "https://plc.directory");
        assert_eq!(cfg.events_host, "api.colibri.social");
        assert_eq!(cfg.appview_did, crate::colibri::DEFAULT_APPVIEW_DID);
        assert_eq!(cfg.ca_file, None);
        assert_eq!(cfg.bsky_api, "https://public.api.bsky.app");
    }

    #[test]
    fn sandbox_overrides_take_effect() {
        let sandbox = |k: &str| match k {
            "COLIBRI_BOT_PLC_URL" => Some("https://plc.atmosbox.test".to_string()),
            "COLIBRI_BOT_EVENTS_HOST" => Some("appview.atmosbox.test".to_string()),
            "COLIBRI_BOT_APPVIEW" => {
                Some("did:web:appview.atmosbox.test#colibri_appview".to_string())
            }
            "COLIBRI_BOT_CA_FILE" => Some("/ca/root.crt".to_string()),
            other => base(other),
        };
        let cfg = parse_config(sandbox).unwrap();
        assert_eq!(cfg.plc_url, "https://plc.atmosbox.test");
        assert_eq!(cfg.events_host, "appview.atmosbox.test");
        assert_eq!(
            cfg.appview_did,
            "did:web:appview.atmosbox.test#colibri_appview"
        );
        assert_eq!(cfg.ca_file.as_deref(), Some("/ca/root.crt"));
    }
}
