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
    Starboard,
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
            Module::Starboard => "starboard",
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
            "starboard" => Module::Starboard,
            other => bail!(
                "COLIBRI_BOT_OAUTH_MODULES: unknown module \"{other}\"; use core, post, roles, greetings, moderation, lockdown, suggestions, avatar or starboard"
            ),
        })
    }
}

/// The modules an operator listed, with implications resolved. `core` is
/// always present; `greetings`, `moderation`, `suggestions` and `starboard` imply `post`.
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
            || set.contains(&Module::Starboard)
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
        // Moderation already asks for it, for purge.
        if self.has(Module::Starboard) && !self.has(Module::Moderation) {
            scopes.push(rpc(&format!("{beta}.channel.listMessages")));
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

/// `clyde-` and eight hex digits, zero-padded.
fn kid_from(x: &str, y: &str) -> String {
    format!(
        "clyde-{:08x}",
        crc32fast::hash(format!("{x}{y}").as_bytes())
    )
}

/// Writes a new P-256 private JWK to `path`, mode `0600`, refusing to
/// overwrite. Returns the `kid`.
pub fn keygen(path: &Path) -> Result<String> {
    use std::io::Write;
    let secret = p256::SecretKey::random(&mut rand::rngs::OsRng);
    let key: jose_jwk::Key = jose_jwk::Key::from(&jose_jwk::crypto::Key::from(secret));
    // A kid from the public point, so it is stable and reveals nothing secret.
    let public = serde_json::to_value(&key)?;
    let kid = kid_from(
        public["x"].as_str().unwrap_or_default(),
        public["y"].as_str().unwrap_or_default(),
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

// ---- Granted scopes -------------------------------------------------------

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(n) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(n);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One parsed permission, so equivalent spellings compare equal.
#[derive(Debug, PartialEq, Eq)]
enum Permission {
    Atproto,
    Rpc {
        lxm: String,
        aud: String,
    },
    Repo {
        collection: String,
        actions: Option<BTreeSet<String>>,
    },
    Blob(String),
    Other(String),
}

fn parse_permission(token: &str) -> Permission {
    if token == "atproto" {
        return Permission::Atproto;
    }
    if let Some(rest) = token.strip_prefix("rpc:") {
        let (lxm, query) = rest.split_once('?').unwrap_or((rest, ""));
        let aud = query
            .split('&')
            .find_map(|p| p.strip_prefix("aud="))
            .unwrap_or_default();
        return Permission::Rpc {
            lxm: lxm.to_string(),
            aud: percent_decode(aud),
        };
    }
    if token == "rpc" || token.starts_with("rpc?") {
        let query = token.split_once('?').map(|(_, q)| q).unwrap_or_default();
        let mut lxm = String::new();
        let mut aud = String::new();
        for pair in query.split('&') {
            if let Some(v) = pair.strip_prefix("lxm=") {
                lxm = percent_decode(v);
            }
            if let Some(v) = pair.strip_prefix("aud=") {
                aud = percent_decode(v);
            }
        }
        return Permission::Rpc { lxm, aud };
    }
    if let Some(rest) = token.strip_prefix("repo:") {
        let (collection, query) = rest.split_once('?').unwrap_or((rest, ""));
        let actions: BTreeSet<String> = query
            .split('&')
            .filter_map(|p| p.strip_prefix("action="))
            .map(str::to_string)
            .collect();
        return Permission::Repo {
            collection: collection.to_string(),
            actions: if actions.is_empty() {
                None
            } else {
                Some(actions)
            },
        };
    }
    if let Some(rest) = token.strip_prefix("blob:") {
        return Permission::Blob(rest.to_string());
    }
    Permission::Other(token.to_string())
}

fn covers(granted: &Permission, required: &Permission) -> bool {
    match (granted, required) {
        (
            Permission::Repo {
                collection: g,
                actions: ga,
            },
            Permission::Repo {
                collection: r,
                actions: ra,
            },
        ) if g == r => match (ga, ra) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(ga), Some(ra)) => ra.is_subset(ga),
        },
        _ => granted == required,
    }
}

/// Checks a granted `scope` value against what the modules need. Missing
/// `scope`, or one without `atproto`, is refused; a listed module lacking a
/// scope is named.
pub fn check_granted(granted: Option<&str>, required: &[String]) -> Result<()> {
    let granted = granted.context("the token response carried no scope")?;
    let parsed: Vec<Permission> = granted.split_whitespace().map(parse_permission).collect();
    if !parsed.contains(&Permission::Atproto) {
        bail!("the granted scope does not include atproto: {granted}");
    }
    for need in required {
        let need_parsed = parse_permission(need);
        if !parsed.iter().any(|g| covers(g, &need_parsed)) {
            bail!("the granted scope is missing {need}; republish the metadata and run `clyde authorize` again");
        }
    }
    Ok(())
}

// ---- Session file ---------------------------------------------------------

/// What is stored beside the session, so a session for another account,
/// client or key is refused rather than used.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StoredSession {
    pub did: String,
    pub client_id: String,
    pub kid: String,
    pub session: atrium_oauth::store::session::Session,
}

