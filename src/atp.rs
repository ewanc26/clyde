//! Standard AT Protocol transport, built on Atrium's agent. Nothing in this
//! module knows about Colibri: it signs in to a PDS, sends XRPC requests with
//! the session's bearer token (refreshing it when it expires), and returns JSON.
//! Colibri-specific calls live in `colibri.rs` and only use this handle.

use anyhow::{anyhow, bail, Context, Result};
use atrium_api::agent::atp_agent::{store::MemorySessionStore, AtpSession, CredentialSession};
use atrium_api::agent::CloneWithProxy;
use atrium_api::did_doc::DidDocument;
use atrium_api::types::string::Did;
use atrium_common::resolver::Resolver;
use atrium_identity::did::{CommonDidResolver, CommonDidResolverConfig};
use atrium_xrpc::error::XrpcErrorKind;
use atrium_xrpc::http::{Method, Request, Response};
use atrium_xrpc::types::{InputDataOrBytes, OutputDataOrBytes};
use atrium_xrpc::{Error as XrpcError, HttpClient, XrpcClient, XrpcRequest};
use atrium_xrpc_client::reqwest::{ReqwestClient, ReqwestClientBuilder};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The gap before a second attempt to sign in again. It never shrinks until a
/// sign-in succeeds, and grows according to why the last one failed.
const FIRST_WAIT: Duration = Duration::from_secs(60);
/// The longest wait while the server is broken: short, so the bot is soon back,
/// yet within a PDS's daily allowance of `createSession` calls.
const LONGEST_BROKEN_WAIT: Duration = Duration::from_secs(5 * 60);
/// The longest wait while the server refuses, as it does a revoked password.
const LONGEST_REFUSED_WAIT: Duration = Duration::from_secs(60 * 60);

/// Why an attempt to sign in again failed.
#[derive(Clone, Copy)]
enum Cause {
    /// Never reached, so the server cannot have counted the attempt.
    Unreachable,
    /// A server error, an unreadable reply or none in time.
    Broken,
    /// The server turned the request down (4xx).
    Refused,
}

impl Cause {
    fn of<E: std::fmt::Debug>(error: &XrpcError<E>) -> Self {
        match error {
            XrpcError::HttpClient(_) if timed_out_after_connecting(error) => Self::Broken,
            XrpcError::HttpClient(_) => Self::Unreachable,
            XrpcError::XrpcResponse(r) if r.status.is_client_error() => Self::Refused,
            _ => Self::Broken,
        }
    }
}

struct Failure {
    reason: String,
    cause: Cause,
}

/// The state of signing in again after a lost session.
struct SignInAgain {
    last_attempt: Option<Instant>,
    wait: Duration,
    /// The last failure, to report alongside the failed request.
    failure: Option<Failure>,
}

impl SignInAgain {
    fn new() -> Self {
        Self {
            last_attempt: None,
            wait: FIRST_WAIT,
            failure: None,
        }
    }

    fn is_due(&self) -> bool {
        self.last_attempt.is_none_or(|at| at.elapsed() >= self.wait)
    }

    fn record(&mut self, failure: Option<Failure>) {
        self.wait = match &failure {
            Some(new) if self.failure.is_some() => {
                let longest = match new.cause {
                    Cause::Unreachable => self.wait,
                    Cause::Broken => LONGEST_BROKEN_WAIT,
                    Cause::Refused => LONGEST_REFUSED_WAIT,
                };
                (self.wait * 2).min(longest).max(self.wait)
            }
            _ => FIRST_WAIT,
        };
        self.failure = failure;
        self.last_attempt = Some(Instant::now());
    }
}

type Xrpc = CredentialSession<MemorySessionStore, Pinned>;

/// The HTTP client under a session. Atrium moves a session to whatever endpoint
/// the account's DID document names; this keeps every request, and so the
/// password and tokens, on the configured PDS.
struct Pinned {
    inner: ReqwestClient,
    pds: String,
}

impl HttpClient for Pinned {
    async fn send_http(
        &self,
        mut request: Request<Vec<u8>>,
    ) -> std::result::Result<Response<Vec<u8>>, Box<dyn std::error::Error + Send + Sync + 'static>>
    {
        let uri = request.uri().to_string();
        if let Some(at) = uri.rfind("/xrpc/") {
            *request.uri_mut() = format!("{}{}", self.pds, &uri[at..]).parse()?;
        }
        // Atrium refreshes through the client that made the failed call, so a
        // proxied call would otherwise send the refresh token with this header.
        if request.uri().path().ends_with(REFRESH_PATH) {
            request.headers_mut().remove("atproto-proxy");
        }
        let mut response = self.inner.send_http(request).await?;
        // With this header Atrium discards the body, and so the error code that
        // says whether the token has expired.
        response.headers_mut().remove("www-authenticate");
        Ok(response)
    }
}

impl XrpcClient for Pinned {
    fn base_uri(&self) -> String {
        self.pds.clone()
    }
}

const REFRESH_PATH: &str = "/xrpc/com.atproto.server.refreshSession";

/// The typed error for every call. It can never be built, so an error body always
/// comes back untyped, which is the form Atrium checks for `ExpiredToken`.
#[derive(Debug, serde::Deserialize)]
enum NoTypedError {}

impl std::fmt::Display for NoTypedError {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {}
    }
}

/// A signed-in PDS session. Clones share the same Atrium session and token store.
#[derive(Clone)]
pub struct PdsSession {
    transport: Transport,
    did: String,
    pds: String,
    /// Serialises requests, so two callers never refresh the session at once.
    gate: Arc<tokio::sync::Mutex<SignInAgain>>,
}

#[derive(Clone)]
enum Transport {
    Password {
        xrpc: Arc<Xrpc>,
        /// Kept to sign in again if the session is lost.
        credentials: Arc<(String, String)>,
    },
    OAuth(Arc<OAuthTransport>),
}

struct OAuthTransport {
    session: atrium_oauth::OAuthSession<
        crate::oauth::RecordingHttp,
        crate::oauth::ClydeDidResolver,
        crate::oauth::NoHandleResolver,
        crate::oauth::FileSessionStore,
    >,
    settings: crate::oauth::OAuthSettings,
    state: Arc<crate::oauth::SessionState>,
    fingerprint: String,
}

impl std::fmt::Debug for PdsSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PdsSession")
            .field("did", &self.did)
            .finish_non_exhaustive()
    }
}

impl PdsSession {
    /// Signs in to `pds` with a handle or DID and an app password.
    pub async fn sign_in(
        http: reqwest::Client,
        pds: &str,
        identifier: &str,
        password: &str,
    ) -> Result<(Self, AtpSession)> {
        let pds = pds.trim_end_matches('/');
        let xrpc = Pinned {
            inner: ReqwestClientBuilder::new(pds).client(http).build(),
            pds: pds.to_string(),
        };
        let agent = CredentialSession::new(xrpc, MemorySessionStore::default());
        let output = agent
            .login(identifier, password)
            .await
            .map_err(|e| failed("Sign-in", &e))?;
        let did = output.did.to_string();
        Ok((
            Self {
                transport: Transport::Password {
                    xrpc: Arc::new(agent),
                    credentials: Arc::new((identifier.to_string(), password.to_string())),
                },
                did,
                pds: pds.to_string(),
                gate: Arc::new(tokio::sync::Mutex::new(SignInAgain::new())),
            },
            output,
        ))
    }

