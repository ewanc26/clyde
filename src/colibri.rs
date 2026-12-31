//! Colibri AppView and PDS calls. AppView calls go through the account's PDS
//! with `atproto-proxy`, which signs the service auth for us.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

pub const DEFAULT_APPVIEW_DID: &str = "did:web:api.colibri.social#colibri_appview";
pub const MESSAGE_COLLECTION: &str = "social.colibri.beta.message";
pub const REACTION_COLLECTION: &str = "social.colibri.beta.reaction";

#[derive(Debug, Clone)]
pub struct Session {
    /// The Atrium-backed PDS session. `None` only in tests that never reach the network.
    pub client: Option<crate::atp::PdsSession>,
    pub did: String,
    pub pds: String,
    pub appview_did: String,
    /// Set from `COLIBRI_BOT_DRY_RUN`. Writes check it and return `Write::DryRun`.
    pub dry_run: bool,
    /// OAuth modules granted, or `None` in password mode, which ignores them.
    pub modules: Option<crate::oauth::Modules>,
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
    /// Whether every member holds this role from the moment they join.
    pub default: bool,
    /// Namespaced permissions this role grants.
    pub permissions: Vec<String>,
    /// Hierarchy position; higher outranks lower.
    pub position: i64,
    /// Protected roles (the owner role) cannot be edited or removed.
    pub protected: bool,
}

/// One channel permission override: allow/deny lists for a role or a member.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
}

/// A channel's name and current permission overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelInfo {
    pub space: String,
    pub name: String,
    pub overrides: Vec<PermissionOverride>,
}

/// A message as returned by `channel.listMessages`, reduced to what purge needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelMessage {
    pub uri: String,
    pub rkey: String,
    pub author: String,
    pub text: String,
    pub created_at: String,
    pub has_link: bool,
}

/// Signs in and returns the session. OAuth never falls back to a password.
pub async fn login(
    http: &reqwest::Client,
    identifier: &str,
    auth: &crate::oauth::Auth,
    plc_url: &str,
    bsky_api: &str,
    pds_url: Option<&str>,
) -> Result<Session> {
    login_with_appview(
        http,
        identifier,
        auth,
        plc_url,
        bsky_api,
        pds_url,
        DEFAULT_APPVIEW_DID,
        false,
    )
    .await
}

/// [`login`] with the configured AppView and invite, which the OAuth scopes
/// are built from.
#[allow(clippy::too_many_arguments)]
pub async fn login_with_appview(
    http: &reqwest::Client,
    identifier: &str,
    auth: &crate::oauth::Auth,
    plc_url: &str,
    bsky_api: &str,
    pds_url: Option<&str>,
    appview_did: &str,
    invite: bool,
) -> Result<Session> {
    match auth {
        crate::oauth::Auth::Password(password) => {
            let did = if identifier.starts_with("did:") {
                identifier.to_string()
            } else {
                crate::bluesky::resolve_handle(http, bsky_api, identifier).await?
            };
            let pds = match pds_url {
                Some(url) => url.trim_end_matches('/').to_string(),
                None => crate::atp::pds_for(http, &did, plc_url).await?,
            };
            let (client, out) =
                crate::atp::PdsSession::sign_in(http.clone(), &pds, &did, password).await?;
            Ok(Session {
                client: Some(client),
                did: out.did.to_string(),
                pds,
                appview_did: appview_did.into(),
                dry_run: false,
                modules: None,
            })
        }
        crate::oauth::Auth::OAuth(settings) => {
            if pds_url.is_some() {
                bail!("COLIBRI_BOT_PDS_URL cannot be used with COLIBRI_BOT_AUTH=oauth");
            }
            let did = crate::oauth::resolve_bot_did(http, identifier, plc_url, bsky_api).await?;
            let client = crate::atp::PdsSession::sign_in_oauth(
                http.clone(),
                &did,
                settings,
                plc_url,
                appview_did,
                invite,
            )
            .await?;
            let pds = client.pds().to_string();
            Ok(Session {
                client: Some(client),
                did,
                pds,
                appview_did: appview_did.into(),
                dry_run: false,
                modules: Some(settings.modules.clone()),
            })
        }
    }
}

/// The signed-in PDS session.
fn signed_in(s: &Session) -> Result<&crate::atp::PdsSession> {
    s.client
        .as_ref()
        .ok_or_else(|| anyhow!("Not signed in to the PDS"))
}

