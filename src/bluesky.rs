//! Public Bluesky reads: list membership and profile lookups. No sign-in.

use crate::atp::{did_document, public_query};
use anyhow::{bail, Context, Result};
use atrium_api::app::bsky::{actor::get_profile, graph::get_list};
use atrium_api::com::atproto::identity::resolve_handle;
use atrium_api::types::string::Handle;
use serde::Deserialize;
use serde_json::json;

/// Production Bluesky AppView for public reads (list members, handles).
pub const PUBLIC_APPVIEW: &str = "https://public.api.bsky.app";

/// A parsed list reference. `needs_resolve` is set when the owner is a handle.
#[derive(Debug, PartialEq, Eq)]
pub struct ListRef {
    pub actor: String,
    pub rkey: String,
    pub needs_resolve: bool,
}

pub fn parse_list_input(input: &str) -> Result<ListRef> {
    let trimmed = input.trim();
    let (actor, rkey) = if let Some(rest) = trimmed
        .strip_prefix("https://bsky.app/profile/")
        .or_else(|| trimmed.strip_prefix("http://bsky.app/profile/"))
        .or_else(|| trimmed.strip_prefix("https://www.bsky.app/profile/"))
    {
        let mut it = rest.split(['/', '?', '#']);
        let actor = it.next().unwrap_or_default();
        if it.next() != Some("lists") {
            bail!("Not a Bluesky list URL: \"{input}\"");
        }
        (actor.to_string(), it.next().unwrap_or_default().to_string())
    } else if let Some(rest) = trimmed.strip_prefix("at://") {
        let mut it = rest.split('/');
        let actor = it.next().unwrap_or_default();
        if it.next() != Some("app.bsky.graph.list") {
            bail!("Not an at:// list URI: \"{input}\"");
        }
        (actor.to_string(), it.next().unwrap_or_default().to_string())
    } else {
        bail!("Not a Bluesky list URL or at:// list URI: \"{input}\"");
    };
    if actor.is_empty() || rkey.is_empty() {
        bail!("List reference is missing its owner or record key: \"{input}\"");
    }
    Ok(ListRef {
        needs_resolve: !actor.starts_with("did:"),
        actor,
        rkey,
    })
}

#[derive(Deserialize)]
struct ResolveHandle {
    did: String,
}

#[derive(Deserialize)]
struct ProfileView {
    did: String,
    handle: String,
}

#[derive(Deserialize)]
struct GetList {
    #[serde(default)]
    items: Vec<ListItem>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
struct ListItem {
    subject: Subject,
}

#[derive(Deserialize)]
struct Subject {
    did: String,
}

pub async fn resolve_handle(http: &reqwest::Client, api: &str, handle: &str) -> Result<String> {
    let body: ResolveHandle = public_query(
        http,
        api,
        resolve_handle::NSID,
        &json!({ "handle": handle }),
    )
    .await
    .with_context(|| format!("Could not resolve handle \"{handle}\""))?;
    Ok(body.did)
}

/// The `at://` URI of the list record, resolving a handle owner if needed.
pub async fn resolve_list_uri(http: &reqwest::Client, api: &str, input: &str) -> Result<String> {
    let parsed = parse_list_input(input)?;
    let did = if parsed.needs_resolve {
        resolve_handle(http, api, &parsed.actor).await?
    } else {
        parsed.actor
    };
    Ok(format!("at://{did}/app.bsky.graph.list/{}", parsed.rkey))
}

/// Every member DID of a list, following pagination.
pub async fn fetch_list_members(
    http: &reqwest::Client,
    api: &str,
    list_uri: &str,
) -> Result<Vec<String>> {
    let mut dids = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query = json!({ "list": list_uri, "limit": 100 });
        if let Some(c) = &cursor {
            query["cursor"] = json!(c);
        }
        let page: GetList = public_query(http, api, get_list::NSID, &query)
            .await
            .with_context(|| format!("Could not read list {list_uri}"))?;
        dids.extend(page.items.into_iter().map(|i| i.subject.did));
        match page.cursor {
            Some(c) if !c.is_empty() => cursor = Some(c),
            _ => break,
        }
    }
    Ok(dids)
}

/// DID and handle of an account, from its public profile.
pub async fn lookup_account(
    http: &reqwest::Client,
    api: &str,
    identifier: &str,
) -> Result<(String, String)> {
    let profile: ProfileView = public_query(
        http,
        api,
        get_profile::NSID,
        &json!({ "actor": identifier }),
    )
    .await
    .with_context(|| format!("Could not read the profile of {identifier}"))?;
    Ok((profile.did, profile.handle))
}

/// The DID of a member an operator named by handle or DID. A DID is taken as
/// given; a handle may start with `@`.
pub async fn member_did(http: &reqwest::Client, api: &str, member: &str) -> Result<String> {
    if member.starts_with("did:") {
        return Ok(member.to_string());
    }
    let handle = member.strip_prefix('@').unwrap_or(member);
    if Handle::new(handle.to_string()).is_err() {
        bail!("the member must be given as a handle or DID, not \"{member}\"");
    }
    let did = resolve_handle(http, api, handle).await?;
    if !did.starts_with("did:") {
        bail!("\"{handle}\" did not resolve to a DID");
    }
    Ok(did)
}