    /// Restores the OAuth session from its file. Never falls back to a
    /// password: a missing or dead session says to run `clyde authorize`.
    pub async fn sign_in_oauth(
        http: reqwest::Client,
        did: &str,
        settings: &crate::oauth::OAuthSettings,
        plc_url: &str,
        appview_did: &str,
        invite: bool,
    ) -> Result<Self> {
        let _lock = crate::oauth::lock_session(&settings.session_file).await?;
        let stored =
            crate::oauth::read_session_file(&settings.session_file)?.with_context(|| {
                format!(
                    "no OAuth session at {}; run `clyde authorize`",
                    settings.session_file.display()
                )
            })?;
        let kid = crate::oauth::key_id(&crate::oauth::load_key(&settings.key_file)?);
        if stored.did != did || stored.client_id != settings.client_id || stored.kid != kid {
            bail!("the OAuth session file is for a different account, client or key; run `clyde authorize` again");
        }
        let required = settings.modules.scopes(appview_did, invite);
        crate::oauth::check_granted(stored.session.token_set.scope.as_deref(), &required)?;
        let pds = stored
            .session
            .token_set
            .aud
            .trim_end_matches('/')
            .to_string();
        let fingerprint = crate::oauth::dpop_fingerprint(&stored.session);
        let state = Arc::new(crate::oauth::SessionState::default());
        let store = crate::oauth::FileSessionStore {
            path: settings.session_file.clone(),
            did: did.to_string(),
            client_id: settings.client_id.clone(),
            kid,
            required_scopes: required,
            check_scopes: true,
            state: state.clone(),
        };
        let client = crate::oauth::build_client(
            settings,
            http,
            plc_url,
            appview_did,
            invite,
            store,
            state.clone(),
        )?;
        let did_parsed =
            Did::new(did.to_string()).map_err(|e| anyhow!("Invalid DID {did}: {e}"))?;
        let session = client.restore(&did_parsed).await.map_err(|e| {
            anyhow!("could not restore the OAuth session ({e}); run `clyde authorize`")
        })?;
        Ok(Self {
            transport: Transport::OAuth(Arc::new(OAuthTransport {
                session,
                settings: settings.clone(),
                state,
                fingerprint,
            })),
            did: did.to_string(),
            pds,
            gate: Arc::new(tokio::sync::Mutex::new(SignInAgain::new())),
        })
    }

    pub fn did(&self) -> &str {
        &self.did
    }

    pub fn pds(&self) -> &str {
        &self.pds
    }

    pub async fn query(&self, nsid: &str, params: &Value, proxy: Option<&str>) -> Result<Value> {
        let request = XrpcRequest {
            method: Method::GET,
            nsid: nsid.to_string(),
            parameters: Some(params.clone()),
            input: None::<InputDataOrBytes<Value>>,
            encoding: None,
        };
        self.send(nsid, &request, proxy).await
    }

    pub async fn procedure(&self, nsid: &str, body: &Value, proxy: Option<&str>) -> Result<Value> {
        let request = XrpcRequest {
            method: Method::POST,
            nsid: nsid.to_string(),
            parameters: None::<Value>,
            input: Some(InputDataOrBytes::Data(body.clone())),
            encoding: Some("application/json".to_string()),
        };
        self.send(nsid, &request, proxy).await
    }

    pub async fn upload_blob(&self, bytes: Vec<u8>, mime: &str) -> Result<Value> {
        let nsid = "com.atproto.repo.uploadBlob";
        let request = XrpcRequest {
            method: Method::POST,
            nsid: nsid.to_string(),
            parameters: None::<Value>,
            input: Some(InputDataOrBytes::Bytes(bytes)),
            encoding: Some(mime.to_string()),
        };
        self.send(nsid, &request, None).await
    }

    async fn sign_in_again(&self, state: &mut SignInAgain) -> bool {
        if !state.is_due() {
            return false;
        }
        let Transport::Password { xrpc, credentials } = &self.transport else {
            return false;
        };
        let (identifier, password) = &**credentials;
        let failure = xrpc
            .login(identifier, password)
            .await
            .err()
            .map(|e| Failure {
                cause: Cause::of(&e),
                reason: describe(&e, true),
            });
        let signed_in = failure.is_none();
        state.record(failure);
        signed_in
    }

    async fn password_session_gone(&self) -> bool {
        match &self.transport {
            Transport::Password { xrpc, .. } => xrpc.get_session().await.is_none(),
            Transport::OAuth(_) => false,
        }
    }

    async fn dispatch(
        &self,
        request: &XrpcRequest<Value, Value>,
        proxy: Option<&str>,
    ) -> Result<std::result::Result<OutputDataOrBytes<Value>, XrpcError<NoTypedError>>> {
        Ok(match (&self.transport, proxy) {
            (Transport::Password { xrpc, .. }, Some(proxy)) => {
                let (did, service) = split_proxy(proxy)?;
                xrpc.clone_with_proxy(did, service)
                    .send_xrpc::<Value, Value, Value, NoTypedError>(request)
                    .await
            }
            (Transport::Password { xrpc, .. }, None) => {
                xrpc.send_xrpc::<Value, Value, Value, NoTypedError>(request)
                    .await
            }
            (Transport::OAuth(oauth), Some(proxy)) => {
                let (did, service) = split_proxy(proxy)?;
                oauth
                    .session
                    .clone_with_proxy(did, service)
                    .send_xrpc::<Value, Value, Value, NoTypedError>(request)
                    .await
            }
            (Transport::OAuth(oauth), None) => {
                oauth
                    .session
                    .send_xrpc::<Value, Value, Value, NoTypedError>(request)
                    .await
            }
        })
    }

    fn fatal(&self, reason: String) -> anyhow::Error {
        // A dead session must stop the whole process: supervise_space would
        // otherwise restart it for ever. Tests get the error instead.
        #[cfg(not(test))]
        {
            eprintln!("[clyde] fatal OAuth session error: {reason}");
            std::process::exit(1);
        }
        #[cfg(test)]
        crate::oauth::FatalSession(reason).into()
    }

    async fn send(
        &self,
        nsid: &str,
        request: &XrpcRequest<Value, Value>,
        proxy: Option<&str>,
    ) -> Result<Value> {
        let mut again = self.gate.lock().await;
        // OAuth: hold the cross-process lock across the call, where Atrium
        // refreshes, and check the file still holds our DPoP key.
        let _file_lock = match &self.transport {
            Transport::OAuth(oauth) => {
                let lock = crate::oauth::lock_session(&oauth.settings.session_file).await?;
                match crate::oauth::read_session_file(&oauth.settings.session_file)? {
                    None => {
                        return Err(self
                            .fatal("the OAuth session file is gone; run `clyde authorize`".into()))
                    }
                    Some(stored)
                        if crate::oauth::dpop_fingerprint(&stored.session) != oauth.fingerprint =>
                    {
                        return Err(self.fatal(
                            "the OAuth session was rotated by another process; restart Clyde"
                                .into(),
                        ))
                    }
                    _ => {}
                }
                if let Some(reason) = oauth.state.fatal_reason() {
                    return Err(self.fatal(reason));
                }
                Some(lock)
            }
            Transport::Password { .. } => None,
        };
        if self.password_session_gone().await {
            self.sign_in_again(&mut again).await;
        }
        let mut result = self.dispatch(request, proxy).await?;
        if result.is_err()
            && self.password_session_gone().await
            && self.sign_in_again(&mut again).await
        {
            result = self.dispatch(request, proxy).await?;
        }
        // OAuth: a token rejected before its local expiry is not refreshed
        // by Atrium. Force one refresh by marking the stored token expired,
        // only if the file still holds the same token, then resend once.
        if let (Transport::OAuth(oauth), Err(error)) = (&self.transport, &result) {
            if is_invalid_token(error) && force_expire(oauth)? {
                result = self.dispatch(request, proxy).await?;
            }
            if let Some(reason) = oauth.state.fatal_reason() {
                return Err(self.fatal(reason));
            }
            if result.is_err() && oauth.state.last_was_invalid_grant() {
                return Err(self.fatal(
                    "the OAuth grant is dead (invalid_grant); run `clyde authorize`".into(),
                ));
            }
        }
        match result {
            Ok(OutputDataOrBytes::Data(value)) => Ok(value),
            Ok(OutputDataOrBytes::Bytes(bytes)) => {
                Ok(serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({})))
            }
            Err(XrpcError::SerdeJson(_)) => Ok(json!({})),
            Err(error) => match &again.failure {
                Some(failure) if self.password_session_gone().await => Err(noted(
                    failed(nsid, &error),
                    &format!("signing in again failed: {}", failure.reason),
                )),
                _ if request.method == Method::POST && timed_out_after_connecting(&error) => {
                    Err(Unanswered(format!("{nsid} failed: {}", explain(&error))).into())
                }
                _ => Err(failed(nsid, &error)),
            },
        }
    }
}