/// The module a proxied call needs, for the gating backstop. Feature entry
/// points gate first with a friendlier message; this catches the rest.
fn module_for(nsid: &str) -> Option<crate::oauth::Module> {
    use crate::oauth::Module;
    Some(match nsid {
        "social.colibri.beta.polyfill.applyWrites" => Module::Post,
        "social.colibri.beta.community.setMemberRoles" => Module::Roles,
        "social.colibri.beta.community.kick"
        | "social.colibri.beta.community.ban"
        | "social.colibri.beta.community.unban"
        | "social.colibri.beta.community.applyLabel" => Module::Moderation,
        "social.colibri.beta.channel.update" => Module::Lockdown,
        _ => return None,
    })
}

fn check_module(s: &Session, nsid: &str) -> Result<()> {
    if let (Some(modules), Some(module)) = (&s.modules, module_for(nsid)) {
        if !modules.has(module) {
            bail!(
                "{nsid} needs the {} module; add it to COLIBRI_BOT_OAUTH_MODULES, republish the metadata and run `clyde authorize` again",
                module.name()
            );
        }
    }
    // listMessages is supplied by moderation (purge) or starboard.
    if nsid == "social.colibri.beta.channel.listMessages" {
        if let Some(modules) = &s.modules {
            if !modules.has(crate::oauth::Module::Moderation)
                && !modules.has(crate::oauth::Module::Starboard)
            {
                bail!("{nsid} needs the moderation or starboard module; add it to COLIBRI_BOT_OAUTH_MODULES, republish the metadata and run `clyde authorize` again");
            }
        }
    }
    // listModerationLog is supplied by greetings or moderation.
    if nsid == "social.colibri.beta.community.listModerationLog" {
        if let Some(modules) = &s.modules {
            if !modules.has(crate::oauth::Module::Greetings)
                && !modules.has(crate::oauth::Module::Moderation)
            {
                bail!("{nsid} needs the greetings or moderation module");
            }
        }
    }
    Ok(())
}

/// A query on the account's own PDS.
pub async fn pds_get(
    _http: &reqwest::Client,
    s: &Session,
    nsid: &str,
    query: &[(&str, String)],
) -> Result<Value> {
    check_module(s, nsid)?;
    signed_in(s)?.query(nsid, &query_value(query), None).await
}

/// A call to the Colibri AppView, proxied through the account's PDS.
pub async fn appview_get(
    _http: &reqwest::Client,
    s: &Session,
    nsid: &str,
    query: &[(&str, String)],
) -> Result<Value> {
    check_module(s, nsid)?;
    signed_in(s)?
        .query(nsid, &query_value(query), Some(&s.appview_did))
        .await
}

pub async fn appview_post(
    _http: &reqwest::Client,
    s: &Session,
    nsid: &str,
    body: &Value,
) -> Result<Value> {
    check_module(s, nsid)?;
    signed_in(s)?
        .procedure(nsid, body, Some(&s.appview_did))
        .await
}

/// A procedure on the PDS itself (no proxy header), such as a repo write.
pub async fn pds_post(
    _http: &reqwest::Client,
    s: &Session,
    nsid: &str,
    body: &Value,
) -> Result<Value> {
    check_module(s, nsid)?;
    signed_in(s)?.procedure(nsid, body, None).await
}

/// Query pairs as a JSON object, which the transport sends as the query string.
/// Keys must be unique: a repeated key would keep only its last value.
fn query_value(query: &[(&str, String)]) -> Value {
    debug_assert!(
        {
            let mut keys: Vec<_> = query.iter().map(|(k, _)| *k).collect();
            keys.sort_unstable();
            keys.windows(2).all(|w| w[0] != w[1])
        },
        "query keys must be unique"
    );
    Value::Object(
        query
            .iter()
            .map(|(k, v)| ((*k).to_string(), Value::String(v.clone())))
            .collect(),
    )
}

/// Every member of a space, following pagination.
pub async fn list_members(http: &reqwest::Client, s: &Session, space: &str) -> Result<Vec<Member>> {
    let mut members = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query = vec![
            ("community", space.to_string()),
            ("limit", "100".to_string()),
        ];
        if let Some(c) = &cursor {
            query.push(("cursor", c.clone()));
        }
        let page =
            appview_get(http, s, "social.colibri.beta.community.listMembers", &query).await?;
        for m in page["members"].as_array().into_iter().flatten() {
            let did = m["subject"]
                .as_str()
                .or_else(|| m["actor"]["did"].as_str())
                .unwrap_or_default()
                .to_string();
            if did.is_empty() {
                continue;
            }
            let roles = m["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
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
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.community.listRoles",
        &[("community", space.to_string())],
    )
    .await?;
    Ok(page["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Role {
                rkey: r["rkey"].as_str()?.to_string(),
                name: r["name"].as_str()?.to_string(),
                default: r["default"].as_bool().unwrap_or(false),
                permissions: r["permissions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                position: r["position"].as_i64().unwrap_or(0),
                protected: r["protected"].as_bool().unwrap_or(false),
            })
        })
        .collect())
}

