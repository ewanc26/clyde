//! Colibri AppView and PDS calls. AppView calls go through the account's PDS
//! with `atproto-proxy`, which signs the service auth for us.

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

pub const DEFAULT_APPVIEW_DID: &str = "did:web:api.colibri.social#colibri_appview";

#[derive(Debug, Clone)]
pub struct Session {
    pub jwt: String,
    pub did: String,
    pub pds: String,
    pub appview_did: String,
    /// Set from `COLIBRI_BOT_DRY_RUN`. Writes check it and return `Write::DryRun`.
    pub dry_run: bool,
}

/// Whether a write reached the server, or was skipped because the session is a dry run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    Applied,
    DryRun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub did: String,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub rkey: String,
    pub name: String,
}

#[derive(Deserialize)]
struct SessionReply {
    #[serde(rename = "accessJwt")]
    access_jwt: Option<String>,
    did: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct DidDocument {
    #[serde(default)]
    service: Vec<DidService>,
}

#[derive(Deserialize)]
struct DidService {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "serviceEndpoint")]
    endpoint: String,
}

/// The PDS listed in a DID's document on the PLC directory.
pub async fn pds_for(http: &reqwest::Client, did: &str, plc_url: &str) -> Result<String> {
    let doc: DidDocument = http
        .get(format!("{plc_url}/{did}"))
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("Could not read the DID document for {did}"))?
        .json()
        .await?;
    doc.service
        .into_iter()
        .find(|s| s.kind == "AtprotoPersonalDataServer")
        .map(|s| s.endpoint)
        .ok_or_else(|| anyhow!("No PDS listed for {did}"))
}

/// Signs in with the account's password and returns the session.
pub async fn login(http: &reqwest::Client, identifier: &str, password: &str, plc_url: &str, bsky_api: &str) -> Result<Session> {
    let did = if identifier.starts_with("did:") {
        identifier.to_string()
    } else {
        crate::bluesky::resolve_handle(http, bsky_api, identifier).await?
    };
    let pds = pds_for(http, &did, plc_url).await?;
    let reply: SessionReply = http
        .post(format!("{pds}/xrpc/com.atproto.server.createSession"))
        .json(&json!({ "identifier": did, "password": password }))
        .send()
        .await?
        .json()
        .await?;
    match (reply.access_jwt, reply.did) {
        (Some(jwt), Some(did)) => Ok(Session { jwt, did, pds, appview_did: DEFAULT_APPVIEW_DID.into(), dry_run: false }),
        _ => bail!("Sign-in failed ({})", reply.error.unwrap_or_else(|| "no session returned".into())),
    }
}

/// A query or procedure on the PDS (no proxy header).
pub async fn pds_get(http: &reqwest::Client, s: &Session, nsid: &str, query: &[(&str, String)]) -> Result<Value> {
    let reply = http
        .get(format!("{}/xrpc/{nsid}", s.pds))
        .bearer_auth(&s.jwt)
        .query(query)
        .send()
        .await?;
    check(reply, nsid).await
}

/// A call to the Colibri AppView, proxied through the account's PDS.
pub async fn appview_get(http: &reqwest::Client, s: &Session, nsid: &str, query: &[(&str, String)]) -> Result<Value> {
    let reply = http
        .get(format!("{}/xrpc/{nsid}", s.pds))
        .bearer_auth(&s.jwt)
        .header("atproto-proxy", &s.appview_did)
        .query(query)
        .send()
        .await?;
    check(reply, nsid).await
}

pub async fn appview_post(http: &reqwest::Client, s: &Session, nsid: &str, body: &Value) -> Result<Value> {
    let reply = http
        .post(format!("{}/xrpc/{nsid}", s.pds))
        .bearer_auth(&s.jwt)
        .header("atproto-proxy", &s.appview_did)
        .json(body)
        .send()
        .await?;
    check(reply, nsid).await
}

/// A procedure on the PDS itself (no proxy header), such as a repo write.
pub async fn pds_post(http: &reqwest::Client, s: &Session, nsid: &str, body: &Value) -> Result<Value> {
    let reply = http
        .post(format!("{}/xrpc/{nsid}", s.pds))
        .bearer_auth(&s.jwt)
        .json(body)
        .send()
        .await?;
    check(reply, nsid).await
}