fn is_invalid_token<E: std::fmt::Debug>(error: &XrpcError<E>) -> bool {
    match error {
        XrpcError::Authentication(header) => {
            header.to_str().is_ok_and(|h| h.contains("invalid_token"))
        }
        XrpcError::XrpcResponse(response) => match &response.error {
            Some(XrpcErrorKind::Undefined(body)) => {
                body.error.as_deref() == Some("invalid_token")
                    || body.error.as_deref() == Some("ExpiredToken")
            }
            _ => false,
        },
        _ => false,
    }
}

/// Marks the stored access token expired so Atrium refreshes on the resend.
/// Returns false when the file no longer holds a session to expire.
fn force_expire(oauth: &OAuthTransport) -> Result<bool> {
    let Some(mut stored) = crate::oauth::read_session_file(&oauth.settings.session_file)? else {
        return Ok(false);
    };
    if crate::oauth::dpop_fingerprint(&stored.session) != oauth.fingerprint {
        return Ok(false);
    }
    stored.session.token_set.expires_at =
        Some("2000-01-01T00:00:00.000Z".parse().expect("fixed datetime"));
    crate::oauth::write_session_file(&oauth.settings.session_file, &stored)?;
    Ok(true)
}

/// A query on a public service, with no sign-in. The reply is decoded into `T`,
/// which names only the fields the caller reads, so an unexpected value in any
/// other field does not fail the call.
pub async fn public_query<T: DeserializeOwned>(
    http: &reqwest::Client,
    service: &str,
    nsid: &str,
    params: &Value,
) -> Result<T> {
    let xrpc = ReqwestClientBuilder::new(service)
        .client(http.clone())
        .build();
    let request = XrpcRequest {
        method: Method::GET,
        nsid: nsid.to_string(),
        parameters: Some(params.clone()),
        input: None::<InputDataOrBytes<Value>>,
        encoding: None,
    };
    let reply = xrpc
        .send_xrpc::<Value, Value, Value, NoTypedError>(&request)
        .await
        .map_err(|e| failed(nsid, &e))?;
    let decoded = match reply {
        OutputDataOrBytes::Data(value) => serde_json::from_value(value),
        OutputDataOrBytes::Bytes(bytes) => serde_json::from_slice(&bytes),
    };
    decoded.with_context(|| format!("{nsid} returned an unexpected reply"))
}

/// The PDS listed in an account's DID document. `http` carries any custom CA
/// roots; see [`did_document`] for where the document comes from.
pub async fn pds_for(http: &reqwest::Client, did: &str, plc_url: &str) -> Result<String> {
    pds_in(did, did_document(http, did, plc_url).await?)
}

/// An account's DID document, resolved through atrium-identity.
///
/// A `did:plc` document comes from the directory at `plc_url`, which must be an
/// address with no path, such as `https://plc.directory`. A `did:web` document
/// comes from the DID's own host, over HTTPS. A client from [`http_client`]
/// does not follow it elsewhere.
pub async fn did_document(http: &reqwest::Client, did: &str, plc_url: &str) -> Result<DidDocument> {
    document_with(Capped(http.clone()), did, plc_url).await
}

/// Far more than any real DID document, which may come from a stranger's host.
const DOCUMENT_LIMIT: usize = 64 * 1024;

/// Sends a request and reads no more than [`DOCUMENT_LIMIT`] of the reply.
struct Capped(reqwest::Client);

impl HttpClient for Capped {
    async fn send_http(
        &self,
        request: Request<Vec<u8>>,
    ) -> std::result::Result<Response<Vec<u8>>, Box<dyn std::error::Error + Send + Sync + 'static>>
    {
        let mut response = self.0.execute(request.try_into()?).await?;
        let status = response.status();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > DOCUMENT_LIMIT {
                return Err(format!("the reply is over {DOCUMENT_LIMIT} bytes").into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Response::builder().status(status).body(body)?)
    }
}

/// Cuts a DID document down to what Clyde reads. Atrium's type is stricter than
/// the DID spec, so a string `@context`, or one service it does not use with an
/// object for an endpoint, would reject the whole document.
struct Pared<T>(T);

impl<T: HttpClient + Sync> HttpClient for Pared<T> {
    async fn send_http(
        &self,
        request: Request<Vec<u8>>,
    ) -> std::result::Result<Response<Vec<u8>>, Box<dyn std::error::Error + Send + Sync + 'static>>
    {
        let response = self.0.send_http(request).await?;
        Ok(response.map(|body| {
            let Ok(Value::Object(mut document)) = serde_json::from_slice(&body) else {
                return body;
            };
            document.remove("@context");
            document.remove("verificationMethod");
            if let Some(Value::Array(services)) = document.get_mut("service") {
                services.retain(|service| {
                    ["id", "type", "serviceEndpoint"]
                        .iter()
                        .all(|field| service[*field].is_string())
                });
            }
            Value::Object(document).to_string().into_bytes()
        }))
    }
}

/// [`did_document`] over any transport.
async fn document_with<T>(transport: T, did: &str, plc_url: &str) -> Result<DidDocument>
where
    T: HttpClient + Send + Sync + 'static,
{
    let origin = if let Some(host) = did.strip_prefix("did:web:") {
        // The host becomes part of a URL, so nothing but a hostname will do.
        if !is_hostname(host) {
            bail!("{did} is not a did:web hostname");
        }
        String::new()
    } else if did.starts_with("did:plc:") {
        plc_origin(plc_url)?
    } else {
        bail!("Only did:plc and did:web accounts are supported, not {did}");
    };
    let did = Did::new(did.to_string()).map_err(|e| anyhow!("Invalid DID {did}: {e}"))?;
    let resolver = CommonDidResolver::new(CommonDidResolverConfig {
        plc_directory_url: origin,
        http_client: Arc::new(Pared(transport)),
    });
    let document = resolver
        .resolve(&did)
        .await
        .with_context(|| format!("Could not read the DID document for {}", did.as_str()))?;
    if document.id != did.as_str() {
        bail!(
            "The DID document for {} is for {}",
            did.as_str(),
            document.id
        );
    }
    Ok(document)
}

/// The PDS in `did`'s document. The password goes there.
fn pds_in(did: &str, document: DidDocument) -> Result<String> {
    let pds = document
        .service
        .unwrap_or_default()
        .into_iter()
        .find(|service| service.r#type == "AtprotoPersonalDataServer")
        .map(|service| service.service_endpoint)
        .ok_or_else(|| anyhow!("No PDS listed for {did}"))?;
    if did.starts_with("did:web:") && !pds.starts_with("https://") {
        bail!("The PDS for {did} is not an https address: {pds}");
    }
    Ok(pds)
}

/// A dotted DNS name: no port, path, user or IP address.
fn is_hostname(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() > 1
        && labels.iter().all(|label| {
            !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        && labels
            .last()
            .is_some_and(|tld| tld.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// The directory's origin. atrium-identity replaces any path on the directory
/// URL, so a path is refused rather than silently dropped.
fn plc_origin(plc_url: &str) -> Result<String> {
    let trimmed = plc_url.trim_end_matches('/');
    let authority = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    if authority.contains('/') {
        bail!("COLIBRI_BOT_PLC_URL must be the directory's address with no path, such as https://plc.directory");
    }
    Ok(trimmed.to_string())
}

/// Splits `did#service` into its DID and service id.
fn split_proxy(proxy: &str) -> Result<(Did, &str)> {
    let (did, service) = proxy
        .split_once('#')
        .ok_or_else(|| anyhow!("atproto-proxy needs did#service, got {proxy}"))?;
    let did = Did::new(did.to_string()).map_err(|e| anyhow!("Invalid proxy DID {did}: {e}"))?;
    Ok((did, service))
}

/// How long to wait to connect, and for a whole request and its reply. Without
/// a limit one hung server stalls everything behind it.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The HTTP client every request goes through, trusting `ca_file` too if given.
pub fn http_client(ca_file: Option<&str>) -> Result<reqwest::Client> {
    http_client_within(ca_file, CONNECT_TIMEOUT, REQUEST_TIMEOUT)
}

fn http_client_within(
    ca_file: Option<&str>,
    connect: Duration,
    total: Duration,
) -> Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .user_agent("clyde")
        .connect_timeout(connect)
        .timeout(total)
        .redirect(redirects());
    Ok(crate::tls::http_builder(builder, ca_file)?.build()?)
}

const DID_WEB_PATH: &str = "/.well-known/did.json";

/// The usual redirect rules, except that a DID document is never followed
/// elsewhere. Its host may be a stranger's, who could otherwise send Clyde to
/// any address it can reach.
fn redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let asked = attempt.previous().first();
        if asked.is_some_and(|url| url.path() == DID_WEB_PATH) {
            attempt.stop()
        } else {
            reqwest::redirect::Policy::default().redirect(attempt)
        }
    })
}

/// A procedure that was sent but timed out waiting for its reply, so it may or
/// may not have been carried out.
#[derive(Debug)]
pub struct Unanswered(String);

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unanswered {}

/// Whether `error` is an [`Unanswered`] procedure. Repeating one that creates
/// something could create it twice.
pub fn may_have_happened(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Unanswered>().is_some()
}

/// Whether the request timed out after a connection was made.
fn timed_out_after_connecting<E: std::fmt::Debug>(error: &XrpcError<E>) -> bool {
    let XrpcError::HttpClient(inner) = error else {
        return false;
    };
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(inner.as_ref());
    while let Some(current) = cause {
        if let Some(e) = current.downcast_ref::<reqwest::Error>() {
            return e.is_timeout() && !e.is_connect();
        }
        cause = current.source();
    }
    false
}

/// A request the server answered with an error.
#[derive(Debug)]
pub struct Rejected {
    /// The XRPC error code, which is all that decides what kind of error it is.
    pub(crate) code: Option<String>,
    /// The whole reason, with the server's message, for the log.
    pub(crate) full: String,
    /// The reason without the server's words, fit to post in a channel.
    pub(crate) brief: String,
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.full)
    }
}