/// A next-generation TID record key, scoped to this process: base32-sortable,
/// 13 characters, never repeating even when two are made in the same microsecond.
pub fn next_tid() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0);
    let mut prev = LAST.load(Ordering::SeqCst);
    let micros = loop {
        let next = if now <= prev {
            prev.saturating_add(1)
        } else {
            now
        };
        match LAST.compare_exchange(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break next,
            Err(actual) => prev = actual,
        }
    };
    let mut value = micros << 10;
    let alphabet = b"234567abcdefghijklmnopqrstuvwxyz";
    let mut out = [b'2'; 13];
    for slot in out.iter_mut().rev() {
        *slot = alphabet[(value & 31) as usize];
        value >>= 5;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The at-uri of a message in a channel's space.
pub fn message_uri(channel: &str, author_did: &str, rkey: &str) -> String {
    format!(
        "{}/{}/{}/{}",
        channel.trim_end_matches('/'),
        author_did,
        MESSAGE_COLLECTION,
        rkey
    )
}

/// Where a message lives, read out of its Colibri message at-uri.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageTarget {
    pub channel: String,
    pub uri: String,
    pub author: String,
    pub rkey: String,
}

/// Parses a Colibri message at-uri:
/// `at:space/<did>/<channel collection>/<channel rkey>/<author did>/social.colibri.beta.message/<rkey>`.
pub fn parse_message_uri(uri: &str) -> Option<MessageTarget> {
    let parts: Vec<&str> = uri.split('/').collect();
    let n = parts.len();
    if n < 7
        || parts[n - 2] != MESSAGE_COLLECTION
        || !parts[n - 3].starts_with("did:")
        || parts[n - 1].is_empty()
    {
        return None;
    }
    let channel = parts[..n - 3].join("/");
    if !channel.starts_with("at:space/") {
        return None;
    }
    Some(MessageTarget {
        channel,
        uri: uri.to_string(),
        author: parts[n - 3].to_string(),
        rkey: parts[n - 1].to_string(),
    })
}

/// A message clyde posted, with its record key and URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedMessage {
    pub rkey: String,
    pub uri: String,
    pub write: Write,
    /// False when no reply came, so the message may or may not exist.
    pub confirmed: bool,
}

/// Posts a text message to a channel (space-ref) and returns its rkey and URI.
/// Honours the dry-run flag; in a dry run the rkey is still generated.
pub async fn post_message_ref(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    text: &str,
) -> Result<PostedMessage> {
    post_message_ref_with_facets(http, s, channel, text, &[]).await
}

/// Posts a text message with optional rich-text facets, returning its rkey and URI.
/// Honours the dry-run flag; in a dry run the rkey is still generated.
pub async fn post_message_ref_with_facets(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    text: &str,
    facets: &[Value],
) -> Result<PostedMessage> {
    let rkey = next_tid();
    let expected_uri = message_uri(channel, &s.did, &rkey);
    if s.dry_run {
        return Ok(PostedMessage {
            rkey,
            uri: expected_uri,
            write: Write::DryRun,
            confirmed: false,
        });
    }
    let mut value = json!({
        "$type": MESSAGE_COLLECTION,
        "text": text,
        "createdAt": crate::time::now_iso(),
    });
    if !facets.is_empty() {
        value["facets"] = json!(facets);
    }
    let body = json!({
        "space": channel,
        "writes": [{
            "$type": "social.colibri.beta.polyfill.applyWrites#create",
            "collection": MESSAGE_COLLECTION,
            "rkey": rkey.clone(),
            "value": value,
        }],
    });
    let reply = match appview_post(http, s, "social.colibri.beta.polyfill.applyWrites", &body).await
    {
        Ok(reply) => reply,
        // The record key is ours, so the message can be tracked either way.
        // Reporting a failure would invite a retry, which could post it twice.
        Err(e) if crate::atp::may_have_happened(&e) => {
            eprintln!("[clyde] {e}; the message may have been posted, so it counts as sent");
            Value::Null
        }
        Err(e) => return Err(e),
    };
    let confirmed = !reply.is_null();
    let uri = reply["results"][0]["uri"]
        .as_str()
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .unwrap_or(expected_uri);
    Ok(PostedMessage {
        rkey,
        uri,
        write: Write::Applied,
        confirmed,
    })
}

/// Posts a text message to a channel (space-ref). Honours the dry-run flag.
pub async fn post_message(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    text: &str,
) -> Result<Write> {
    Ok(post_message_ref(http, s, channel, text).await?.write)
}

