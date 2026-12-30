//! OAuth sign-in for the bot account: settings, scopes, keys and metadata.
//! See `docs/oauth-spec.md`.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A feature module the operator can grant. `core` is always on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Module {
    Core,
    Post,
    Roles,
    Greetings,
    Moderation,
    Lockdown,
    Suggestions,
    Avatar,
}

impl Module {
    pub fn name(self) -> &'static str {
        match self {
            Module::Core => "core",
            Module::Post => "post",
            Module::Roles => "roles",
            Module::Greetings => "greetings",
            Module::Moderation => "moderation",
            Module::Lockdown => "lockdown",
            Module::Suggestions => "suggestions",
            Module::Avatar => "avatar",
        }
    }
    fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "core" => Module::Core,
            "post" => Module::Post,
            "roles" => Module::Roles,
            "greetings" => Module::Greetings,
            "moderation" => Module::Moderation,
            "lockdown" => Module::Lockdown,
            "suggestions" => Module::Suggestions,
            "avatar" => Module::Avatar,
            other => bail!(
                "COLIBRI_BOT_OAUTH_MODULES: unknown module \"{other}\"; use core, post, roles, greetings, moderation, lockdown, suggestions or avatar"
            ),
        })
    }
}

/// The modules an operator listed, with implications resolved. `core` is
/// always present; `greetings`, `moderation` and `suggestions` imply `post`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modules(BTreeSet<Module>);

impl Modules {
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        let mut set = BTreeSet::from([Module::Core]);
        for part in raw.unwrap_or_default().split(',') {
            let part = part.trim();
            if !part.is_empty() {
                set.insert(Module::parse(part)?);
            }
        }
        if set.contains(&Module::Greetings)
            || set.contains(&Module::Moderation)
            || set.contains(&Module::Suggestions)
        {
            set.insert(Module::Post);
        }
        Ok(Self(set))
    }
    pub fn has(&self, module: Module) -> bool {
        self.0.contains(&module)
    }
    pub fn names(&self) -> Vec<&'static str> {
        self.0.iter().map(|m| m.name()).collect()
    }
    /// Every scope these modules need, `atproto` first. `aud` is the whole
    /// AppView DID with its fragment, `#` written `%23`, as the reference PDS
    /// compares it exactly. `invite` adds `community.join`.
    pub fn scopes(&self, appview_did: &str, invite: bool) -> Vec<String> {
        let aud = appview_did.replace('#', "%23");
        let rpc = |nsid: &str| format!("rpc:{nsid}?aud={aud}");
        let beta = "social.colibri.beta";
        let mut scopes = vec!["atproto".to_string()];
        // core
        for nsid in [
            "community.listMembers",
            "community.listRoles",
            "community.listChannels",
            "channel.getChannel",
            "channel.listReactions",
            "sync.subscribeEvents",
        ] {
            scopes.push(rpc(&format!("{beta}.{nsid}")));
        }
        if invite {
            scopes.push(rpc(&format!("{beta}.community.join")));
        }
        scopes
            .push("repo:uk.ewancroft.clyde.spaceSettings?action=create&action=update".to_string());
        if self.has(Module::Post) {
            scopes.push(rpc(&format!("{beta}.polyfill.applyWrites")));
        }
        if self.has(Module::Roles) {
            scopes.push(rpc(&format!("{beta}.community.setMemberRoles")));
        }
        if self.has(Module::Greetings) || self.has(Module::Moderation) {
            scopes.push(rpc(&format!("{beta}.community.listModerationLog")));
        }
        if self.has(Module::Moderation) {
            for nsid in [
                "channel.listMessages",
                "community.kick",
                "community.ban",
                "community.unban",
                "community.applyLabel",
            ] {
                scopes.push(rpc(&format!("{beta}.{nsid}")));
            }
            scopes.push("repo:uk.ewancroft.clyde.case".to_string());
            scopes.push("repo:uk.ewancroft.clyde.note".to_string());
        }
        if self.has(Module::Lockdown) {
            scopes.push(rpc(&format!("{beta}.channel.update")));
        }
        if self.has(Module::Suggestions) {
            scopes
                .push("repo:uk.ewancroft.clyde.suggestion?action=create&action=update".to_string());
        }
        if self.has(Module::Avatar) {
            scopes.push(
                "repo:social.colibri.beta.actor.profile?action=create&action=update".to_string(),
            );
            scopes.push("blob:image/png".to_string());
        }
        scopes
    }
}

