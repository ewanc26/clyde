//! Settings read from environment variables.

use anyhow::{bail, Context, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Bot account handle or DID.
    pub bot_identifier: String,
    /// How the bot signs in. OAuth never falls back to a password.
    pub auth: crate::oauth::Auth,
    /// DID of the space this settings value is for. With several spaces this is the one
    /// selected for a command, or the first space when the whole list is loaded.
    pub space_did: String,
    /// Every space this process manages, in order. The first is the primary space, which
    /// keeps the original state file names. Always contains `space_did`.
    pub space_dids: Vec<String>,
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

/// The sign-in mode and its settings. Password is the default. With OAuth a
/// password is not required and is ignored, and `COLIBRI_BOT_PDS_URL` is
/// refused because rewriting the host breaks the DPoP proof.
pub fn parse_auth(get: &impl Fn(&str) -> Option<String>) -> Result<crate::oauth::Auth> {
    match optional(get, "COLIBRI_BOT_AUTH").as_deref() {
        None | Some("password") => Ok(crate::oauth::Auth::Password(required(
            get,
            "COLIBRI_BOT_PASSWORD",
        )?)),
        Some("oauth") => {
            if optional(get, "COLIBRI_BOT_PDS_URL").is_some() {
                bail!("COLIBRI_BOT_PDS_URL cannot be used with COLIBRI_BOT_AUTH=oauth; the PDS comes from the DID document");
            }
            let settings = crate::oauth::OAuthSettings {
                client_id: required(get, "COLIBRI_BOT_OAUTH_CLIENT_ID")?,
                redirect_uri: required(get, "COLIBRI_BOT_OAUTH_REDIRECT_URI")?,
                key_file: optional(get, "COLIBRI_BOT_OAUTH_KEY_FILE")
                    .unwrap_or_else(|| ".clyde-oauth-key.json".into())
                    .into(),
                session_file: optional(get, "COLIBRI_BOT_OAUTH_SESSION_FILE")
                    .unwrap_or_else(|| ".clyde-oauth-session.json".into())
                    .into(),
                modules: crate::oauth::Modules::parse(
                    optional(get, "COLIBRI_BOT_OAUTH_MODULES").as_deref(),
                )?,
            };
            settings.validate()?;
            Ok(crate::oauth::Auth::OAuth(Box::new(settings)))
        }
        Some(other) => bail!("COLIBRI_BOT_AUTH must be password or oauth, got \"{other}\""),
    }
}

/// OAuth settings alone, for `oauth-keygen` and `oauth-metadata`, which run
/// before `COLIBRI_BOT_AUTH` is switched on and need no space or list.
pub fn oauth_settings_from_env() -> Result<crate::oauth::OAuthSettings> {
    let get = |name: &str| std::env::var(name).ok();
    // Reuse the OAuth branch by presenting the mode as oauth.
    let get = |name: &str| {
        if name == "COLIBRI_BOT_AUTH" {
            Some("oauth".to_string())
        } else {
            get(name)
        }
    };
    match parse_auth(&get)? {
        crate::oauth::Auth::OAuth(settings) => Ok(*settings),
        crate::oauth::Auth::Password(_) => unreachable!(),
    }
}

/// Parses settings from a lookup function, so tests can pass a fixed map.
pub fn parse_config(get: impl Fn(&str) -> Option<String>) -> Result<Config> {
    let space_dids = parse_space_dids(&get)?;
    let space_did = space_dids[0].clone();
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
        auth: parse_auth(&get)?,
        space_did,
        space_dids,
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

/// The spaces from `COLIBRI_BOT_SPACE_DIDS` (comma-separated), or from `COLIBRI_BOT_SPACE_DID`
/// when the list is not set. Each must be a DID, and each may appear once.
pub fn parse_space_dids(get: &impl Fn(&str) -> Option<String>) -> Result<Vec<String>> {
    let raw = match optional(get, "COLIBRI_BOT_SPACE_DIDS") {
        Some(list) => list,
        None => required(get, "COLIBRI_BOT_SPACE_DID")?,
    };
    let mut dids: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let did = part.trim();
        if did.is_empty() {
            continue;
        }
        if !is_did(did) {
            bail!("space DIDs must be DIDs, got \"{did}\"");
        }
        if dids.iter().any(|d| d == did) {
            bail!("space \"{did}\" is listed more than once");
        }
        dids.push(did.to_string());
    }
    if dids.is_empty() {
        bail!("COLIBRI_BOT_SPACE_DIDS lists no spaces");
    }
    Ok(dids)
}

/// The state file for one space. The primary space (the first in `space_dids`) keeps `path`.
/// Other spaces get their own file, with the space DID before the extension, so spaces never
/// share a state file.
pub fn space_state_file(
    space_dids: &[String],
    space_did: &str,
    path: std::path::PathBuf,
) -> std::path::PathBuf {
    let primary = space_dids.first().map(String::as_str).unwrap_or(space_did);
    if space_did == primary {
        return path;
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tag = space_did.replace(':', "_");
    let name = match path.extension() {
        Some(ext) => format!("{stem}.{tag}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{tag}"),
    };
    path.with_file_name(name)
}

/// The space chosen with `--space DID` on the command line, for admin commands.
pub static SELECTED_SPACE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Reads every configured space from the process environment. `space_did` is the primary space.
pub fn from_env_all() -> Result<Config> {
    parse_config(|name| std::env::var(name).ok())
}

/// Reads settings for one space. With several spaces configured, a command must choose one
/// with `--space DID`, or it is an error.
pub fn from_env() -> Result<Config> {
    let mut cfg = from_env_all()?;
    match SELECTED_SPACE.get() {
        Some(chosen) => {
            if !cfg.space_dids.iter().any(|d| d == chosen) {
                bail!(
                    "--space {chosen} is not one of the configured spaces: {}",
                    cfg.space_dids.join(", ")
                );
            }
            cfg.space_did = chosen.clone();
        }
        None if cfg.space_dids.len() > 1 => bail!(
            "several spaces are configured ({}); pass --space DID to choose one",
            cfg.space_dids.join(", ")
        ),
        None => {}
    }
    Ok(cfg)
}

impl Config {
    /// A copy of these settings for one of the configured spaces.
    pub fn for_space(&self, did: &str) -> Config {
        let mut cfg = self.clone();
        cfg.space_did = did.to_string();
        cfg
    }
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
    fn space_list_defaults_to_the_single_space_setting() {
        let cfg = parse_config(base).unwrap();
        assert_eq!(cfg.space_did, "did:plc:space");
        assert_eq!(cfg.space_dids, vec!["did:plc:space".to_string()]);
    }

    #[test]
    fn space_list_keeps_order_and_the_first_is_primary() {
        let many = |k: &str| match k {
            "COLIBRI_BOT_SPACE_DIDS" => Some("did:plc:one, did:plc:two ,did:plc:three".to_string()),
            other => base(other),
        };
        let cfg = parse_config(many).unwrap();
        assert_eq!(cfg.space_did, "did:plc:one");
        assert_eq!(
            cfg.space_dids,
            vec!["did:plc:one", "did:plc:two", "did:plc:three"]
        );
        assert_eq!(cfg.for_space("did:plc:two").space_did, "did:plc:two");
    }

    #[test]
    fn space_list_rejects_duplicates_bad_dids_and_empty_lists() {
        let with = |list: &'static str| {
            move |k: &str| match k {
                "COLIBRI_BOT_SPACE_DIDS" => Some(list.to_string()),
                other => base(other),
            }
        };
        assert!(parse_config(with("did:plc:a,did:plc:a")).is_err());
        assert!(parse_config(with("did:plc:a,not-a-did")).is_err());
        assert!(parse_config(with(" , ")).is_err());
    }

    #[test]
    fn only_the_primary_space_keeps_the_original_state_file_names() {
        let spaces = vec!["did:plc:one".to_string(), "did:plc:two".to_string()];
        let levels = std::path::PathBuf::from(".clyde-levels.json");
        assert_eq!(
            space_state_file(&spaces, "did:plc:one", levels.clone()),
            levels
        );
        assert_eq!(
            space_state_file(&spaces, "did:plc:two", levels),
            std::path::PathBuf::from(".clyde-levels.did_plc_two.json")
        );
        assert_eq!(
            space_state_file(
                &spaces,
                "did:plc:two",
                std::path::PathBuf::from(".clyde-jetstream-cursor")
            ),
            std::path::PathBuf::from(".clyde-jetstream-cursor.did_plc_two")
        );
    }

    #[test]
    fn password_is_the_default_and_oauth_needs_none() {
        let cfg = parse_config(base).unwrap();
        assert!(matches!(cfg.auth, crate::oauth::Auth::Password(_)));
        let oauth = |k: &str| match k {
            "COLIBRI_BOT_AUTH" => Some("oauth".to_string()),
            "COLIBRI_BOT_PASSWORD" => None,
            "COLIBRI_BOT_OAUTH_CLIENT_ID" => {
                Some("https://bot.example.org/clyde/client-metadata.json".to_string())
            }
            "COLIBRI_BOT_OAUTH_REDIRECT_URI" => {
                Some("https://bot.example.org/clyde/callback.html".to_string())
            }
            "COLIBRI_BOT_OAUTH_MODULES" => Some("post,roles".to_string()),
            other => base(other),
        };
        let cfg = parse_config(oauth).unwrap();
        assert!(cfg.auth.is_oauth());
        assert!(cfg.auth.allows(crate::oauth::Module::Roles));
        assert!(!cfg.auth.allows(crate::oauth::Module::Moderation));
        // A password set alongside OAuth is ignored, not kept as a fallback.
        let with_password = |k: &str| match k {
            "COLIBRI_BOT_PASSWORD" => Some("pw".to_string()),
            other => oauth(other),
        };
        assert!(parse_config(with_password).unwrap().auth.is_oauth());
        let pds = |k: &str| match k {
            "COLIBRI_BOT_PDS_URL" => Some("https://pds.example.org".to_string()),
            other => oauth(other),
        };
        assert!(parse_config(pds).is_err());
        let bad = |k: &str| match k {
            "COLIBRI_BOT_AUTH" => Some("token".to_string()),
            other => base(other),
        };
        assert!(parse_config(bad).is_err());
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