/// Posts a text message with optional rich-text facets. Honours the dry-run flag.
pub async fn post_message_with_facets(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    text: &str,
    facets: &[Value],
) -> Result<Write> {
    Ok(post_message_ref_with_facets(http, s, channel, text, facets)
        .await?
        .write)
}

/// Adds clyde's reaction to a message. Honours the dry-run flag.
pub async fn add_reaction(
    http: &reqwest::Client,
    s: &Session,
    target: &MessageTarget,
    emoji: &str,
) -> Result<Write> {
    if emoji.trim().is_empty() || emoji.chars().count() > 64 {
        bail!("reaction emoji must be 1 to 64 characters");
    }
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let body = json!({
        "space": target.channel,
        "writes": [{
            "$type": "social.colibri.beta.polyfill.applyWrites#create",
            "collection": REACTION_COLLECTION,
            "rkey": next_tid(),
            "value": {
                "$type": REACTION_COLLECTION,
                "emoji": emoji,
                "target": { "did": target.author, "rkey": target.rkey },
                "uri": target.uri,
            },
        }],
    });
    appview_post(http, s, "social.colibri.beta.polyfill.applyWrites", &body).await?;
    Ok(Write::Applied)
}

/// Counts reactions with `emoji` on a message using the AppView's aggregated view.
pub async fn reaction_count(
    http: &reqwest::Client,
    s: &Session,
    target: &MessageTarget,
    emoji: &str,
) -> Result<u64> {
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.channel.listReactions",
        &[
            ("channel", target.channel.clone()),
            ("messageAuthor", target.author.clone()),
            ("messageRkey", target.rkey.clone()),
            ("emoji", emoji.to_string()),
        ],
    )
    .await?;
    Ok(reaction_count_from_value(&page, emoji))
}

/// True when the community's moderation log has a `ban` of this DID at or after `since_secs` (Unix seconds).
pub async fn recent_ban(
    http: &reqwest::Client,
    s: &Session,
    community: &str,
    did: &str,
    since_secs: i64,
) -> Result<bool> {
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.community.listModerationLog",
        &[
            ("community", community.to_string()),
            ("limit", "50".to_string()),
        ],
    )
    .await?;
    Ok(page["entries"].as_array().into_iter().flatten().any(|e| {
        e["action"].as_str() == Some("ban")
            && e["subject"]["did"].as_str() == Some(did)
            && e["createdAt"]
                .as_str()
                .and_then(crate::time::parse_iso_secs)
                .is_some_and(|t| t >= since_secs)
    }))
}

/// Votes for `emoji` on a message: the reaction count, not counting the bot's own starting reaction.
pub async fn reaction_votes(
    http: &reqwest::Client,
    s: &Session,
    target: &MessageTarget,
    emoji: &str,
    bot_did: &str,
) -> Result<u64> {
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.channel.listReactions",
        &[
            ("channel", target.channel.clone()),
            ("messageAuthor", target.author.clone()),
            ("messageRkey", target.rkey.clone()),
            ("emoji", emoji.to_string()),
        ],
    )
    .await?;
    Ok(reaction_votes_from_value(&page, emoji, bot_did))
}

/// Reads the votes out of a `listReactions` response, leaving out the bot's own reaction.
pub fn reaction_votes_from_value(value: &Value, emoji: &str, bot_did: &str) -> u64 {
    value["reactions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["emoji"].as_str() == Some(emoji))
        .map(|r| {
            let count = r["count"].as_u64().unwrap_or(0);
            let bot_reacted = r["reactors"]
                .as_array()
                .is_some_and(|dids| dids.iter().any(|d| d.as_str() == Some(bot_did)));
            count.saturating_sub(u64::from(bot_reacted))
        })
        .sum()
}

/// Reads the matching count out of a `listReactions` response.
pub fn reaction_count_from_value(value: &Value, emoji: &str) -> u64 {
    value["reactions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["emoji"].as_str() == Some(emoji))
        .map(|r| {
            r["count"]
                .as_u64()
                .or_else(|| r["reactorDids"].as_array().map(|dids| dids.len() as u64))
                .unwrap_or(0)
        })
        .sum()
}

/// Reads a message's text from its channel, for when the bot did not see it.
pub async fn message_text(
    http: &reqwest::Client,
    s: &Session,
    target: &MessageTarget,
) -> Result<String> {
    // `around` centres the page on the record key.
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.channel.listMessages",
        &[
            ("channel", target.channel.clone()),
            ("around", target.rkey.clone()),
            ("limit", "10".to_string()),
        ],
    )
    .await?;
    message_text_from_value(&page, target)
        .ok_or_else(|| anyhow!("the AppView did not return message {}", target.uri))
}

/// Picks the target's text out of a `channel.listMessages` page. A missing,
/// deleted or hidden message leaves its neighbours in the page, so both the
/// author and the record key must match. Keys are only unique per author.
pub fn message_text_from_value(value: &Value, target: &MessageTarget) -> Option<String> {
    value["messages"].as_array()?.iter().find_map(|m| {
        let found = parse_message_uri(m["uri"].as_str()?)?;
        if found.author != target.author || found.rkey != target.rkey {
            return None;
        }
        m["text"].as_str().map(str::to_string)
    })
}

/// Edits one of clyde's own messages. Honours the dry-run flag.
pub async fn update_message(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    rkey: &str,
    text: &str,
    created_at: &str,
) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let body = json!({
        "space": channel,
        "writes": [{
            "$type": "social.colibri.beta.polyfill.applyWrites#update",
            "collection": MESSAGE_COLLECTION,
            "rkey": rkey,
            "value": {
                "$type": MESSAGE_COLLECTION,
                "text": text,
                "createdAt": created_at,
            },
        }],
    });
    appview_post(http, s, "social.colibri.beta.polyfill.applyWrites", &body).await?;
    Ok(Write::Applied)
}