/// The account's handle, or `None` when it has no usable one. The public
/// profile is asked first. Not every account has one, so the handle its DID
/// document claims is tried next, and believed only if it resolves back.
pub async fn handle_of(
    http: &reqwest::Client,
    api: &str,
    plc_url: &str,
    did: &str,
) -> Option<String> {
    if let Ok((_, handle)) = lookup_account(http, api, did).await {
        if usable(&handle) {
            return Some(handle);
        }
    }
    let document = did_document(http, did, plc_url).await.ok()?;
    let handle = document
        .also_known_as?
        .into_iter()
        .filter_map(|name| name.strip_prefix("at://").map(str::to_string))
        .find(|name| usable(name))?;
    let resolved = resolve_handle(http, api, &handle).await.ok()?;
    (resolved == did).then_some(handle)
}

fn usable(handle: &str) -> bool {
    handle != "handle.invalid" && Handle::new(handle.to_string()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bsky_app_urls_and_at_uris() {
        let url =
            parse_list_input("https://bsky.app/profile/example.test/lists/3kexamplelist1").unwrap();
        assert_eq!(
            url,
            ListRef {
                actor: "example.test".into(),
                rkey: "3kexamplelist1".into(),
                needs_resolve: true
            }
        );
        let at = parse_list_input("at://did:plc:abc/app.bsky.graph.list/3xyz").unwrap();
        assert_eq!(
            at,
            ListRef {
                actor: "did:plc:abc".into(),
                rkey: "3xyz".into(),
                needs_resolve: false
            }
        );
        assert!(parse_list_input("https://example.com/nope").is_err());
    }

    use crate::atp::test_support::{read_request_target, write_response};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    /// A fake public AppView. Returns its URL and the request targets it saw.
    async fn fake_appview() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let (target, _, _) = read_request_target(&mut stream).await;
                    log.lock().unwrap().push(target.clone());
                    // Items carry only what is read, plus an unreadable extra field.
                    let (status, body) = if target.contains("missing") {
                        ("400 Bad Request", r#"{"error":"InvalidRequest"}"#)
                    } else if target.contains("empty") {
                        ("200 OK", "{}")
                    } else if target.contains("cursor=next") {
                        ("200 OK", r#"{"items":[{"subject":{"did":"did:plc:b"}}]}"#)
                    } else {
                        (
                            "200 OK",
                            r#"{"items":[{"subject":{"did":"did:plc:a","createdAt":7}}],"cursor":"next"}"#,
                        )
                    };
                    write_response(&mut stream, status, body).await;
                });
            }
        });
        (base, seen)
    }

    #[tokio::test]
    async fn a_list_is_read_page_by_page() {
        let (base, seen) = fake_appview().await;
        let dids = fetch_list_members(&reqwest::Client::new(), &base, "at://x")
            .await
            .unwrap();
        assert_eq!(dids, ["did:plc:a", "did:plc:b"]);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].starts_with("/xrpc/app.bsky.graph.getList?"));
        assert!(seen[0].contains("list=at%3A%2F%2Fx") && seen[0].contains("limit=100"));
        assert!(seen[1].contains("cursor=next"));
    }

    #[tokio::test]
    async fn a_reply_without_items_is_an_empty_list() {
        let (base, _) = fake_appview().await;
        let dids = fetch_list_members(&reqwest::Client::new(), &base, "empty")
            .await
            .unwrap();
        assert!(dids.is_empty());
    }

    #[tokio::test]
    async fn a_refused_read_says_what_was_being_read_and_why() {
        let (base, _) = fake_appview().await;
        let err = resolve_handle(&reqwest::Client::new(), &base, "missing.test")
            .await
            .unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "Could not resolve handle \"missing.test\": \
             com.atproto.identity.resolveHandle failed: 400 InvalidRequest"
        );
    }

    #[tokio::test]
    async fn a_member_is_a_did_as_given_or_a_resolved_handle() {
        let http = reqwest::Client::new();
        let nowhere = "http://127.0.0.1:1";
        let did = member_did(&http, nowhere, "did:plc:a").await.unwrap();
        assert_eq!(did, "did:plc:a");
        assert!(member_did(&http, nowhere, "nonsense").await.is_err());
        assert!(member_did(&http, nowhere, "a.test").await.is_err());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (target, ..) = read_request_target(&mut socket).await;
            write_response(&mut socket, "200 OK", r#"{"did":"did:plc:b"}"#).await;
            target
        });
        let did = member_did(&http, &api, "@b.test").await.unwrap();
        assert_eq!(did, "did:plc:b");
        assert!(server
            .await
            .unwrap()
            .ends_with("resolveHandle?handle=b.test"));
    }
}