/// OAuth settings from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthSettings {
    pub client_id: String,
    pub redirect_uri: String,
    pub key_file: PathBuf,
    pub session_file: PathBuf,
    pub modules: Modules,
}

fn https_url(name: &str, value: &str) -> Result<()> {
    let rest = value
        .strip_prefix("https://")
        .with_context(|| format!("{name} must be an https URL, got \"{value}\""))?;
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || !host.contains('.') || value.contains(char::is_whitespace) {
        bail!("{name} must be an https URL with a host, got \"{value}\"");
    }
    Ok(())
}

impl OAuthSettings {
    pub fn validate(&self) -> Result<()> {
        https_url("COLIBRI_BOT_OAUTH_CLIENT_ID", &self.client_id)?;
        https_url("COLIBRI_BOT_OAUTH_REDIRECT_URI", &self.redirect_uri)?;
        let host = |url: &str| {
            url.strip_prefix("https://")
                .unwrap_or(url)
                .split('/')
                .next()
                .unwrap_or_default()
                .to_string()
        };
        if host(&self.client_id) != host(&self.redirect_uri) {
            bail!("COLIBRI_BOT_OAUTH_REDIRECT_URI must be on the same host as COLIBRI_BOT_OAUTH_CLIENT_ID");
        }
        Ok(())
    }
}

/// How the bot signs in. Password is the default; OAuth never falls back to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    Password(String),
    OAuth(Box<OAuthSettings>),
}

impl Auth {
    pub fn is_oauth(&self) -> bool {
        matches!(self, Auth::OAuth(_))
    }
    pub fn modules(&self) -> Option<&Modules> {
        match self {
            Auth::OAuth(settings) => Some(&settings.modules),
            Auth::Password(_) => None,
        }
    }
    /// Whether a module may run. Password mode ignores modules entirely.
    pub fn allows(&self, module: Module) -> bool {
        match self {
            Auth::Password(_) => true,
            Auth::OAuth(settings) => settings.modules.has(module),
        }
    }
}

/// Reads the private JWK at `path`, checking it is a secret EC P-256 key with
/// a `kid`, so a wrong file fails here rather than inside the OAuth client.
pub fn load_key(path: &Path) -> Result<jose_jwk::Jwk> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("could not read the OAuth key file {}", path.display()))?;
    let jwk: jose_jwk::Jwk = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a private JWK", path.display()))?;
    check_key(&jwk)?;
    Ok(jwk)
}

pub fn check_key(jwk: &jose_jwk::Jwk) -> Result<()> {
    match &jwk.key {
        jose_jwk::Key::Ec(ec) if matches!(ec.crv, jose_jwk::EcCurves::P256) && ec.d.is_some() => {}
        _ => bail!("the OAuth key must be a secret EC P-256 key"),
    }
    if jwk.prm.kid.as_deref().unwrap_or_default().is_empty() {
        bail!("the OAuth key has no kid; run `clyde oauth-keygen`");
    }
    Ok(())
}

pub fn key_id(jwk: &jose_jwk::Jwk) -> String {
    jwk.prm.kid.clone().unwrap_or_default()
}