async fn check(reply: reqwest::Response, nsid: &str) -> Result<Value> {
    let status = reply.status();
    let text = reply.text().await?;
    let value: Value = if text.is_empty() { json!({}) } else { serde_json::from_str(&text).unwrap_or(json!({})) };
    if !status.is_success() {
        let reason = value.get("error").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| status.to_string());
        bail!("{nsid} failed: {reason}");
    }
    Ok(value)
}

/// Every member of a space, following pagination.
pub async fn list_members(http: &reqwest::Client, s: &Session, space: &str) -> Result<Vec<Member>> {
    let mut members = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query = vec![("community", space.to_string()), ("limit", "100".to_string())];
        if let Some(c) = &cursor {
            query.push(("cursor", c.clone()));
        }
        let page = appview_get(http, s, "social.colibri.beta.community.listMembers", &query).await?;
        for m in page["members"].as_array().into_iter().flatten() {
            let did = m["subject"]
                .as_str()
                .or_else(|| m["actor"]["did"].as_str())
                .unwrap_or_default()
                .to_string();
            if did.is_empty() {
                continue;
            }
            let roles = m["roles"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            members.push(Member { did, roles });
        }
        match page["cursor"].as_str() {
            Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
            _ => break,
        }
    }
    Ok(members)
}

pub async fn list_roles(http: &reqwest::Client, s: &Session, space: &str) -> Result<Vec<Role>> {
    let page = appview_get(http, s, "social.colibri.beta.community.listRoles", &[("community", space.to_string())]).await?;
    Ok(page["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Role {
                rkey: r["rkey"].as_str()?.to_string(),
                name: r["name"].as_str()?.to_string(),
            })
        })
        .collect())
}

/// Replaces a member's roles with the full set given.
/// Posts a text message to a channel (space-ref). Honours the dry-run flag.
pub async fn post_message(http: &reqwest::Client, s: &Session, channel: &str, text: &str) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let body = json!({
        "space": channel,
        "writes": [{
            "$type": "social.colibri.beta.polyfill.applyWrites#create",
            "collection": "social.colibri.beta.message",
            "value": {
                "$type": "social.colibri.beta.message",
                "text": text,
                "createdAt": crate::time::now_iso(),
            },
        }],
    });
    appview_post(http, s, "social.colibri.beta.polyfill.applyWrites", &body).await?;
    Ok(Write::Applied)
}

/// Hides (moderates) a message in a space by writing a moderation label.
pub async fn block_message(http: &reqwest::Client, s: &Session, space: &str, message: &str) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    appview_post(
        http,
        s,
        "social.colibri.beta.community.blockMessage",
        &json!({ "community": space, "message": message }),
    )
    .await?;
    Ok(Write::Applied)
}

pub async fn set_member_roles(http: &reqwest::Client, s: &Session, space: &str, did: &str, roles: &[String]) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    appview_post(
        http,
        s,
        "social.colibri.beta.community.setMemberRoles",
        &json!({ "community": space, "subject": did, "roles": roles }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Removes a member from a space. The member may rejoin unless approval is required.
pub async fn kick(http: &reqwest::Client, s: &Session, space: &str, subject: &str, reason: Option<&str>) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let mut body = json!({ "community": space, "subject": subject });
    if let Some(r) = reason {
        body["reason"] = json!(r);
    }
    appview_post(http, s, "social.colibri.beta.community.kick", &body).await?;
    Ok(Write::Applied)
}

/// Bans a member from a space. `hide_messages` hides all of their messages there
/// (the lexicon takes a window string: "all" here). Left out when false.
pub async fn ban(http: &reqwest::Client, s: &Session, space: &str, subject: &str, reason: Option<&str>, hide_messages: bool) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let mut body = json!({ "community": space, "subject": subject });
    if hide_messages {
        body["hideMessages"] = json!("all");
    }
    if let Some(r) = reason {
        body["reason"] = json!(r);
    }
    appview_post(http, s, "social.colibri.beta.community.ban", &body).await?;
    Ok(Write::Applied)
}