/// A fatal session problem: the process must stop, not retry as an ordinary
/// space error. The rotated token is saved before this is raised.
#[derive(Debug)]
pub struct FatalSession(pub String);
impl std::fmt::Display for FatalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for FatalSession {}
pub fn is_fatal(error: &anyhow::Error) -> bool {
    error.downcast_ref::<FatalSession>().is_some()
}

/// Shared state between the session store, the HTTP wrapper and the
/// transport: the last token-endpoint result, and whether the session died.
#[derive(Debug, Default)]
pub struct SessionState {
    pub fatal: std::sync::Mutex<Option<String>>,
    pub last_token: std::sync::Mutex<Option<TokenOutcome>>,
    pub delete_armed: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone)]
pub struct TokenOutcome {
    pub status: u16,
    pub error: Option<String>,
}

impl SessionState {
    pub fn mark_fatal(&self, reason: String) {
        *self.fatal.lock().unwrap() = Some(reason);
    }
    pub fn fatal_reason(&self) -> Option<String> {
        self.fatal.lock().unwrap().clone()
    }
    /// Whether the last token call ended the session for good
    /// (`invalid_grant`), rather than a timeout or `5xx` worth backing off.
    pub fn last_was_invalid_grant(&self) -> bool {
        self.last_token
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|o| o.error.as_deref() == Some("invalid_grant"))
    }
}

/// Writes `stored` to `path` atomically, mode `0600` from creation: a new
/// temporary file, sync, rename over the old one, sync the directory. An
/// interrupted write leaves the old file.
pub fn write_session_file(path: &Path, stored: &StoredSession) -> Result<()> {
    use std::io::Write;
    let text = serde_json::to_string(stored)?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Ok(dir_file) = std::fs::File::open(dir) {
            let _ = dir_file.sync_all();
        }
    }
    Ok(())
}