/// Writes a new P-256 private JWK to `path`, mode `0600`, refusing to
/// overwrite. Returns the `kid`.
pub fn keygen(path: &Path) -> Result<String> {
    use std::io::Write;
    let secret = p256::SecretKey::random(&mut rand::rngs::OsRng);
    let key: jose_jwk::Key = jose_jwk::Key::from(&jose_jwk::crypto::Key::from(secret));
    // A kid from the public point, so it is stable and reveals nothing secret.
    let public = serde_json::to_value(&key)?;
    let kid = format!(
        "clyde-{}",
        &format!(
            "{:x}",
            crc32fast::hash(
                format!(
                    "{}{}",
                    public["x"].as_str().unwrap_or_default(),
                    public["y"].as_str().unwrap_or_default()
                )
                .as_bytes()
            )
        )[..8]
    );
    let jwk = jose_jwk::Jwk {
        key,
        prm: jose_jwk::Parameters {
            kid: Some(kid.clone()),
            cls: Some(jose_jwk::Class::Signing),
            alg: Some(jose_jwk::jose_jwa::Algorithm::Signing(
                jose_jwk::jose_jwa::Signing::Es256,
            )),
            ..Default::default()
        },
    };
    let text = serde_json::to_string_pretty(&jwk)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| {
        format!(
            "could not create {}; if it already exists, move it away first (rotation needs a new authorize)",
            path.display()
        )
    })?;
    file.write_all(text.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(kid)
}

/// The client metadata JSON to host at `client_id`, built from the settings
/// so the hosted scope cannot drift from the requested one.
pub fn metadata(settings: &OAuthSettings, appview_did: &str, invite: bool) -> Result<Value> {
    settings.validate()?;
    let mut public = load_key(&settings.key_file)?;
    if let jose_jwk::Key::Ec(ec) = &mut public.key {
        ec.d = None;
    }
    Ok(json!({
        "client_id": settings.client_id,
        "client_name": "Clyde",
        "application_type": "web",
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "redirect_uris": [settings.redirect_uri],
        "scope": settings.modules.scopes(appview_did, invite).join(" "),
        "token_endpoint_auth_method": "private_key_jwt",
        "token_endpoint_auth_signing_alg": "ES256",
        "dpop_bound_access_tokens": true,
        "jwks": { "keys": [serde_json::to_value(&public)?] },
    }))
}