/// Lifts a ban.
pub async fn unban(http: &reqwest::Client, s: &Session, space: &str, subject: &str, reason: Option<&str>) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let mut body = json!({ "community": space, "subject": subject });
    if let Some(r) = reason {
        body["reason"] = json!(r);
    }
    appview_post(http, s, "social.colibri.beta.community.unban", &body).await?;
    Ok(Write::Applied)
}

/// The space-refs of a community's text channels.
pub async fn text_channels(http: &reqwest::Client, s: &Session, space: &str) -> Result<Vec<String>> {
    let page = appview_get(http, s, "social.colibri.beta.community.listChannels", &[("community", space.to_string())]).await?;
    Ok(page["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"].as_str() == Some("social.colibri.beta.channel.text"))
        .filter_map(|c| c["space"].as_str().map(str::to_string))
        .collect())
}

/// Joins a space with an invite code.
pub async fn join(http: &reqwest::Client, s: &Session, space: &str, invitation: &str) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    appview_post(
        http,
        s,
        "social.colibri.beta.community.join",
        &json!({ "community": space, "invitation": invitation }),
    )
    .await?;
    Ok(Write::Applied)
}

/// Splits an invite link (`https://colibri.social/invite/<did>/<code>`) into its space and code.
pub fn parse_invite(input: &str) -> Result<(String, String)> {
    let path = input
        .trim()
        .split_once("/invite/")
        .map(|(_, rest)| rest)
        .context("Not a Colibri invite link")?;
    let (did, code) = path.split_once('/').context("Invite link is missing its code")?;
    let code = code.split(['?', '#', '/']).next().unwrap_or_default();
    if !did.starts_with("did:") || code.is_empty() {
        bail!("Invite link is missing its space DID or code");
    }
    Ok((did.to_string(), code.to_string()))
}

/// A service-auth token for the events socket, minted by the account's PDS.
pub async fn events_token(http: &reqwest::Client, s: &Session) -> Result<String> {
    let reply = pds_get(
        http,
        s,
        "com.atproto.server.getServiceAuth",
        &[
            ("aud", s.appview_did.clone()),
            ("lxm", crate::events::EVENTS_NSID.into()),
        ],
    )
    .await?;
    reply["token"].as_str().map(str::to_string).ok_or_else(|| anyhow!("getServiceAuth returned no token"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::TcpListener;

    /// A listener that counts connections, answering each with a 500.
    async fn counting_server() -> (String, tokio::task::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let mut hits = 0;
            while let Ok(Ok((mut stream, _))) = tokio::time::timeout(Duration::from_millis(400), listener.accept()).await {
                hits += 1;
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}").await;
            }
            hits
        });
        (url, handle)
    }

    fn session(pds: String, dry_run: bool) -> Session {
        Session { jwt: "t".into(), did: "did:plc:bot".into(), pds, appview_did: DEFAULT_APPVIEW_DID.into(), dry_run }
    }

    #[tokio::test]
    async fn dry_run_sends_no_role_write() {
        let (url, server) = counting_server().await;
        let http = reqwest::Client::new();
        let result = set_member_roles(&http, &session(url, true), "did:plc:space", "did:plc:m", &["r".into()]).await;
        assert_eq!(result.unwrap(), Write::DryRun);
        assert_eq!(server.await.unwrap(), 0, "a dry run must not contact the server");
    }

    #[tokio::test]
    async fn dry_run_sends_no_moderation_write() {
        let (url, server) = counting_server().await;
        let http = reqwest::Client::new();
        let result = block_message(&http, &session(url, true), "did:plc:space", "at://did:plc:a/social.colibri.beta.message/3k").await;
        assert_eq!(result.unwrap(), Write::DryRun);
        assert_eq!(server.await.unwrap(), 0, "a dry run must not contact the server");
    }

    #[tokio::test]
    async fn live_session_sends_the_role_write() {
        let (url, server) = counting_server().await;
        let http = reqwest::Client::new();
        let result = set_member_roles(&http, &session(url, false), "did:plc:space", "did:plc:m", &["r".into()]).await;
        assert!(result.is_err(), "the stub answers 500, so the write fails");
        assert_eq!(server.await.unwrap(), 1, "a live session must reach the server");
    }
}