/// Deletes one of clyde's own messages. Honours the dry-run flag.
pub async fn delete_message(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    rkey: &str,
) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let body = json!({
        "space": channel,
        "writes": [{
            "$type": "social.colibri.beta.polyfill.applyWrites#delete",
            "collection": MESSAGE_COLLECTION,
            "rkey": rkey,
        }],
    });
    appview_post(http, s, "social.colibri.beta.polyfill.applyWrites", &body).await?;
    Ok(Write::Applied)
}

/// Hides a message by applying the AppView's `hidden` moderation label to it.
pub async fn hide_message(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    target: &MessageTarget,
    reason: Option<&str>,
) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    let mut body = json!({
        "space": channel,
        "subject": {
            "did": target.author,
            "collection": MESSAGE_COLLECTION,
            "rkey": target.rkey,
        },
        "val": "hidden",
    });
    if let Some(reason) = reason.filter(|r| !r.trim().is_empty()) {
        body["reason"] = json!(reason);
    }
    appview_post(http, s, "social.colibri.beta.community.applyLabel", &body).await?;
    Ok(Write::Applied)
}

pub async fn set_member_roles(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
    did: &str,
    roles: &[String],
) -> Result<Write> {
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
pub async fn kick(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
    subject: &str,
    reason: Option<&str>,
) -> Result<Write> {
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
pub async fn ban(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
    subject: &str,
    reason: Option<&str>,
    hide_messages: bool,
) -> Result<Write> {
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
pub async fn unban(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
    subject: &str,
    reason: Option<&str>,
) -> Result<Write> {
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
pub async fn text_channels(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
) -> Result<Vec<String>> {
    Ok(text_channels_with_names(http, s, space).await?.0)
}

/// The space-refs and names of a community's text channels.
pub async fn text_channels_with_names(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
) -> Result<(Vec<String>, HashMap<String, String>)> {
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.community.listChannels",
        &[("community", space.to_string())],
    )
    .await?;
    Ok(parse_text_channels(&page))
}

/// Reads the text channels and their names out of a `community.listChannels` response.
pub fn parse_text_channels(value: &Value) -> (Vec<String>, HashMap<String, String>) {
    let mut channels = Vec::new();
    let mut names = HashMap::new();
    for channel in value["channels"].as_array().into_iter().flatten() {
        if channel["type"].as_str() != Some("social.colibri.beta.channel.text") {
            continue;
        }
        let Some(space) = channel["space"].as_str() else {
            continue;
        };
        channels.push(space.to_string());
        if let Some(name) = channel["name"].as_str().filter(|name| !name.is_empty()) {
            names.insert(space.to_string(), name.to_string());
        }
    }
    (channels, names)
}

/// Reads one channel's name and current permission overrides.
pub async fn get_channel(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
) -> Result<ChannelInfo> {
    let reply = appview_get(
        http,
        s,
        "social.colibri.beta.channel.getChannel",
        &[("channel", channel.to_string())],
    )
    .await?;
    let view = &reply["channel"];
    let overrides = match view.get("permissionOverrides") {
        Some(value) if !value.is_null() => serde_json::from_value(value.clone())
            .context("invalid permissionOverrides returned by getChannel")?,
        _ => Vec::new(),
    };
    Ok(ChannelInfo {
        space: view["space"].as_str().unwrap_or(channel).to_string(),
        name: view["name"].as_str().unwrap_or_default().to_string(),
        overrides,
    })
}

/// Replaces a channel's permission overrides. Honours the dry-run flag.
pub async fn update_channel_overrides(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    overrides: &[PermissionOverride],
) -> Result<Write> {
    if s.dry_run {
        return Ok(Write::DryRun);
    }
    appview_post(
        http,
        s,
        "social.colibri.beta.channel.update",
        &json!({ "channel": channel, "permissionOverrides": overrides }),
    )
    .await?;
    Ok(Write::Applied)
}

/// One page of a channel's newest messages, up to `limit` (1 to 100).
pub async fn list_messages(
    http: &reqwest::Client,
    s: &Session,
    channel: &str,
    limit: u64,
) -> Result<Vec<ChannelMessage>> {
    let page = appview_get(
        http,
        s,
        "social.colibri.beta.channel.listMessages",
        &[
            ("channel", channel.to_string()),
            ("limit", limit.to_string()),
        ],
    )
    .await?;
    Ok(parse_messages(&page))
}

/// Reads messages out of a `channel.listMessages` response.
pub fn parse_messages(value: &Value) -> Vec<ChannelMessage> {
    value["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let rkey = m["rkey"].as_str()?.to_string();
            let author = m["author"]["did"]
                .as_str()
                .or_else(|| m["author"].as_str())?
                .to_string();
            if rkey.is_empty() || author.is_empty() {
                return None;
            }
            let text = m["text"].as_str().unwrap_or_default().to_string();
            let uri = m["uri"].as_str().unwrap_or_default().to_string();
            let created_at = m["createdAt"].as_str().unwrap_or_default().to_string();
            let has_link = message_has_link(&text, m.get("facets"));
            Some(ChannelMessage {
                uri,
                rkey,
                author,
                text,
                created_at,
                has_link,
            })
        })
        .collect()
}

/// Whether a message contains a link, either in its text or in a link facet.
fn message_has_link(text: &str, facets: Option<&Value>) -> bool {
    if text.contains("http://") || text.contains("https://") {
        return true;
    }
    facets
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|facet| {
            facet["features"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|feature| {
                    feature["$type"]
                        .as_str()
                        .is_some_and(|kind| kind.ends_with("#link"))
                        || feature
                            .get("uri")
                            .and_then(Value::as_str)
                            .is_some_and(|uri| !uri.is_empty())
                })
        })
}

/// Joins a space with an invite code.
pub async fn join(
    http: &reqwest::Client,
    s: &Session,
    space: &str,
    invitation: &str,
) -> Result<Write> {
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
    let (did, code) = path
        .split_once('/')
        .context("Invite link is missing its code")?;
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
    reply["token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("getServiceAuth returned no token"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;
    use tokio::net::TcpListener;

    /// A listener that counts connections, answering each with a 500.
    async fn counting_server() -> (String, tokio::task::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let mut hits = 0;
            while let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(400), listener.accept()).await
            {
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
        Session {
            client: None,
            did: "did:plc:bot".into(),
            pds,
            appview_did: DEFAULT_APPVIEW_DID.into(),
            dry_run,
            modules: None,
        }
    }

    #[tokio::test]
    async fn dry_run_sends_no_role_write() {
        let (url, server) = counting_server().await;
        let http = reqwest::Client::new();
        let result = set_member_roles(
            &http,
            &session(url, true),
            "did:plc:space",
            "did:plc:m",
            &["r".into()],
        )
        .await;
        assert_eq!(result.unwrap(), Write::DryRun);
        assert_eq!(
            server.await.unwrap(),
            0,
            "a dry run must not contact the server"
        );
    }

    #[tokio::test]
    async fn dry_run_sends_no_moderation_write() {
        let (url, server) = counting_server().await;
        let http = reqwest::Client::new();
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";
        let target = MessageTarget {
            channel: channel.into(),
            uri: message_uri(channel, "did:plc:a", "3k"),
            author: "did:plc:a".into(),
            rkey: "3k".into(),
        };
        let s = session(url, true);
        assert_eq!(
            hide_message(&http, &s, channel, &target, None)
                .await
                .unwrap(),
            Write::DryRun
        );
        assert_eq!(
            update_channel_overrides(&http, &s, channel, &[])
                .await
                .unwrap(),
            Write::DryRun
        );
        assert_eq!(
            server.await.unwrap(),
            0,
            "a dry run must not contact the server"
        );
    }

    #[test]
    fn parse_text_channels_keeps_text_refs_and_names() {
        let page = json!({
            "channels": [
                { "space": "at:space/s/text/1", "type": "social.colibri.beta.channel.text", "name": "general" },
                { "space": "at:space/s/voice/2", "type": "social.colibri.beta.channel.voice", "name": "lounge" },
                { "space": "at:space/s/text/3", "type": "social.colibri.beta.channel.text", "name": "" }
            ]
        });
        let (refs, names) = parse_text_channels(&page);
        assert_eq!(
            refs,
            vec![
                "at:space/s/text/1".to_string(),
                "at:space/s/text/3".to_string()
            ]
        );
        assert_eq!(
            names.get("at:space/s/text/1").map(String::as_str),
            Some("general")
        );
        assert!(!names.contains_key("at:space/s/voice/2"));
        assert!(!names.contains_key("at:space/s/text/3"));
    }

    #[test]
    fn parse_messages_reads_authors_and_links() {
        let page = json!({
            "messages": [
                { "uri": "at:space/x", "rkey": "3n4a", "author": { "did": "did:plc:a" }, "text": "see https://example.test", "createdAt": "2026-12-19T20:00:00Z" },
                { "uri": "at:space/y", "rkey": "3n4b", "author": { "did": "did:plc:b" }, "text": "click", "createdAt": "2026-12-19T20:01:00Z", "facets": [{ "features": [{ "$type": "social.colibri.beta.richtext.facet#link", "uri": "https://example.test" }] }] },
                { "uri": "at:space/z", "rkey": "3n4c", "author": { "did": "did:plc:c" }, "text": "plain", "createdAt": "2026-12-19T20:02:00Z", "facets": [] }
            ]
        });
        let messages = parse_messages(&page);
        assert_eq!(messages.len(), 3);
        assert!(messages[0].has_link && messages[1].has_link && !messages[2].has_link);
        assert_eq!(messages[1].author, "did:plc:b");
        assert_eq!(messages[1].rkey, "3n4b");
    }

    #[test]
    fn tids_are_base32_sortable_and_unique() {
        let a = next_tid();
        let b = next_tid();
        assert_eq!(a.len(), 13);
        assert!(a
            .chars()
            .all(|c| "234567abcdefghijklmnopqrstuvwxyz".contains(c)));
        assert_ne!(a, b);
        assert!("234567abcdefghij".contains(a.chars().next().unwrap()));
        assert!(a < b, "successive tids sort in creation order: {a} vs {b}");
    }

    #[test]
    fn message_uris_round_trip() {
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";
        let uri = message_uri(channel, "did:plc:a", "3n4msg");
        assert_eq!(
            uri,
            format!("{channel}/did:plc:a/social.colibri.beta.message/3n4msg")
        );
        let target = parse_message_uri(&uri).unwrap();
        assert_eq!(target.channel, channel);
        assert_eq!(target.author, "did:plc:a");
        assert_eq!(target.rkey, "3n4msg");
        assert_eq!(target.uri, uri);
        assert!(parse_message_uri("at://did:plc:a/social.colibri.beta.message/3k").is_none());
        assert!(
            parse_message_uri(&format!("{channel}/did:plc:a/other.collection/3n4msg")).is_none()
        );
    }

    #[tokio::test]
    async fn dry_run_post_and_reaction_send_nothing() {
        let (url, server) = counting_server().await;
        let http = reqwest::Client::new();
        let s = session(url, true);
        let posted = post_message_ref(
            &http,
            &s,
            "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a",
            "hi",
        )
        .await
        .unwrap();
        assert_eq!(posted.write, Write::DryRun);
        let facets = [
            json!({ "index": { "byteStart": 0, "byteEnd": 2 }, "features": [{ "$type": "social.colibri.beta.richtext.facet#bold" }] }),
        ];
        assert_eq!(
            post_message_with_facets(
                &http,
                &s,
                "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a",
                "hi",
                &facets
            )
            .await
            .unwrap(),
            Write::DryRun
        );
        assert_eq!(posted.rkey.len(), 13);
        assert!(posted.uri.ends_with(&format!(
            "/did:plc:bot/social.colibri.beta.message/{}",
            posted.rkey
        )));
        let target = parse_message_uri(&posted.uri).unwrap();
        assert_eq!(
            add_reaction(&http, &s, &target, "👍").await.unwrap(),
            Write::DryRun
        );
        assert_eq!(
            update_message(
                &http,
                &s,
                &target.channel,
                &posted.rkey,
                "updated",
                "2026-12-19T20:00:00Z"
            )
            .await
            .unwrap(),
            Write::DryRun
        );
        assert_eq!(
            delete_message(&http, &s, &target.channel, &posted.rkey)
                .await
                .unwrap(),
            Write::DryRun
        );
        assert_eq!(
            server.await.unwrap(),
            0,
            "a dry run must not contact the server"
        );
    }

    #[test]
    fn reaction_count_sums_only_the_wanted_emoji() {
        let page = json!({
            "reactions": [
                { "emoji": "⭐", "count": 4, "reactorDids": ["did:plc:a", "did:plc:b", "did:plc:c", "did:plc:d"] },
                { "emoji": "👍", "count": 9 },
                { "emoji": "⭐", "reactorDids": ["did:plc:e"] }
            ]
        });
        assert_eq!(reaction_count_from_value(&page, "⭐"), 5);
        assert_eq!(reaction_count_from_value(&page, "👍"), 9);
        assert_eq!(reaction_count_from_value(&page, "🌟"), 0);
    }

    #[tokio::test]
    async fn live_session_sends_the_role_write() {
        let (base, seen) = crate::atp::test_support::fake_pds().await;
        let client = crate::atp::test_support::signed_in(&base).await;
        let session = Session {
            client: Some(client),
            did: "did:plc:bot".into(),
            pds: base,
            appview_did: DEFAULT_APPVIEW_DID.into(),
            dry_run: false,
            modules: None,
        };
        let result = set_member_roles(
            &reqwest::Client::new(),
            &session,
            "did:plc:space",
            "did:plc:m",
            &["r".into()],
        )
        .await;
        assert!(
            result.is_err(),
            "the fake PDS answers 404, so the write fails"
        );
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|r| r.path.contains("setMemberRoles")),
            "a live session must reach the server"
        );
    }

    #[test]
    fn message_text_takes_only_the_target_from_the_page() {
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";
        let target = parse_message_uri(&message_uri(channel, "did:plc:a", "3n4msg")).unwrap();
        let view = |author: &str, rkey: &str, text: &str| {
            json!({
                "uri": message_uri(channel, author, rkey),
                "rkey": rkey,
                "author": {"did": author},
                "text": text,
            })
        };
        let neighbours = [
            view("did:plc:a", "3n4new", "newer"),
            view("did:plc:b", "3n4msg", "same key, other author"),
        ];
        let without = json!({ "messages": neighbours });
        assert_eq!(message_text_from_value(&without, &target), None);
        let with = json!({"messages": [
            neighbours[0],
            neighbours[1],
            view("did:plc:a", "3n4msg", "wanted"),
        ]});
        assert_eq!(
            message_text_from_value(&with, &target).as_deref(),
            Some("wanted")
        );
    }

    #[tokio::test]
    async fn an_uncached_message_is_read_from_its_channel() {
        let (base, seen) = crate::atp::test_support::fake_pds().await;
        let session = Session {
            client: Some(crate::atp::test_support::signed_in(&base).await),
            did: "did:plc:bot".into(),
            pds: base,
            appview_did: DEFAULT_APPVIEW_DID.into(),
            dry_run: false,
            modules: None,
        };
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";
        let target = parse_message_uri(&message_uri(channel, "did:plc:a", "3n4msg")).unwrap();
        let text = message_text(&reqwest::Client::new(), &session, &target)
            .await
            .unwrap();
        assert_eq!(text, "starred");
        assert!(seen.lock().unwrap().iter().any(|r| {
            r.path.contains("social.colibri.beta.channel.listMessages")
                && r.query.contains("around=3n4msg")
                && r.query.contains("channel=at%3Aspace%2F")
        }));
    }
}