pub fn read_session_file(path: &Path) -> Result<Option<StoredSession>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(serde_json::from_str(&text).with_context(|| {
            format!("{} is not a Clyde OAuth session file", path.display())
        })?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The public half of a DPoP key, for noticing another process rotated it.
pub fn dpop_fingerprint(session: &atrium_oauth::store::session::Session) -> String {
    let value = serde_json::to_value(&session.dpop_key).unwrap_or_default();
    format!(
        "{}.{}",
        value["x"].as_str().unwrap_or_default(),
        value["y"].as_str().unwrap_or_default()
    )
}

/// File-backed session store. `set` saves first, then checks the granted
/// scopes, then marks the session fatal: failing the save would throw away
/// the new single-use refresh token. Deletion only happens when armed
/// (logout, or replacing a session), so a stray `del` cannot sign the bot
/// out from under a running process.
#[derive(Clone)]
pub struct FileSessionStore {
    pub path: PathBuf,
    pub did: String,
    pub client_id: String,
    pub kid: String,
    pub required_scopes: Vec<String>,
    pub check_scopes: bool,
    pub state: std::sync::Arc<SessionState>,
}

impl FileSessionStore {
    fn stored(&self, session: atrium_oauth::store::session::Session) -> StoredSession {
        StoredSession {
            did: self.did.clone(),
            client_id: self.client_id.clone(),
            kid: self.kid.clone(),
            session,
        }
    }
    fn check_wrapper(&self, stored: &StoredSession) -> Result<()> {
        if stored.did != self.did || stored.client_id != self.client_id || stored.kid != self.kid {
            bail!(
                "the OAuth session file is for a different account, client or key; run `clyde authorize` again"
            );
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct StoreError(String);
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for StoreError {}

impl
    atrium_common::store::Store<
        atrium_api::types::string::Did,
        atrium_oauth::store::session::Session,
    > for FileSessionStore
{
    type Error = StoreError;
    async fn get(
        &self,
        key: &atrium_api::types::string::Did,
    ) -> std::result::Result<Option<atrium_oauth::store::session::Session>, StoreError> {
        let stored = read_session_file(&self.path).map_err(|e| StoreError(e.to_string()))?;
        match stored {
            None => Ok(None),
            Some(stored) => {
                self.check_wrapper(&stored)
                    .map_err(|e| StoreError(e.to_string()))?;
                if stored.session.token_set.sub.as_str() != key.as_str() {
                    return Err(StoreError(
                        "the OAuth session file is for a different account".into(),
                    ));
                }
                Ok(Some(stored.session))
            }
        }
    }
    async fn set(
        &self,
        _key: atrium_api::types::string::Did,
        value: atrium_oauth::store::session::Session,
    ) -> std::result::Result<(), StoreError> {
        write_session_file(&self.path, &self.stored(value.clone()))
            .map_err(|e| StoreError(e.to_string()))?;
        if self.check_scopes {
            if let Err(e) = check_granted(value.token_set.scope.as_deref(), &self.required_scopes) {
                self.state.mark_fatal(format!("{e:#}"));
            }
        }
        Ok(())
    }
    async fn del(
        &self,
        _key: &atrium_api::types::string::Did,
    ) -> std::result::Result<(), StoreError> {
        if !self
            .state
            .delete_armed
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(());
        }
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StoreError(e.to_string())),
        }
    }
    async fn clear(&self) -> std::result::Result<(), StoreError> {
        Ok(())
    }
}
impl atrium_oauth::store::session::SessionStore for FileSessionStore {}

/// An exclusive cross-process lock on `<session file>.lock`, taken around
/// each XRPC call, where Atrium refreshes. Never blocks a runtime thread:
/// `try_lock` in an async retry loop.
pub struct SessionLock {
    _file: std::fs::File,
}

pub async fn lock_session(session_file: &Path) -> Result<SessionLock> {
    let lock_path = session_file.with_extension("lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("could not open {}", lock_path.display()))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(SessionLock { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

// ---- HTTP wrapper and resolvers -------------------------------------------

/// The HTTP client under the OAuth session. Passes every header through
/// (`DPoP-Nonce`, `WWW-Authenticate` are load-bearing) and records the token
/// endpoint's result, so `invalid_grant` can be told from a timeout or
/// `5xx`, and a revocation answered `200` from a real failure.
#[derive(Clone)]
pub struct RecordingHttp {
    pub inner: reqwest::Client,
    pub state: std::sync::Arc<SessionState>,
    pub last_revoke_status: std::sync::Arc<std::sync::Mutex<Option<u16>>>,
}

impl atrium_xrpc::HttpClient for RecordingHttp {
    async fn send_http(
        &self,
        request: atrium_xrpc::http::Request<Vec<u8>>,
    ) -> std::result::Result<
        atrium_xrpc::http::Response<Vec<u8>>,
        Box<dyn std::error::Error + Send + Sync + 'static>,
    > {
        let path = request.uri().path().to_string();
        let response = self.inner.execute(request.try_into()?).await?;
        let status = response.status();
        let mut builder = atrium_xrpc::http::Response::builder().status(status);
        for (name, value) in response.headers() {
            builder = builder.header(name, value);
        }
        let body = response.bytes().await?.to_vec();
        if path.contains("/oauth/token") || path.ends_with("/token") {
            let error = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string));
            *self.state.last_token.lock().unwrap() = Some(TokenOutcome {
                status: status.as_u16(),
                error,
            });
        }
        if path.contains("revoke") {
            *self.last_revoke_status.lock().unwrap() = Some(status.as_u16());
        }
        Ok(builder.body(body)?)
    }
}

/// DID resolution with Clyde's rules (size cap, no redirects, https PDS for
/// did:web, document id checked), for the OAuth client's refresh path.
#[derive(Clone)]
pub struct ClydeDidResolver {
    pub http: reqwest::Client,
    pub plc_url: String,
}

impl atrium_common::resolver::Resolver for ClydeDidResolver {
    type Input = atrium_api::types::string::Did;
    type Output = atrium_api::did_doc::DidDocument;
    type Error = atrium_identity::Error;
    async fn resolve(&self, did: &Self::Input) -> std::result::Result<Self::Output, Self::Error> {
        crate::atp::did_document(&self.http, did.as_str(), &self.plc_url)
            .await
            .map_err(|e| atrium_identity::Error::DidDocument(format!("{e:#}")))
    }
}

/// Handles are resolved by Clyde before `authorize`, and the DID is passed
/// in, so this is never used.
pub struct NoHandleResolver;

impl atrium_common::resolver::Resolver for NoHandleResolver {
    type Input = atrium_api::types::string::Handle;
    type Output = atrium_api::types::string::Did;
    type Error = atrium_identity::Error;
    async fn resolve(
        &self,
        _handle: &Self::Input,
    ) -> std::result::Result<Self::Output, Self::Error> {
        Err(atrium_identity::Error::NotFound)
    }
}

pub type OAuthClient<S> = atrium_oauth::OAuthClient<
    atrium_oauth::store::state::MemoryStateStore,
    S,
    ClydeDidResolver,
    NoHandleResolver,
    RecordingHttp,
>;

/// Builds the confidential OAuth client over `session_store`.
pub fn build_client<S>(
    settings: &OAuthSettings,
    http: reqwest::Client,
    plc_url: &str,
    appview_did: &str,
    invite: bool,
    session_store: S,
    state: std::sync::Arc<SessionState>,
) -> Result<OAuthClient<S>>
where
    S: atrium_oauth::store::session::SessionStore + Send + Sync + 'static,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    settings.validate()?;
    let key = load_key(&settings.key_file)?;
    let scopes: Vec<atrium_oauth::Scope> = settings
        .modules
        .scopes(appview_did, invite)
        .into_iter()
        .map(|s| {
            if s == "atproto" {
                atrium_oauth::Scope::Known(atrium_oauth::KnownScope::Atproto)
            } else {
                atrium_oauth::Scope::Unknown(s)
            }
        })
        .collect();
    let client = atrium_oauth::OAuthClient::new(atrium_oauth::OAuthClientConfig {
        client_metadata: atrium_oauth::AtprotoClientMetadata {
            client_id: settings.client_id.clone(),
            client_uri: None,
            redirect_uris: vec![settings.redirect_uri.clone()],
            token_endpoint_auth_method: atrium_oauth::AuthMethod::PrivateKeyJwt,
            grant_types: vec![
                atrium_oauth::GrantType::AuthorizationCode,
                atrium_oauth::GrantType::RefreshToken,
            ],
            scopes,
            jwks_uri: None,
            token_endpoint_auth_signing_alg: Some("ES256".to_string()),
        },
        keys: Some(vec![key]),
        state_store: atrium_oauth::store::state::MemoryStateStore::default(),
        session_store,
        resolver: atrium_oauth::OAuthResolverConfig {
            did_resolver: ClydeDidResolver {
                http: http.clone(),
                plc_url: plc_url.to_string(),
            },
            handle_resolver: NoHandleResolver,
            authorization_server_metadata: Default::default(),
            protected_resource_metadata: Default::default(),
        },
        http_client: RecordingHttp {
            inner: http,
            state,
            last_revoke_status: Default::default(),
        },
    })
    .map_err(|e| anyhow::anyhow!("could not build the OAuth client: {e}"))?;
    Ok(client)
}