impl std::error::Error for Rejected {}

/// Whether the server answered with this error code. The message beside it is
/// free text, so a code named there does not count.
pub fn has_code(error: &anyhow::Error, code: &str) -> bool {
    error
        .downcast_ref::<Rejected>()
        .is_some_and(|rejected| rejected.code.as_deref() == Some(code))
}

/// An error as it may be shown to members of a space. Context added around a
/// rejection is Clyde's own wording, so it is shown as it stands.
pub fn for_chat(error: &anyhow::Error) -> String {
    let outermost = error.to_string();
    match error.downcast_ref::<Rejected>() {
        Some(rejected) if rejected.full == outermost => rejected.brief.clone(),
        _ => outermost,
    }
}

/// `error` for `what` failed, typed when the server answered it.
fn failed<E: std::fmt::Display + std::fmt::Debug>(
    what: &str,
    error: &XrpcError<E>,
) -> anyhow::Error {
    let full = format!("{what} failed: {}", describe(error, true));
    if !matches!(
        error,
        XrpcError::XrpcResponse(_) | XrpcError::Authentication(_)
    ) {
        return anyhow!(full);
    }
    Rejected {
        code: error_parts(error).0,
        brief: format!("{what} failed: {}", describe(error, false)),
        full,
    }
    .into()
}

/// `error` with `note` added for the log. The note may quote the server, so it
/// is left out of chat whether or not `error` came with a reply.
fn noted(error: anyhow::Error, note: &str) -> anyhow::Error {
    let (code, brief) = match error.downcast_ref::<Rejected>() {
        Some(rejected) => (rejected.code.clone(), rejected.brief.clone()),
        None => (None, error.to_string()),
    };
    Rejected {
        code,
        full: format!("{error} ({note})"),
        brief,
    }
    .into()
}

/// The error code and message in the body of a reply.
fn error_parts<E: std::fmt::Display + std::fmt::Debug>(
    error: &XrpcError<E>,
) -> (Option<String>, Option<String>) {
    let XrpcError::XrpcResponse(response) = error else {
        return (None, None);
    };
    match &response.error {
        // A typed error displays as `Code` or `Code: message`.
        Some(XrpcErrorKind::Custom(typed)) => {
            let typed = typed.to_string();
            match typed.split_once(": ") {
                Some((code, message)) => (Some(code.to_string()), Some(message.to_string())),
                None => (Some(typed), None),
            }
        }
        Some(XrpcErrorKind::Undefined(body)) => (body.error.clone(), body.message.clone()),
        None => (None, None),
    }
}

