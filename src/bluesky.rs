//! Public Bluesky reads: list membership and profile lookups. No sign-in.

use anyhow::{bail, Context, Result};
use serde::Deserialize;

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
    let body: ResolveHandle = http
        .get(format!("{api}/xrpc/com.atproto.identity.resolveHandle"))
        .query(&[("handle", handle)])
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("Could not resolve handle \"{handle}\""))?
        .json()
        .await?;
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
        let mut query = vec![("list", list_uri.to_string()), ("limit", "100".to_string())];
        if let Some(c) = &cursor {
            query.push(("cursor", c.clone()));
        }
        let page: GetList = http
            .get(format!("{api}/xrpc/app.bsky.graph.getList"))
            .query(&query)
            .send()
            .await?
            .error_for_status()
            .with_context(|| format!("Could not read list {list_uri}"))?
            .json()
            .await?;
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
    let profile: ProfileView = http
        .get(format!("{api}/xrpc/app.bsky.actor.getProfile"))
        .query(&[("actor", identifier)])
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("Could not read the profile of {identifier}"))?
        .json()
        .await?;
    Ok((profile.did, profile.handle))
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
}