// ---- Authorize and sign-out -----------------------------------------------

/// Resolves the bot identifier to a DID, checking the DID document names the
/// handle in `alsoKnownAs`. A DID is still accepted.
pub async fn resolve_bot_did(
    http: &reqwest::Client,
    identifier: &str,
    plc_url: &str,
    bsky_api: &str,
) -> Result<String> {
    let did = if identifier.starts_with("did:") {
        identifier.to_string()
    } else {
        crate::bluesky::resolve_handle(http, bsky_api, identifier).await?
    };
    let document = crate::atp::did_document(http, &did, plc_url).await?;
    if !identifier.starts_with("did:") {
        let named = document
            .also_known_as
            .unwrap_or_default()
            .iter()
            .any(|aka| aka == &format!("at://{identifier}"));
        if !named {
            bail!("the DID document for {did} does not name the handle {identifier}");
        }
    }
    Ok(did)
}

fn scope_values(
    settings: &OAuthSettings,
    appview_did: &str,
    invite: bool,
) -> Vec<atrium_oauth::Scope> {
    settings
        .modules
        .scopes(appview_did, invite)
        .into_iter()
        .map(|s| {
            if s == "atproto" {
                atrium_oauth::Scope::Known(atrium_oauth::KnownScope::Atproto)
            } else {
                atrium_oauth::Scope::Unknown(s)
            }
        })
        .collect()
}

/// A begun authorization: the URL to approve, and everything needed to
/// finish it in the same process (the state store is in memory).
pub struct PendingAuthorize {
    pub url: String,
    pub did: String,
    client: OAuthClient<atrium_oauth::store::session::MemorySessionStore>,
    memory: atrium_oauth::store::session::MemorySessionStore,
    settings: OAuthSettings,
    http: reqwest::Client,
    plc_url: String,
    appview_did: String,
    invite: bool,
}