/// The static page to host at the redirect URI. It loads nothing from
/// elsewhere; the operator copies the address bar back into the terminal.
pub const CALLBACK_HTML: &str = include_str!("../assets/callback.html");

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(modules: &str) -> OAuthSettings {
        OAuthSettings {
            client_id: "https://bot.example.org/clyde/client-metadata.json".into(),
            redirect_uri: "https://bot.example.org/clyde/callback.html".into(),
            key_file: PathBuf::from(".clyde-oauth-key.json"),
            session_file: PathBuf::from(".clyde-oauth-session.json"),
            modules: Modules::parse(Some(modules)).unwrap(),
        }
    }

    #[test]
    fn core_is_always_on_and_implications_resolve() {
        let m = Modules::parse(None).unwrap();
        assert!(m.has(Module::Core) && !m.has(Module::Post));
        let m = Modules::parse(Some("greetings, suggestions")).unwrap();
        assert!(m.has(Module::Post) && m.has(Module::Greetings));
        assert!(Modules::parse(Some("nope")).is_err());
    }

    #[test]
    fn scopes_carry_the_encoded_aud_and_no_transition() {
        let scopes = settings("post,roles,moderation,lockdown,suggestions,avatar")
            .modules
            .scopes(crate::colibri::DEFAULT_APPVIEW_DID, true);
        assert_eq!(scopes[0], "atproto");
        assert!(scopes.iter().all(|s| !s.starts_with("transition:")));
        assert!(scopes.contains(
            &"rpc:social.colibri.beta.community.listMembers?aud=did:web:api.colibri.social%23colibri_appview".to_string()
        ));
        assert!(scopes.iter().any(|s| s.contains("community.join")));
        assert!(scopes.contains(&"blob:image/png".to_string()));
        let feeds_only = settings("post").modules.scopes("did:web:x#y", false);
        assert!(!feeds_only
            .iter()
            .any(|s| s.contains("Moderation") || s.contains(".ban")));
        assert!(!feeds_only.iter().any(|s| s.contains("community.join")));
    }

    #[test]
    fn every_call_and_collection_is_in_the_table() {
        // Source scan: every literal NSID in production code must be covered
        // by the full module set, or be a named exemption.
        let full = settings("post,roles,greetings,moderation,lockdown,suggestions,avatar")
            .modules
            .scopes(crate::colibri::DEFAULT_APPVIEW_DID, true)
            .join(" ");
        let exemptions = [
            "com.atproto.sync.getRecord", // #105, broken in both modes
            "com.atproto.repo.getRecord", // repo reads; repo: scopes govern writes
            "com.atproto.repo.listRecords",
            "com.atproto.repo.putRecord", // governed by collection, checked below
            "com.atproto.repo.deleteRecord",
            "com.atproto.repo.uploadBlob",       // blob:image/png
            "com.atproto.server.getServiceAuth", // covered by subscribeEvents rpc scope
            "com.atproto.server.refreshSession", // password mode only
        ];
        let collections = [
            "uk.ewancroft.clyde.spaceSettings",
            "uk.ewancroft.clyde.case",
            "uk.ewancroft.clyde.note",
            "uk.ewancroft.clyde.suggestion",
            "social.colibri.beta.actor.profile",
        ];
        for collection in collections {
            assert!(full.contains(&format!("repo:{collection}")), "{collection}");
        }
        let mut checked = 0;
        for entry in walk(std::path::Path::new("src")) {
            let text = std::fs::read_to_string(&entry).unwrap();
            let production = text.split("#[cfg(test)]").next().unwrap_or_default();
            for nsid in literals(production) {
                if exemptions.contains(&nsid.as_str())
                    || collections.contains(&nsid.as_str())
                    || nsid.starts_with("uk.ewancroft.clyde.")
                    || !nsid.contains('.')
                {
                    continue;
                }
                // Only XRPC method NSIDs need an rpc: scope; record types and
                // collections written through applyWrites do not.
                let method = nsid.rsplit('.').next().unwrap_or_default();
                let is_method = method
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_lowercase())
                    && nsid.starts_with("social.colibri.beta.")
                    && !matches!(
                        nsid.as_str(),
                        "social.colibri.beta.message"
                            | "social.colibri.beta.reaction"
                            | "social.colibri.beta.channel.text"
                            | "social.colibri.beta.channel.voice"
                            | "social.colibri.beta.richtext.facet"
                    );
                if is_method {
                    assert!(
                        full.contains(&format!("rpc:{nsid}?aud=")),
                        "{nsid} in {} has no scope",
                        entry.display()
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked >= 15, "only {checked} methods checked");
    }

    fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
        out
    }

    fn literals(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for part in text.split('"').skip(1).step_by(2) {
            if part.contains('.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            {
                out.push(part.to_string());
            }
        }
        out
    }

    #[test]
    fn keygen_refuses_overwrite_and_metadata_has_every_field() {
        let dir = std::env::temp_dir().join(format!("clyde-oauth-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("key.json");
        let _ = std::fs::remove_file(&key);
        let kid = keygen(&key).unwrap();
        assert!(!kid.is_empty());
        assert!(keygen(&key).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut s = settings("post");
        s.key_file = key.clone();
        let meta = metadata(&s, crate::colibri::DEFAULT_APPVIEW_DID, false).unwrap();
        for field in [
            "client_id",
            "client_name",
            "application_type",
            "grant_types",
            "response_types",
            "redirect_uris",
            "scope",
            "token_endpoint_auth_method",
            "token_endpoint_auth_signing_alg",
            "dpop_bound_access_tokens",
            "jwks",
        ] {
            assert!(meta.get(field).is_some(), "missing {field}");
        }
        assert!(meta["jwks"]["keys"][0].get("d").is_none());
        assert_eq!(meta["jwks"]["keys"][0]["kid"], kid);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bad_combinations_fail() {
        let mut s = settings("");
        s.client_id = "http://bot.example.org/meta.json".into();
        assert!(s.validate().is_err());
        let mut s = settings("");
        s.redirect_uri = "https://other.example.org/callback.html".into();
        assert!(s.validate().is_err());
    }
}
