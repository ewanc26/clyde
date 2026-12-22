//! Standard AT Protocol sign-in, built on Atrium's agent. Nothing in this
//! module knows about Colibri: it signs in to a PDS and hands back the session.

use anyhow::{anyhow, Result};
use atrium_api::agent::atp_agent::{store::MemorySessionStore, AtpSession, CredentialSession};
use atrium_xrpc_client::reqwest::ReqwestClientBuilder;

/// Signs in to `pds` with a handle or DID and an app password.
///
/// `http` is the caller's client, so custom CA roots (sandboxes) carry over.
pub async fn password_login(
    http: reqwest::Client,
    pds: &str,
    identifier: &str,
    password: &str,
) -> Result<AtpSession> {
    let xrpc = ReqwestClientBuilder::new(pds).client(http).build();
    let agent = CredentialSession::new(xrpc, MemorySessionStore::default());
    agent
        .login(identifier, password)
        .await
        .map_err(|e| anyhow!("Sign-in failed: {e}"))
}