pub async fn begin_authorize(
    settings: &OAuthSettings,
    http: &reqwest::Client,
    identifier: &str,
    plc_url: &str,
    bsky_api: &str,
    appview_did: &str,
    invite: bool,
) -> Result<PendingAuthorize> {
    let did = resolve_bot_did(http, identifier, plc_url, bsky_api).await?;
    let memory = atrium_oauth::store::session::MemorySessionStore::default();
    let state = std::sync::Arc::new(SessionState::default());
    let client = build_client(
        settings,
        http.clone(),
        plc_url,
        appview_did,
        invite,
        memory.clone(),
        state,
    )?;
    let url = client
        .authorize(
            &did,
            atrium_oauth::AuthorizeOptions {
                redirect_uri: Some(settings.redirect_uri.clone()),
                scopes: scope_values(settings, appview_did, invite),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| anyhow::anyhow!("could not start authorization: {e}"))?;
    Ok(PendingAuthorize {
        url,
        did,
        client,
        memory,
        settings: settings.clone(),
        http: http.clone(),
        plc_url: plc_url.to_string(),
        appview_did: appview_did.to_string(),
        invite,
    })
}

fn query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next()?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| percent_decode(&v.replace('+', " ")))
    })
}

impl PendingAuthorize {
    /// Finishes with the pasted redirect URL. `sub` and the granted scopes
    /// are checked before the session file is written, so a wrong account
    /// or a partial grant leaves the existing session as it was. Once the
    /// new session is saved, the one it replaced is revoked.
    pub async fn finish(self, redirect_url: &str) -> Result<Vec<String>> {
        use atrium_common::store::Store;
        let code = query_param(redirect_url, "code")
            .context("the pasted URL has no code; paste the whole redirect URL")?;
        let state = query_param(redirect_url, "state");
        let iss = query_param(redirect_url, "iss");
        let (_session, _) = self
            .client
            .callback(
                atrium_oauth::CallbackParams { code, state, iss },
                atrium_oauth::CallbackOptions {
                    redirect_uri: Some(self.settings.redirect_uri.clone()),
                },
            )
            .await
            .map_err(|e| anyhow::anyhow!("authorization failed: {e}"))?;
        let did = atrium_api::types::string::Did::new(self.did.clone())
            .map_err(|e| anyhow::anyhow!("invalid DID: {e}"))?;
        let stored = self
            .memory
            .get(&did)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .context("authorization stored no session")?;
        let required = self.settings.modules.scopes(&self.appview_did, self.invite);
        let checked = (|| -> Result<()> {
            if stored.token_set.sub.as_str() != self.did {
                bail!(
                    "the grant is for {}, not {}; nothing was saved",
                    stored.token_set.sub.as_str(),
                    self.did
                );
            }
            check_granted(stored.token_set.scope.as_deref(), &required)
        })();
        if let Err(e) = checked {
            // Sign the new session out; the old file was never touched.
            let _ = revoke_stored(
                &self.settings,
                &self.http,
                &self.plc_url,
                &self.appview_did,
                self.invite,
                StoredSession {
                    did: self.did.clone(),
                    client_id: self.settings.client_id.clone(),
                    kid: key_id(&load_key(&self.settings.key_file)?),
                    session: stored,
                },
            )
            .await;
            return Err(e);
        }
        let kid = key_id(&load_key(&self.settings.key_file)?);
        let _lock = lock_session(&self.settings.session_file).await?;
        let old = read_session_file(&self.settings.session_file)?;
        write_session_file(
            &self.settings.session_file,
            &StoredSession {
                did: self.did.clone(),
                client_id: self.settings.client_id.clone(),
                kid: kid.clone(),
                session: stored,
            },
        )?;
        let mut notes = vec![format!("authorized as {}", self.did)];
        if let Some(old) = old {
            if old.kid != kid {
                notes.push(
                    "the replaced session used a different key, so it could not be revoked here; remove it from the PDS account page".into(),
                );
            } else if let Err(e) = revoke_stored(
                &self.settings,
                &self.http,
                &self.plc_url,
                &self.appview_did,
                self.invite,
                old,
            )
            .await
            {
                notes.push(format!(
                    "the replaced session could not be revoked ({e:#}); remove it from the PDS account page"
                ));
            } else {
                notes.push("the replaced session was revoked".into());
            }
        }
        Ok(notes)
    }
}