/// The reason a request failed: the status, error code and, if `detail`, the
/// server's message, saying so when the server does not offer the method or
/// refuses the caller.
fn describe<E: std::fmt::Display + std::fmt::Debug>(error: &XrpcError<E>, detail: bool) -> String {
    let response = match error {
        XrpcError::XrpcResponse(response) => response,
        // A refusal with a `WWW-Authenticate` header, which holds the server's words.
        XrpcError::Authentication(header) => {
            let mut text = "sign-in or permission refused".to_string();
            if let Some(header) = header.to_str().ok().filter(|_| detail) {
                text = format!("{text}: {}", printable(header));
            }
            return text;
        }
        _ => return explain(error),
    };
    let (code, message) = error_parts(error);
    let status = response.status.as_u16();
    let mut text = if code.is_none() && message.is_none() {
        response.status.to_string()
    } else {
        status.to_string()
    };
    // Without `detail`, only a code that reads as an error name is repeated.
    let is_a_name = |code: &str| {
        code.len() <= 64 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if let Some(code) = code.as_deref().filter(|code| detail || is_a_name(code)) {
        text = format!("{text} {}", printable(code));
    }
    if let Some(message) = message.as_deref().filter(|_| detail) {
        text = format!("{text}: {}", printable(message));
    }
    let not_offered = status == 501
        || matches!(
            code.as_deref(),
            Some("MethodNotImplemented" | "XRPCNotSupported")
        )
        || message
            .as_deref()
            .is_some_and(|m| m.starts_with("No service configured"));
    let refused = matches!(status, 401 | 403)
        || matches!(code.as_deref(), Some("ExpiredToken" | "InvalidToken"));
    if not_offered {
        text.push_str(" (the server does not offer this method)");
    } else if status == 404 && code.is_none() {
        // A proxy or a restarting server can answer like this too. With a code,
        // a 404 is a missing record or the like, from a method that exists.
        text.push_str(" (the server may not offer this method)");
    } else if refused {
        text.push_str(" (sign-in or permission refused)");
    }
    text
}

/// A server's words, made safe for one log line or chat reply.
fn printable(text: &str) -> String {
    let breaks_a_line = |c: char| {
        c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let mut short: String = text
        .chars()
        .take(200)
        .map(|c| if breaks_a_line(c) { ' ' } else { c })
        .collect();
    if text.chars().count() > 200 {
        short.push('…');
    }
    short
}

/// The error and, for a failed request, what caused it, such as a certificate
/// error. Atrium does not link the transport error as a source, and reqwest's
/// message leaves its own cause out, so the chain is walked from the inner error.
fn explain<E: std::fmt::Display + std::fmt::Debug>(error: &XrpcError<E>) -> String {
    let mut text = error.to_string();
    let mut source = match error {
        XrpcError::HttpClient(inner) => inner.source(),
        _ => None,
    };
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text = format!("{text}: {cause_text}");
        }
        source = cause.source();
    }
    text
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[derive(Debug, Clone)]
    pub struct Seen {
        pub path: String,
        /// The query string, without the `?`.
        pub query: String,
        pub auth: String,
        pub proxy: Option<String>,
        pub content_type: Option<String>,
        pub body_len: usize,
    }

    /// A fake PDS. `app.test.query` rejects the first access token as expired,
    /// so a working call proves Atrium refreshed and retried.
    pub async fn fake_pds() -> (String, Arc<Mutex<Vec<Seen>>>) {
        fake_pds_advertising(None).await
    }

    pub async fn fake_pds_advertising(advertised: Option<&str>) -> (String, Arc<Mutex<Vec<Seen>>>) {
        fake_pds_with(advertised, Refresh::Works).await
    }

    /// What the fake PDS does when the session is refreshed.
    #[derive(Clone, Copy, PartialEq)]
    pub enum Refresh {
        Works,
        /// It fails, and signing in again gives a working token.
        Fails,
        /// It fails, and so does every later sign-in.
        FailsForGood,
    }

    pub async fn fake_pds_with(
        advertised: Option<&str>,
        refresh: Refresh,
    ) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let endpoint = advertised
            .map(str::to_string)
            .unwrap_or_else(|| base.clone());
        let (b, log) = (endpoint, seen.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (b, log) = (b.clone(), log.clone());
                tokio::spawn(async move {
                    let (target, headers, body_len) = read_request_target(&mut stream).await;
                    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                    let (path, query) = (path.to_string(), query.to_string());
                    let auth = headers.get("authorization").cloned().unwrap_or_default();
                    log.lock().unwrap().push(Seen {
                        path: path.clone(),
                        query,
                        auth: auth.clone(),
                        proxy: headers.get("atproto-proxy").cloned(),
                        content_type: headers.get("content-type").cloned(),
                        body_len,
                    });
                    let sign_ins = log
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.path.ends_with("createSession"))
                        .count();
                    let (status, body) = match refresh {
                        Refresh::Works => route(&b, &path, &auth),
                        _ if path.ends_with("refreshSession") => ("502 Bad Gateway", String::new()),
                        Refresh::Fails if path.ends_with("createSession") && sign_ins > 1 => (
                            "200 OK",
                            session_json(&b, "access-2", "refresh-2").to_string(),
                        ),
                        Refresh::FailsForGood
                            if path.ends_with("createSession") && sign_ins > 1 =>
                        {
                            ("502 Bad Gateway", String::new())
                        }
                        _ if auth.is_empty() && !path.ends_with("createSession") => (
                            "401 Unauthorized",
                            json!({"error": "AuthMissing"}).to_string(),
                        ),
                        _ => route(&b, &path, &auth),
                    };
                    write_response(&mut stream, status, &body).await;
                });
            }
        });
        (base, seen)
    }

    fn route(base: &str, path: &str, auth: &str) -> (&'static str, String) {
        let json = |v: Value| v.to_string();
        match path {
            "/xrpc/com.atproto.server.createSession" => {
                ("200 OK", json(session_json(base, "access-1", "refresh-1")))
            }
            "/xrpc/com.atproto.server.refreshSession" if auth == "Bearer refresh-1" => {
                ("200 OK", json(session_json(base, "access-2", "refresh-2")))
            }
            _ if auth == "Bearer access-1" => (
                "400 Bad Request",
                json(json!({"error": "ExpiredToken", "message": "expired"})),
            ),
            "/xrpc/app.test.query" => ("200 OK", json(json!({"ok": true}))),
            "/xrpc/com.atproto.repo.uploadBlob" => {
                ("200 OK", json(json!({"blob": {"$type": "blob"}})))
            }
            "/xrpc/social.colibri.beta.channel.listMessages" => (
                "200 OK",
                json(json!({"messages": [{
                    "uri": "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a/did:plc:a/social.colibri.beta.message/3n4msg",
                    "text": "starred"
                }]})),
            ),
            "/xrpc/app.test.empty" => ("200 OK", String::new()),
            "/xrpc/app.test.blank" => ("200 OK", " ".to_string()),
            "/xrpc/app.test.missing" => ("404 Not Found", json(json!({"error": "RecordNotFound"}))),
            "/xrpc/app.test.nowhere" => ("404 Not Found", String::new()),
            "/nowhere/xrpc/com.atproto.server.createSession" => {
                ("404 Not Found", json(json!({"message": "Not Found"})))
            }
            "/xrpc/app.test.unimplemented" => (
                "501 Not Implemented",
                json(json!({"error": "MethodNotImplemented"})),
            ),
            "/xrpc/app.test.unrouted" => (
                "400 Bad Request",
                json(
                    json!({"error": "InvalidRequest", "message": "No service configured for app.test.unrouted"}),
                ),
            ),
            "/xrpc/app.test.forbidden" => (
                "403 Forbidden",
                json(
                    json!({"error": "ScopeMissingError", "message": "Missing required scope\n\"repo:app.test\""}),
                ),
            ),
            "/xrpc/app.test.mentions" => (
                "400 Bad Request",
                json(json!({"error": "InvalidRequest", "message": "not a RecordNotFound"})),
            ),
            "/xrpc/app.test.wordy" => (
                "400 Bad Request",
                json(json!({"error": "InvalidRequest", "message": "x".repeat(500)})),
            ),
            _ => ("404 Not Found", json(json!({"error": "NotFound"}))),
        }
    }

    /// A PDS that signs anyone in, answers `app.test.query`, and says nothing
    /// to anything else.
    pub async fn silent_pds() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let b = base.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let base = b.clone();
                tokio::spawn(async move {
                    let (path, _, _) = read_request(&mut stream).await;
                    if path.ends_with("createSession") {
                        let body = session_json(&base, "access-1", "refresh-1").to_string();
                        write_response(&mut stream, "200 OK", &body).await;
                    } else if path.ends_with("app.test.query") {
                        write_response(&mut stream, "200 OK", r#"{"ok":true}"#).await;
                    } else {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                });
            }
        });
        base
    }

    pub fn session_json(base: &str, access: &str, refresh: &str) -> Value {
        json!({
            "accessJwt": access,
            "refreshJwt": refresh,
            "did": "did:plc:test",
            "handle": "test.invalid",
            "didDoc": {
                "id": "did:plc:test",
                "service": [{
                    "id": "#atproto_pds",
                    "type": "AtprotoPersonalDataServer",
                    "serviceEndpoint": base,
                }],
            },
        })
    }

    /// Reads one request: its path without the query string, and lowercased headers.
    pub async fn read_request(stream: &mut TcpStream) -> (String, HashMap<String, String>, usize) {
        let (target, headers, length) = read_request_target(stream).await;
        let path = target.split('?').next().unwrap_or_default().to_string();
        (path, headers, length)
    }

    /// As `read_request`, keeping the query string.
    pub async fn read_request_target(
        stream: &mut TcpStream,
    ) -> (String, HashMap<String, String>, usize) {
        let mut buf = Vec::new();
        let header_end = loop {
            let mut chunk = [0u8; 1024];
            let n = stream.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if n == 0 {
                break buf.len();
            }
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = head.lines();
        let path = lines
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or_default()
            .to_string();
        let headers: HashMap<String, String> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        let length: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        while buf.len() < header_end + 4 + length {
            let mut chunk = [0u8; 4096];
            let n = stream.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        (path, headers, length)
    }

    pub async fn write_response(stream: &mut TcpStream, status: &str, body: &str) {
        let content_type = if body.is_empty() {
            ""
        } else {
            "content-type: application/json\r\n"
        };
        let response = format!(
            "HTTP/1.1 {status}\r\n{content_type}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        stream.shutdown().await.ok();
    }

    pub async fn signed_in(base: &str) -> PdsSession {
        let (pds, _) = PdsSession::sign_in(reqwest::Client::new(), base, "test.invalid", "pw")
            .await
            .unwrap();
        pds
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use tokio::net::TcpListener;

    /// A fake PLC directory: one DID document, with `services` as its service list.
    async fn fake_plc(services: Value) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let document = json!({"id": "did:plc:test", "service": services}).to_string();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let document = document.clone();
                tokio::spawn(async move {
                    let (path, _, _) = read_request(&mut stream).await;
                    if path == "/did:plc:test" {
                        write_response(&mut stream, "200 OK", &document).await;
                    } else {
                        write_response(&mut stream, "404 Not Found", "{}").await;
                    }
                });
            }
        });
        base
    }

    #[tokio::test]
    async fn the_pds_comes_from_the_did_document() {
        let plc = fake_plc(json!([{
            "id": "#atproto_pds",
            "type": "AtprotoPersonalDataServer",
            "serviceEndpoint": "https://pds.example",
        }]))
        .await;
        let pds = pds_for(&reqwest::Client::new(), "did:plc:test", &plc)
            .await
            .unwrap();
        assert_eq!(pds, "https://pds.example");
    }

    #[tokio::test]
    async fn a_document_without_a_pds_is_an_error() {
        let plc = fake_plc(json!([])).await;
        let err = pds_for(&reqwest::Client::new(), "did:plc:test", &plc)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("No PDS listed"), "{err}");
    }

    #[tokio::test]
    async fn an_unknown_did_is_an_error() {
        let plc = fake_plc(json!([])).await;
        let err = pds_for(&reqwest::Client::new(), "did:plc:missing", &plc)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Could not read the DID document"), "{err}");
    }

    #[tokio::test]
    async fn a_pds_is_matched_by_type_not_by_service_id() {
        let plc = fake_plc(json!([{
            "id": "#pds",
            "type": "AtprotoPersonalDataServer",
            "serviceEndpoint": "https://pds.example",
        }]))
        .await;
        let pds = pds_for(&reqwest::Client::new(), "did:plc:test", &plc)
            .await
            .unwrap();
        assert_eq!(pds, "https://pds.example");
    }

    /// Answers every request with one document, and records where it was sent.
    struct FakeWeb {
        document: Value,
        seen: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl HttpClient for FakeWeb {
        async fn send_http(
            &self,
            request: Request<Vec<u8>>,
        ) -> std::result::Result<
            Response<Vec<u8>>,
            Box<dyn std::error::Error + Send + Sync + 'static>,
        > {
            self.seen.lock().unwrap().push(request.uri().to_string());
            Ok(Response::builder()
                .status(200)
                .body(self.document.to_string().into_bytes())?)
        }
    }

    async fn web_pds(did: &str, id: &str, endpoint: &str) -> (Result<String>, Vec<String>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let web = FakeWeb {
            document: json!({"id": id, "service": [{
                "id": "#atproto_pds",
                "type": "AtprotoPersonalDataServer",
                "serviceEndpoint": endpoint,
            }]}),
            seen: seen.clone(),
        };
        let pds = document_with(web, did, "https://plc.directory")
            .await
            .and_then(|document| pds_in(did, document));
        let seen = seen.lock().unwrap().clone();
        (pds, seen)
    }

    #[tokio::test]
    async fn a_did_web_document_comes_from_its_own_host() {
        let did = "did:web:example.org";
        let (pds, seen) = web_pds(did, did, "https://pds.example").await;
        assert_eq!(pds.unwrap(), "https://pds.example");
        assert_eq!(seen, ["https://example.org/.well-known/did.json"]);
    }

    #[tokio::test]
    async fn parts_of_a_document_that_clyde_does_not_read_do_not_reject_it() {
        let did = "did:web:example.org";
        let web = FakeWeb {
            document: json!({
                "@context": "https://www.w3.org/ns/did/v1",
                "id": did,
                "verificationMethod": [{"id": "#key"}],
                "service": [
                    {"id": "#other", "type": "Other", "serviceEndpoint": {"uri": "https://o.example"}},
                    {"id": "#atproto_pds", "type": "AtprotoPersonalDataServer",
                     "serviceEndpoint": "https://pds.example"},
                ],
            }),
            seen: Default::default(),
        };
        let document = document_with(web, did, "https://plc.directory")
            .await
            .unwrap();
        assert_eq!(pds_in(did, document).unwrap(), "https://pds.example");
    }

    #[tokio::test]
    async fn a_document_for_another_did_or_a_plain_http_pds_is_refused() {
        let did = "did:web:example.org";
        let (pds, _) = web_pds(did, "did:web:other.example", "https://pds.example").await;
        assert!(pds.unwrap_err().to_string().contains("is for"));
        let (pds, _) = web_pds(did, did, "http://pds.example").await;
        assert!(pds.unwrap_err().to_string().contains("not an https"));
    }

    #[tokio::test]
    async fn only_a_hostname_did_web_is_ever_requested() {
        for bad in [
            "did:web:localhost",
            "did:web:127.0.0.1",
            "did:web:example.org%3A8080",
            "did:web:example.org:users:a",
            "did:web:example.org/path",
            "did:web:user@example.org",
            "did:key:z6Mk",
        ] {
            let (pds, seen) = web_pds(bad, bad, "https://pds.example").await;
            assert!(pds.is_err(), "{bad}");
            assert!(seen.is_empty(), "{bad} sent {seen:?}");
        }
    }

    #[tokio::test]
    async fn a_plc_url_with_a_path_is_refused() {
        let err = pds_for(
            &reqwest::Client::new(),
            "did:plc:test",
            "https://example.org/plc",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("no path"), "{err}");
    }

    #[tokio::test]
    async fn an_expired_token_is_refreshed_and_the_request_retried() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        let out = pds.query("app.test.query", &json!({}), None).await.unwrap();
        assert_eq!(out, json!({"ok": true}));
        let seen = seen.lock().unwrap().clone();
        let refresh = seen
            .iter()
            .find(|r| r.path.ends_with("refreshSession"))
            .expect("the session was refreshed");
        assert_eq!(refresh.auth, "Bearer refresh-1");
        assert!(seen
            .iter()
            .any(|r| r.path.ends_with("app.test.query") && r.auth == "Bearer access-2"));
        assert!(seen.iter().all(|r| r.proxy.is_none()));
    }

    #[tokio::test]
    async fn proxied_calls_name_the_service_and_pds_calls_do_not() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        let proxy = "did:web:appview.test#colibri_appview";
        pds.query("app.test.query", &json!({}), Some(proxy))
            .await
            .unwrap();
        let seen = seen.lock().unwrap().clone();
        let queries: Vec<_> = seen
            .iter()
            .filter(|r| r.path.ends_with("app.test.query"))
            .collect();
        assert!(!queries.is_empty());
        assert!(queries.iter().all(|r| r.proxy.as_deref() == Some(proxy)));
    }

    #[tokio::test]
    async fn a_blob_upload_sends_its_bytes_again_after_a_refresh() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        let out = pds.upload_blob(vec![7u8; 8192], "image/png").await.unwrap();
        assert!(out["blob"].is_object());
        let seen = seen.lock().unwrap().clone();
        let uploads: Vec<_> = seen
            .iter()
            .filter(|r| r.path.ends_with("uploadBlob"))
            .collect();
        assert_eq!(uploads.len(), 2, "expired, then retried after the refresh");
        assert!(uploads.iter().all(|r| r.body_len == 8192));
        assert!(uploads
            .iter()
            .all(|r| r.content_type.as_deref() == Some("image/png")));
        assert_eq!(uploads[1].auth, "Bearer access-2");
    }

    fn count(seen: &std::sync::Mutex<Vec<Seen>>, path_end: &str) -> usize {
        let seen = seen.lock().unwrap();
        seen.iter().filter(|r| r.path.ends_with(path_end)).count()
    }

    #[tokio::test]
    async fn a_failed_refresh_signs_in_again_and_sends_the_request_again() {
        let (base, seen) = fake_pds_with(None, Refresh::Fails).await;
        let pds = signed_in(&base).await;
        let out = pds.query("app.test.query", &json!({}), None).await.unwrap();
        assert_eq!(out, json!({"ok": true}));
        assert_eq!(count(&seen, "createSession"), 2);
    }

    #[tokio::test]
    async fn signing_in_again_is_not_repeated_on_every_request() {
        let (base, seen) = fake_pds_with(None, Refresh::FailsForGood).await;
        let pds = signed_in(&base).await;
        for _ in 0..3 {
            pds.query("app.test.query", &json!({}), None)
                .await
                .unwrap_err();
        }
        assert_eq!(
            count(&seen, "createSession"),
            2,
            "the first, then one retry"
        );
    }

    #[tokio::test]
    async fn a_pds_call_after_a_proxied_one_has_no_proxy_header() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        let proxy = "did:web:appview.test#colibri_appview";
        pds.query("app.test.query", &json!({}), Some(proxy))
            .await
            .unwrap();
        pds.procedure("app.test.empty", &json!({}), None)
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert!(last.path.ends_with("app.test.empty"));
        assert_eq!(last.proxy, None);
    }

    #[test]
    fn an_outage_keeps_the_wait_short() {
        let mut state = SignInAgain::new();
        let failure = |cause| {
            Some(Failure {
                reason: "no".into(),
                cause,
            })
        };
        for _ in 0..10 {
            state.record(failure(Cause::Unreachable));
        }
        assert_eq!(state.wait, FIRST_WAIT);
        for _ in 0..10 {
            state.record(failure(Cause::Broken));
        }
        assert_eq!(state.wait, LONGEST_BROKEN_WAIT);
    }

    #[tokio::test]
    async fn concurrent_calls_share_one_refresh() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        let params = json!({});
        let (a, b) = tokio::join!(
            pds.query("app.test.query", &params, None),
            pds.query("app.test.query", &params, None),
        );
        assert_eq!(a.unwrap(), json!({"ok": true}));
        assert_eq!(b.unwrap(), json!({"ok": true}));
        let refreshes = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.ends_with("refreshSession"))
            .count();
        assert_eq!(refreshes, 1);
    }

    #[tokio::test]
    async fn a_pds_override_with_an_upper_case_scheme_works() {
        let (base, _) = fake_pds().await;
        PdsSession::sign_in(
            reqwest::Client::new(),
            &base.to_uppercase(),
            "test.invalid",
            "pw",
        )
        .await
        .expect("schemes are case-insensitive");
    }

    #[tokio::test]
    async fn a_request_that_cannot_be_sent_says_why() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let err = PdsSession::sign_in(reqwest::Client::new(), &base, "test.invalid", "pw")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Connection refused"), "{err}");
    }

    #[tokio::test]
    async fn a_json_write_declares_its_content_type() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        pds.procedure("app.test.empty", &json!({"a": 1}), None)
            .await
            .unwrap();
        let seen = seen.lock().unwrap().clone();
        let write = seen
            .iter()
            .find(|r| r.path.ends_with("app.test.empty"))
            .expect("the write reached the server");
        assert_eq!(write.content_type.as_deref(), Some("application/json"));
    }

    #[tokio::test]
    async fn an_empty_success_body_is_an_empty_object() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        let out = pds
            .procedure("app.test.empty", &json!({}), None)
            .await
            .unwrap();
        assert_eq!(out, json!({}));
    }

    #[tokio::test]
    async fn a_success_labelled_json_with_a_blank_body_is_an_empty_object() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        let out = pds
            .procedure("app.test.blank", &json!({}), None)
            .await
            .unwrap();
        assert_eq!(out, json!({}));
    }

    #[tokio::test]
    async fn a_failed_call_names_the_method_and_the_error_code() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        let err = pds
            .query("app.test.missing", &json!({}), None)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(err, "app.test.missing failed: 404 RecordNotFound");
    }

    async fn failure(pds: &PdsSession, nsid: &str) -> String {
        pds.query(nsid, &json!({}), None)
            .await
            .unwrap_err()
            .to_string()
    }

    #[tokio::test]
    async fn a_method_the_server_lacks_is_said_to_be_missing() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        assert_eq!(
            failure(&pds, "app.test.nowhere").await,
            "app.test.nowhere failed: 404 Not Found (the server may not offer this method)"
        );
        assert_eq!(
            failure(&pds, "app.test.unimplemented").await,
            "app.test.unimplemented failed: 501 MethodNotImplemented \
             (the server does not offer this method)"
        );
        assert_eq!(
            failure(&pds, "app.test.unrouted").await,
            "app.test.unrouted failed: 400 InvalidRequest: \
             No service configured for app.test.unrouted \
             (the server does not offer this method)"
        );
    }

    #[tokio::test]
    async fn a_refusal_is_told_apart_and_keeps_the_servers_message() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        assert_eq!(
            failure(&pds, "app.test.forbidden").await,
            "app.test.forbidden failed: 403 ScopeMissingError: \
             Missing required scope \"repo:app.test\" (sign-in or permission refused)"
        );
    }

    #[tokio::test]
    async fn only_the_code_names_the_error_and_chat_gets_no_server_text() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        let mentions = pds
            .query("app.test.mentions", &json!({}), None)
            .await
            .unwrap_err();
        assert!(!has_code(&mentions, "RecordNotFound"));
        assert!(has_code(&mentions, "InvalidRequest"));
        let missing = pds
            .query("app.test.missing", &json!({}), None)
            .await
            .unwrap_err()
            .context("Could not read it");
        assert!(has_code(&missing, "RecordNotFound"));
        assert_eq!(
            for_chat(&mentions),
            "app.test.mentions failed: 400 InvalidRequest"
        );
    }

    #[tokio::test]
    async fn context_is_kept_in_chat() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        let error = pds
            .query("app.test.mentions", &json!({}), None)
            .await
            .unwrap_err()
            .context("Could not resolve handle \"nobody.test\"");
        assert_eq!(for_chat(&error), "Could not resolve handle \"nobody.test\"");
    }

    #[tokio::test]
    async fn a_lost_session_still_gives_a_typed_error() {
        let (base, _) = fake_pds_with(None, Refresh::FailsForGood).await;
        let pds = signed_in(&base).await;
        let error = pds
            .query("app.test.query", &json!({}), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("signing in again failed"));
        assert!(error.downcast_ref::<Rejected>().is_some(), "{error}");
        assert!(!for_chat(&error).contains("signing in again"));
    }

    #[test]
    fn chat_repeats_no_free_text_from_the_server() {
        let reply = XrpcError::<NoTypedError>::XrpcResponse(atrium_xrpc::error::XrpcError {
            status: atrium_xrpc::http::StatusCode::BAD_REQUEST,
            error: Some(XrpcErrorKind::Undefined(
                atrium_xrpc::error::ErrorResponseBody {
                    error: Some("visit example.invalid".into()),
                    message: Some("now".into()),
                },
            )),
        });
        assert_eq!(
            for_chat(&failed("app.test.x", &reply)),
            "app.test.x failed: 400"
        );
        let header = XrpcError::<NoTypedError>::Authentication(
            "Bearer error_description=\"secret\"".parse().unwrap(),
        );
        let error = failed("app.test.x", &header);
        assert!(error.to_string().contains("secret"));
        assert_eq!(
            for_chat(&error),
            "app.test.x failed: sign-in or permission refused"
        );
    }

    #[test]
    fn a_typed_error_is_split_into_code_and_message() {
        let reply = XrpcError::<String>::XrpcResponse(atrium_xrpc::error::XrpcError {
            status: atrium_xrpc::http::StatusCode::UNAUTHORIZED,
            error: Some(XrpcErrorKind::Custom("AccountTakedown: Suspended".into())),
        });
        let error = failed("Sign-in", &reply);
        assert!(has_code(&error, "AccountTakedown"));
        assert_eq!(
            for_chat(&error),
            "Sign-in failed: 401 AccountTakedown (sign-in or permission refused)"
        );
    }

    #[test]
    fn a_note_never_reaches_chat_even_without_a_reply() {
        let error = noted(anyhow!("app.test.x failed: connection reset"), "secret");
        assert_eq!(
            error.to_string(),
            "app.test.x failed: connection reset (secret)"
        );
        assert_eq!(for_chat(&error), "app.test.x failed: connection reset");
    }

    #[test]
    fn a_servers_words_stay_on_one_line() {
        assert_eq!(printable("a\nb\u{2028}c\u{202e}d"), "a b c d");
    }

    #[tokio::test]
    async fn a_long_server_message_is_cut_short() {
        let (base, _) = fake_pds().await;
        let pds = signed_in(&base).await;
        assert_eq!(
            failure(&pds, "app.test.wordy").await,
            format!(
                "app.test.wordy failed: 400 InvalidRequest: {}…",
                "x".repeat(200)
            )
        );
    }

    #[tokio::test]
    async fn signing_in_to_a_server_without_the_method_says_so() {
        let (base, _) = fake_pds().await;
        let err = PdsSession::sign_in(
            reqwest::Client::new(),
            &format!("{base}/nowhere"),
            "bot.test",
            "password",
        )
        .await
        .unwrap_err()
        .to_string();
        assert_eq!(
            err,
            "Sign-in failed: 404: Not Found (the server may not offer this method)"
        );
    }

    #[tokio::test]
    async fn requests_stay_on_the_configured_pds_whatever_the_did_document_says() {
        let (base, seen) = fake_pds_advertising(Some("https://elsewhere.invalid")).await;
        let pds = signed_in(&base).await;
        // Refreshes too, which hands Atrium the other endpoint a second time.
        pds.query("app.test.query", &json!({}), None).await.unwrap();
        pds.query("app.test.query", &json!({}), None).await.unwrap();
        assert_eq!(count(&seen, "app.test.query"), 3);
    }

    #[tokio::test]
    async fn a_refresh_during_a_proxied_call_is_not_proxied() {
        let (base, seen) = fake_pds().await;
        let pds = signed_in(&base).await;
        let proxy = "did:web:appview.test#colibri_appview";
        pds.query("app.test.query", &json!({}), Some(proxy))
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        let refresh = seen
            .iter()
            .find(|r| r.path.ends_with("refreshSession"))
            .expect("the session was refreshed");
        assert_eq!(refresh.proxy, None);
    }

    #[test]
    fn the_wait_to_sign_in_again_doubles_while_it_keeps_failing() {
        let mut state = SignInAgain::new();
        assert!(state.is_due());
        let failure = |cause| {
            Some(Failure {
                reason: "no".into(),
                cause,
            })
        };
        state.record(failure(Cause::Refused));
        assert!(!state.is_due());
        assert_eq!(state.wait, FIRST_WAIT);
        state.record(failure(Cause::Refused));
        assert_eq!(state.wait, FIRST_WAIT * 2);
        for _ in 0..10 {
            state.record(failure(Cause::Refused));
        }
        assert_eq!(state.wait, LONGEST_REFUSED_WAIT);
        // A passing fault does not throw that away.
        state.record(failure(Cause::Broken));
        state.record(failure(Cause::Unreachable));
        assert_eq!(state.wait, LONGEST_REFUSED_WAIT);
        state.record(None);
        assert_eq!(state.wait, FIRST_WAIT);
    }

    #[test]
    fn split_proxy_separates_the_did_and_the_service() {
        let (did, service) = split_proxy("did:web:appview.example#colibri_appview").unwrap();
        assert_eq!(did.as_str(), "did:web:appview.example");
        assert_eq!(service, "colibri_appview");
    }

    #[test]
    fn split_proxy_rejects_a_value_without_a_service() {
        assert!(split_proxy("did:web:appview.example").is_err());
    }

    use super::test_support::silent_pds;

    #[tokio::test]
    async fn a_hung_call_times_out_and_the_session_carries_on() {
        let base = silent_pds().await;
        let limit = Duration::from_millis(500);
        let http = http_client_within(None, limit, limit).unwrap();
        let (pds, _) = PdsSession::sign_in(http, &base, "bot.test", "password")
            .await
            .unwrap();

        let none = json!({});
        let query = pds.query("app.test.hang", &none, None);
        let err = tokio::time::timeout(Duration::from_secs(5), query)
            .await
            .expect("the client's own limit ends the call")
            .unwrap_err();
        assert!(!may_have_happened(&err), "a query changes nothing: {err}");

        let err = pds
            .procedure("app.test.hang", &json!({}), None)
            .await
            .unwrap_err();
        assert!(may_have_happened(&err), "{err}");

        let out = pds.query("app.test.query", &json!({}), None).await.unwrap();
        assert_eq!(out, json!({"ok": true}));
    }

    #[tokio::test]
    async fn a_did_web_redirect_is_never_requested() {
        use tokio::io::AsyncWriteExt;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = paths.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (path, _, _) = read_request(&mut stream).await;
                seen.lock().unwrap().push(path);
                let moved = "HTTP/1.1 302 Found\r\nLocation: /other\r\n\
                             Content-Length: 0\r\nConnection: close\r\n\r\n";
                stream.write_all(moved.as_bytes()).await.unwrap();
            }
        });
        let http = http_client(None).unwrap();
        let url = format!("{base}{DID_WEB_PATH}");
        let reply = http.get(url).send().await.unwrap();
        assert_eq!(reply.status(), 302);
        assert_eq!(*paths.lock().unwrap(), [DID_WEB_PATH]);
    }

    #[tokio::test]
    async fn an_oversized_did_document_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            let body = " ".repeat(DOCUMENT_LIMIT + 1);
            write_response(&mut stream, "200 OK", &body).await;
        });
        let err = did_document(&reqwest::Client::new(), "did:plc:test", &base)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("bytes"), "{err:#}");
    }

    #[tokio::test]
    async fn a_sign_in_that_gets_no_answer_counts_as_broken() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let limit = Duration::from_millis(200);
        let http = http_client_within(None, limit, limit).unwrap();
        let error: XrpcError<NoTypedError> = XrpcError::HttpClient(Box::new(
            http.get(&url).send().await.expect_err("nothing answers"),
        ));
        assert!(matches!(Cause::of(&error), Cause::Broken));
    }
}