#[cfg(test)]
mod vote_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn votes_leave_out_the_bots_own_reaction() {
        let page = json!({"reactions": [
            {"emoji": "👍", "count": 3, "reactors": ["did:plc:bot", "did:plc:a", "did:plc:b"]},
            {"emoji": "👎", "count": 1, "reactors": ["did:plc:bot"]},
        ]});
        assert_eq!(reaction_votes_from_value(&page, "👍", "did:plc:bot"), 2);
        assert_eq!(reaction_votes_from_value(&page, "👎", "did:plc:bot"), 0);
        assert_eq!(reaction_votes_from_value(&page, "⭐", "did:plc:bot"), 0);
    }

    #[tokio::test]
    async fn an_unanswered_post_counts_as_sent() {
        let base = crate::atp::test_support::silent_pds().await;
        let limit = std::time::Duration::from_millis(500);
        let http = reqwest::Client::builder().timeout(limit).build().unwrap();
        let (client, _) = crate::atp::PdsSession::sign_in(http.clone(), &base, "bot.test", "pw")
            .await
            .unwrap();
        let s = Session {
            client: Some(client),
            did: "did:plc:test".into(),
            pds: base,
            appview_did: DEFAULT_APPVIEW_DID.into(),
            dry_run: false,
            modules: None,
        };
        let channel = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a";
        let posted = post_message_ref(&http, &s, channel, "hello").await.unwrap();
        assert_eq!(posted.write, Write::Applied);
        assert!(!posted.confirmed);
        assert!(posted.uri.ends_with(&posted.rkey), "{}", posted.uri);
    }
}