/// Revokes one stored session through its own memory store, after one
/// authenticated call so the access token is current. A revocation answered
/// `200` counts as success; the reference PDS does that.
pub async fn revoke_stored(
    settings: &OAuthSettings,
    http: &reqwest::Client,
    plc_url: &str,
    appview_did: &str,
    invite: bool,
    stored: StoredSession,
) -> Result<()> {
    use atrium_common::store::Store;
    use atrium_xrpc::{XrpcClient, XrpcRequest};
    let memory = atrium_oauth::store::session::MemorySessionStore::default();
    let did = atrium_api::types::string::Did::new(stored.did.clone())
        .map_err(|e| anyhow::anyhow!("invalid DID: {e}"))?;
    memory
        .set(did.clone(), stored.session)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let state = std::sync::Arc::new(SessionState::default());
    let client = build_client(
        settings,
        http.clone(),
        plc_url,
        appview_did,
        invite,
        memory,
        state,
    )?;
    if let Ok(session) = client.restore(&did).await {
        let request = XrpcRequest {
            method: atrium_xrpc::http::Method::GET,
            nsid: "com.atproto.server.getSession".to_string(),
            parameters: Some(serde_json::json!({})),
            input: None::<atrium_xrpc::types::InputDataOrBytes<serde_json::Value>>,
            encoding: None,
        };
        let _ = session
            .send_xrpc::<serde_json::Value, serde_json::Value, serde_json::Value, serde_json::Value>(
                &request,
            )
            .await;
    }
    match client.revoke(&did).await {
        Ok(()) => Ok(()),
        Err(e) if e.to_string().contains("http status: 200") => Ok(()),
        Err(e) => bail!("revocation failed: {e}"),
    }
}

/// `clyde logout`: revoke, then delete the session file whatever happens.
pub async fn logout(
    settings: &OAuthSettings,
    http: &reqwest::Client,
    plc_url: &str,
    appview_did: &str,
    invite: bool,
) -> Result<Vec<String>> {
    let _lock = lock_session(&settings.session_file).await?;
    let Some(stored) = read_session_file(&settings.session_file)? else {
        return Ok(vec!["no OAuth session file; nothing to sign out".into()]);
    };
    let result = revoke_stored(settings, http, plc_url, appview_did, invite, stored).await;
    let _ = std::fs::remove_file(&settings.session_file);
    Ok(match result {
        Ok(()) => vec!["signed out; the session was revoked and the file deleted".into()],
        Err(e) => vec![format!(
            "the session file was deleted, but revocation failed ({e:#}); remove the app from the PDS account page"
        )],
    })
}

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
    fn starboard_alone_reads_messages_without_moderating() {
        let scopes = |modules| settings(modules).modules.scopes("did:web:x#y", false);
        let count = |modules, needle: &str| {
            scopes(modules)
                .iter()
                .filter(|s| s.contains(needle))
                .count()
        };
        assert!(settings("starboard").modules.has(Module::Post));
        assert_eq!(count("starboard", "channel.listMessages"), 1);
        assert_eq!(count("starboard,moderation", "channel.listMessages"), 1);
        assert_eq!(count("post", "channel.listMessages"), 0);
        assert_eq!(count("starboard", "community.ban"), 0);
        assert_eq!(count("starboard", "community.kick"), 0);
    }

    #[test]
    fn every_call_and_collection_is_in_the_table() {
        // Source scan: every literal NSID in production code must be covered
        // by the full module set, or be a named exemption.
        let full =
            settings("post,roles,greetings,moderation,lockdown,suggestions,avatar,starboard")
                .modules
                .scopes(crate::colibri::DEFAULT_APPVIEW_DID, true)
                .join(" ");
        let exemptions = [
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
    fn a_key_id_is_always_eight_digits() {
        // About one hash in sixteen starts with a zero.
        for n in 0..256 {
            assert_eq!(kid_from(&n.to_string(), "y").len(), "clyde-".len() + 8);
        }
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
    fn fake_session(scope: Option<&str>) -> atrium_oauth::store::session::Session {
        serde_json::from_value(json!({
            "dpop_key": {"kty":"EC","crv":"P-256","x":"NIRNgPVAwnVNzN5g2Ik2IMghWcjnBOGo9B-lKXSSXFs","y":"iWF-Of43XoSTZxcadO9KWdPTjiCoviSztYw7aMtZZMc","d":"9MuCYfKK4hf95p_VRj6cxKJwORTgvEU3vynfmSgFH2M"},
            "token_set": {"iss":"https://iss.example.com","sub":"did:plc:bot","aud":"https://pds.example.com",
                          "scope": scope, "refresh_token":"r","access_token":"a","token_type":"DPoP",
                          "expires_at":"2030-01-01T00:00:00.000Z"}
        })).unwrap()
    }

    #[test]
    fn granted_scopes_compare_parsed_not_spelled() {
        let required = settings("post")
            .modules
            .scopes("did:web:api.colibri.social#colibri_appview", false);
        let granted = required.join(" ").replace("rpc:social.colibri.beta.polyfill.applyWrites?aud=did:web:api.colibri.social%23colibri_appview",
            "rpc?lxm=social.colibri.beta.polyfill.applyWrites&aud=did:web:api.colibri.social%23colibri_appview");
        assert!(check_granted(Some(&granted), &required).is_ok());
        assert!(check_granted(None, &required).is_err());
        assert!(check_granted(Some("rpc:x?aud=y"), &required).is_err());
        let partial = required[..required.len() - 1].join(" ");
        assert!(check_granted(Some(&partial), &required).is_err());
        // A bare repo scope covers create/update; the reverse does not.
        assert!(check_granted(
            Some("atproto repo:uk.ewancroft.clyde.case"),
            &["repo:uk.ewancroft.clyde.case?action=create&action=update".into()]
        )
        .is_ok());
        assert!(check_granted(
            Some("atproto repo:uk.ewancroft.clyde.case?action=create"),
            &["repo:uk.ewancroft.clyde.case".into()]
        )
        .is_err());
    }

    #[tokio::test]
    async fn session_file_is_0600_saved_before_scope_check_and_delete_is_armed() {
        use atrium_common::store::Store;
        let dir = std::env::temp_dir().join(format!("clyde-oauth-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        let state = std::sync::Arc::new(SessionState::default());
        let store = FileSessionStore {
            path: path.clone(),
            did: "did:plc:bot".into(),
            client_id: "https://bot.example.org/meta.json".into(),
            kid: "k1".into(),
            required_scopes: vec!["atproto".into(), "rpc:x?aud=y".into()],
            check_scopes: true,
            state: state.clone(),
        };
        let did = atrium_api::types::string::Did::new("did:plc:bot".into()).unwrap();
        // Reduced scope: saved first, then fatal marked.
        store
            .set(did.clone(), fake_session(Some("atproto")))
            .await
            .unwrap();
        assert!(path.exists());
        assert!(state.fatal_reason().is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(store.get(&did).await.unwrap().is_some());
        // Unarmed delete does nothing; armed delete removes.
        store.del(&did).await.unwrap();
        assert!(path.exists());
        state
            .delete_armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        store.del(&did).await.unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn lock_serialises_tasks_on_one_thread() {
        let dir = std::env::temp_dir().join(format!("clyde-oauth-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        let first = lock_session(&path).await.unwrap();
        let second_path = path.clone();
        let waiter = tokio::spawn(async move {
            let _lock = lock_session(&second_path).await.unwrap();
            42
        });
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        assert!(!waiter.is_finished());
        drop(first);
        assert_eq!(waiter.await.unwrap(), 42);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn http_wrapper_passes_headers_and_records_token_result() {
        use atrium_xrpc::HttpClient;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"error":"invalid_grant"}"#;
            let response = format!("HTTP/1.1 400 Bad Request\r\ndpop-nonce: nonce-1\r\nwww-authenticate: DPoP error=\"invalid_token\"\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let state = std::sync::Arc::new(SessionState::default());
        let http = RecordingHttp {
            inner: reqwest::Client::new(),
            state: state.clone(),
            last_revoke_status: Default::default(),
        };
        let request = atrium_xrpc::http::Request::builder()
            .method("POST")
            .uri(format!("{base}/oauth/token"))
            .body(Vec::new())
            .unwrap();
        let response = http.send_http(request).await.unwrap();
        assert_eq!(response.headers()["dpop-nonce"], "nonce-1");
        assert!(response.headers().contains_key("www-authenticate"));
        assert!(state.last_was_invalid_grant());
    }
    /// A fake PDS + authorization server + PLC directory on one port.
    async fn fake_as(
        sub: &'static str,
        scope: String,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (b, log) = (base.clone(), seen.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (b, log, scope) = (b.clone(), log.clone(), scope.clone());
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end = loop {
                        let n = stream.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break buf.len();
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let path = head
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .split('?')
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    let length: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse().ok())
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + 4 + length {
                        let n = stream.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body_text = String::from_utf8_lossy(&buf[header_end + 4..]).to_string();
                    log.lock().unwrap().push(format!(
                        "{path} dpop={} assertion={} body={body_text}",
                        head.to_ascii_lowercase().contains("dpop:"),
                        body_text.contains("client_assertion")
                    ));
                    let par_count = log
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.starts_with("/oauth/par"))
                        .count();
                    let (status, extra, body) = match path.as_str() {
                        "/did:plc:bot" => ("200 OK", "", json!({"id":"did:plc:bot","alsoKnownAs":["at://bot.test"],
                            "service":[{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":b}]}).to_string()),
                        "/.well-known/oauth-protected-resource" => ("200 OK", "", json!({"resource":b,
                            "authorization_servers":[b],"scopes_supported":["atproto"]}).to_string()),
                        "/.well-known/oauth-authorization-server" => ("200 OK", "", json!({"issuer":b,
                            "authorization_endpoint":format!("{b}/oauth/authorize"),
                            "token_endpoint":format!("{b}/oauth/token"),
                            "pushed_authorization_request_endpoint":format!("{b}/oauth/par"),
                            "revocation_endpoint":format!("{b}/oauth/revoke"),
                            "scopes_supported":["atproto"],"response_types_supported":["code"],
                            "token_endpoint_auth_methods_supported":["private_key_jwt"],
                            "dpop_signing_alg_values_supported":["ES256"],
                            "authorization_response_iss_parameter_supported":true}).to_string()),
                        "/oauth/par" if par_count == 1 => ("400 Bad Request", "dpop-nonce: nonce-1\r\n",
                            json!({"error":"use_dpop_nonce"}).to_string()),
                        "/oauth/par" => ("201 Created", "", json!({"request_uri":"urn:ietf:params:oauth:request_uri:abc","expires_in":60}).to_string()),
                        "/oauth/token" => ("200 OK", "", json!({"access_token":"access-1","refresh_token":"refresh-1",
                            "token_type":"DPoP","scope":scope,"sub":sub,"expires_in":3600}).to_string()),
                        "/oauth/revoke" => ("200 OK", "", String::new()),
                        "/xrpc/com.atproto.identity.resolveHandle" => ("200 OK", "", json!({"did":"did:plc:bot"}).to_string()),
                        "/xrpc/com.atproto.server.getSession" => ("200 OK", "", json!({"did":"did:plc:bot","handle":"bot.test"}).to_string()),
                        _ => ("404 Not Found", "", json!({"error":"NotFound"}).to_string()),
                    };
                    let response = format!("HTTP/1.1 {status}\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        (base, seen)
    }

    #[tokio::test]
    async fn authorize_par_nonce_wrong_sub_and_logout_200() {
        let dir = std::env::temp_dir().join(format!("clyde-oauth-as-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = settings("post");
        s.key_file = dir.join("key.json");
        s.session_file = dir.join("session.json");
        let _ = std::fs::remove_file(&s.key_file);
        keygen(&s.key_file).unwrap();
        let scope = s
            .modules
            .scopes(crate::colibri::DEFAULT_APPVIEW_DID, false)
            .join(" ");
        let http = reqwest::Client::new();

        // Wrong sub: fails, and an existing session file is left identical.
        std::fs::write(&s.session_file, "old-session").unwrap();
        let (base, seen) = fake_as("did:plc:other", scope.clone()).await;
        let pending = begin_authorize(
            &s,
            &http,
            "bot.test",
            &base,
            &base,
            crate::colibri::DEFAULT_APPVIEW_DID,
            false,
        )
        .await
        .unwrap();
        assert_eq!(pending.did, "did:plc:bot");
        // The state went in the PAR body; recover it from the fake's log.
        let par_body = seen
            .lock()
            .unwrap()
            .iter()
            .rfind(|r| r.starts_with("/oauth/par"))
            .cloned()
            .unwrap_or_default();
        let state = par_body
            .split("state=")
            .nth(1)
            .unwrap_or_default()
            .split('&')
            .next()
            .unwrap_or_default()
            .to_string();
        assert!(!state.is_empty(), "{par_body}");
        assert!(par_body.contains("dpop=true") && par_body.contains("assertion=true"));
        let redirect = format!(
            "https://bot.example.org/clyde/callback.html?code=abc&state={state}&iss={base}"
        );
        let result = pending.finish(&redirect).await;
        assert!(result.is_err(), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(&s.session_file).unwrap(),
            "old-session"
        );

        // Right sub: session saved, then logout revokes (200) and deletes.
        std::fs::remove_file(&s.session_file).unwrap();
        let (base, seen) = fake_as("did:plc:bot", scope).await;
        let pending = begin_authorize(
            &s,
            &http,
            "bot.test",
            &base,
            &base,
            crate::colibri::DEFAULT_APPVIEW_DID,
            false,
        )
        .await
        .unwrap();
        let par_body = seen
            .lock()
            .unwrap()
            .iter()
            .rfind(|r| r.starts_with("/oauth/par"))
            .cloned()
            .unwrap_or_default();
        let state = par_body
            .split("state=")
            .nth(1)
            .unwrap_or_default()
            .split('&')
            .next()
            .unwrap_or_default()
            .to_string();
        let redirect = format!(
            "https://bot.example.org/clyde/callback.html?code=abc&state={state}&iss={base}"
        );
        let notes = pending.finish(&redirect).await.unwrap();
        assert!(notes[0].contains("authorized as did:plc:bot"));
        assert!(s.session_file.exists());
        let notes = logout(&s, &http, &base, crate::colibri::DEFAULT_APPVIEW_DID, false)
            .await
            .unwrap();
        assert!(notes[0].contains("revoked"), "{notes:?}");
        assert!(!s.session_file.exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
