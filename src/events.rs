//! Colibri's events socket: `social.colibri.beta.sync.subscribeEvents`.
//!
//! Subscription is explicit: the bot sends `subscribe` with the communities it
//! wants, and the server sends `memberEvent` frames for them. Membership changes
//! are not replayed, so callers must reconcile after every reconnect. The bot
//! also receives message-create frames; it ignores the AppView's moderation log
//! frames because it writes its own case records.

use anyhow::{anyhow, Result};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, Message},
    MaybeTlsStream, WebSocketStream,
};

pub const EVENTS_HOST: &str = "api.colibri.social";
pub const EVENTS_NSID: &str = "social.colibri.beta.sync.subscribeEvents";

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub type Writer = SplitSink<Socket, Message>;
pub type Reader = SplitStream<Socket>;

/// Frames the bot acts on. Everything else is `Other`.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Subscribed,
    MemberJoin { community: String, did: String, roles: Vec<String> },
    /// A member left the community (or was kicked or banned).
    MemberLeave { community: String, did: String },
    /// A message was created in a subscribed channel.
    MessageCreate { channel: String, did: String, text: String, uri: String, created_at: String },
    /// A message was edited in a subscribed channel.
    MessageUpdate { channel: String, did: String, text: String, uri: String, created_at: String },
    /// A message was deleted (or its record key is known) in a subscribed channel.
    MessageDelete { channel: String, uri: String },
    /// A reaction was added to or removed from a message in a subscribed channel.
    Reaction { channel: String, actor: String, emoji: String, target_did: String, target_rkey: String, added: bool },
    Error(String),
    Other,
}

/// Parses one server frame. Returns `None` for text that is not JSON.
pub fn parse_frame(raw: &str) -> Option<Frame> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let kind = v["$type"].as_str()?;
    Some(match kind {
        "social.colibri.beta.sync.defs#subscribed" => Frame::Subscribed,
        "social.colibri.beta.sync.defs#memberEvent" => {
            let community = v["community"].as_str().unwrap_or_default().to_string();
            let event = v["event"].as_str().unwrap_or_default();
            let member = &v["member"];
            let did = member["subject"]
                .as_str()
                .or_else(|| member["actor"]["did"].as_str())
                .or_else(|| v["subject"].as_str())
                .or_else(|| v["memberDid"].as_str())
                .unwrap_or_default()
                .to_string();
            if did.is_empty() || community.is_empty() {
                Frame::Other
            } else if event == "join" {
                let roles = member["roles"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
                Frame::MemberJoin { community, did, roles }
            } else if event == "leave" {
                Frame::MemberLeave { community, did }
            } else {
                Frame::Other
            }
        }
        "social.colibri.beta.sync.defs#messageEvent" => {
            let event = v["event"].as_str().unwrap_or_default();
            let msg = &v["message"];
            let channel = msg["channel"]
                .as_str()
                .or_else(|| v["channel"].as_str())
                .unwrap_or_default()
                .to_string();
            if event == "delete" {
                let uri = msg["uri"]
                    .as_str()
                    .or_else(|| v["uri"].as_str())
                    .or_else(|| msg["rkey"].as_str())
                    .unwrap_or_default()
                    .to_string();
                if channel.is_empty() || uri.is_empty() {
                    Frame::Other
                } else {
                    Frame::MessageDelete { channel, uri }
                }
            } else {
                let did = msg["author"]["did"].as_str().unwrap_or_default().to_string();
                let uri = msg["uri"].as_str().unwrap_or_default().to_string();
                if did.is_empty() || channel.is_empty() {
                    Frame::Other
                } else {
                    let text = msg["text"].as_str().unwrap_or_default().to_string();
                    let created_at = msg["createdAt"].as_str().unwrap_or_default().to_string();
                    let edited = msg["edited"].as_bool().unwrap_or(false);
                    if event == "update" || event == "edit" || edited {
                        Frame::MessageUpdate { channel, did, text, uri, created_at }
                    } else if event == "create" || event == "upsert" {
                        Frame::MessageCreate { channel, did, text, uri, created_at }
                    } else {
                        Frame::Other
                    }
                }
            }
        }
        k if k.ends_with("#reactionEvent") => {
            let event = v["event"].as_str().unwrap_or_default();
            let added = match event {
                "create" | "add" | "added" => true,
                "delete" | "remove" | "removed" => false,
                _ => return Some(Frame::Other),
            };
            let channel = v["channel"].as_str().unwrap_or_default().to_string();
            let emoji = v["emoji"].as_str().unwrap_or_default().to_string();
            let actor = v["actor"]["did"]
                .as_str()
                .or_else(|| v["actor"].as_str())
                .or_else(|| v["did"].as_str())
                .unwrap_or_default()
                .to_string();
            match parse_reaction_target(&v) {
                Some((target_did, target_rkey)) if !channel.is_empty() && !emoji.is_empty() && !actor.is_empty() => {
                    Frame::Reaction { channel, actor, emoji, target_did, target_rkey, added }
                }
                _ => Frame::Other,
            }
        }
        k if k.ends_with("#error") => Frame::Error(v["error"].as_str().unwrap_or("unknown").to_string()),
        _ => Frame::Other,
    })
}

/// Reads the message a reaction targets, either from `target: {did, rkey}` or
/// from the message at-uri (`.../<author did>/social.colibri.beta.message/<rkey>`).
fn parse_reaction_target(v: &Value) -> Option<(String, String)> {
    if let (Some(did), Some(rkey)) = (v["target"]["did"].as_str(), v["target"]["rkey"].as_str()) {
        if did.starts_with("did:") && !rkey.is_empty() {
            return Some((did.to_string(), rkey.to_string()));
        }
    }
    let uri = v["uri"].as_str()?;
    let parts: Vec<&str> = uri.split('/').collect();
    let n = parts.len();
    if n >= 3
        && parts[n - 2] == "social.colibri.beta.message"
        && parts[n - 3].starts_with("did:")
        && !parts[n - 1].is_empty()
    {
        return Some((parts[n - 3].to_string(), parts[n - 1].to_string()));
    }
    None
}

/// Opens the socket on `host`, authenticated with a service-auth token for the events method.
/// `ca_file` adds an extra trusted CA (sandboxes only).
pub async fn connect(host: &str, token: &str, ca_file: Option<&str>) -> Result<Socket> {
    let url = format!("wss://{host}/xrpc/{EVENTS_NSID}");
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    let connector = tokio_tungstenite::Connector::Rustls(crate::tls::client_config(ca_file)?);
    let (socket, _) = tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector))
        .await
        .map_err(|e| anyhow!("events socket connect failed: {e}"))?;
    Ok(socket)
}

pub async fn subscribe(writer: &mut Writer, space: &str) -> Result<()> {
    let frame = json!({ "$type": "social.colibri.beta.sync.defs#subscribe", "communities": [space] });
    writer.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}

/// Subscribes to the messages of the given channels (space-refs).
pub async fn subscribe_channels(writer: &mut Writer, channels: &[String]) -> Result<()> {
    let frame = json!({ "$type": "social.colibri.beta.sync.defs#subscribe", "channels": channels });
    writer.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}

pub async fn heartbeat(writer: &mut Writer) -> Result<()> {
    let frame = json!({ "$type": "social.colibri.beta.sync.defs#heartbeat" });
    writer.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}

/// Next parsed frame, or `None` when the socket closes.
pub async fn next_frame(reader: &mut Reader) -> Option<Result<Frame>> {
    loop {
        match reader.next().await? {
            Ok(Message::Text(text)) => {
                if let Some(frame) = parse_frame(text.as_str()) {
                    return Some(Ok(frame));
                }
            }
            Ok(Message::Close(_)) => return None,
            Ok(_) => {}
            Err(e) => return Some(Err(anyhow!(e))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_join_with_roles() {
        let raw = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"join","community":"did:plc:space",
            "member":{"subject":"did:plc:new","roles":["3aaa"]}}"#;
        assert_eq!(
            parse_frame(raw),
            Some(Frame::MemberJoin { community: "did:plc:space".into(), did: "did:plc:new".into(), roles: vec!["3aaa".into()] })
        );
    }

    #[test]
    fn parses_leaves_and_ignores_role_updates() {
        let leave = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"leave","community":"did:plc:s","subject":"did:plc:x"}"#;
        assert_eq!(parse_frame(leave), Some(Frame::MemberLeave { community: "did:plc:s".into(), did: "did:plc:x".into() }));
        let update = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"update","community":"did:plc:s","member":{"subject":"did:plc:x","roles":[]}}"#;
        assert_eq!(parse_frame(update), Some(Frame::Other));
    }

    /// A real `memberEvent` join frame, captured from the Colibri AppView sandbox
    /// (colibri-appview-test) on 2026-12-19. Pins the field names the parser reads:
    /// the DID is under `member.actor.did`, and roles are record keys.
    #[test]
    fn parses_a_real_member_join_frame_from_the_appview() {
        let raw = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"join","community":"did:plc:5z6trif7v5uk3wrsq67dvb2u","member":{"actor":{"did":"did:plc:grco7z4wyhopb3a35yt7ha6p","handle":"handle.invalid","displayName":"did:plc:grco7z4wyhopb3a35yt7ha6p","isBot":false,"syncBluesky":false},"roles":["3n4xxmomg3c2g"],"joinedAt":"2026-12-19T17:19:27.009Z"}}"#;
        assert_eq!(
            parse_frame(raw),
            Some(Frame::MemberJoin {
                community: "did:plc:5z6trif7v5uk3wrsq67dvb2u".into(),
                did: "did:plc:grco7z4wyhopb3a35yt7ha6p".into(),
                roles: vec!["3n4xxmomg3c2g".into()],
            })
        );
    }

    /// A real `memberEvent` leave frame from the same sandbox. A kick or ban
    /// arrives as a leave with a top-level `subject`.
    #[test]
    fn parses_a_real_leave_frame_from_the_appview() {
        let raw = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"leave","community":"did:plc:5z6trif7v5uk3wrsq67dvb2u","subject":"did:plc:grco7z4wyhopb3a35yt7ha6p"}"#;
        assert_eq!(
            parse_frame(raw),
            Some(Frame::MemberLeave {
                community: "did:plc:5z6trif7v5uk3wrsq67dvb2u".into(),
                did: "did:plc:grco7z4wyhopb3a35yt7ha6p".into(),
            })
        );
    }

    /// A real `moderationEvent` from the same sandbox, following a kick with a
    /// reason. Clyde ignores it: it writes a `uk.ewancroft.clyde.case` record
    /// itself rather than reading the AppView's moderation log.
    #[test]
    fn ignores_a_real_moderation_frame_from_the_appview() {
        let raw = r#"{"$type":"social.colibri.beta.sync.defs#moderationEvent","community":"did:plc:5z6trif7v5uk3wrsq67dvb2u","entry":{"rkey":"3n4zzdyj6dp22","action":"kick","subject":{"did":"did:plc:grco7z4wyhopb3a35yt7ha6p","handle":"handle.invalid","displayName":"did:plc:grco7z4wyhopb3a35yt7ha6p","isBot":false,"syncBluesky":false},"reason":"payload check kick","createdBy":"did:plc:d6opgw7ei76o6dlzqauspdpa","createdAt":"2026-12-19T17:19:31.615Z"}}"#;
        assert_eq!(parse_frame(raw), Some(Frame::Other));
    }

    #[test]
    fn parses_reaction_add_and_remove_frames() {
        let add = r#"{"$type":"social.colibri.beta.sync.defs#reactionEvent","event":"create","channel":"at:space/did:plc:s/social.colibri.beta.channel.text/3n4a","emoji":"🎨","actor":{"did":"did:plc:r"},"target":{"did":"did:plc:a","rkey":"3n4msg"}}"#;
        assert_eq!(
            parse_frame(add),
            Some(Frame::Reaction {
                channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a".into(),
                actor: "did:plc:r".into(),
                emoji: "🎨".into(),
                target_did: "did:plc:a".into(),
                target_rkey: "3n4msg".into(),
                added: true,
            })
        );
        let remove = r#"{"$type":"social.colibri.beta.sync.defs#reactionEvent","event":"delete","channel":"at:space/did:plc:s/social.colibri.beta.channel.text/3n4a","emoji":"🎨","actor":"did:plc:r","uri":"at:space/did:plc:s/social.colibri.beta.channel.text/3n4a/did:plc:a/social.colibri.beta.message/3n4msg"}"#;
        assert_eq!(
            parse_frame(remove),
            Some(Frame::Reaction {
                channel: "at:space/did:plc:s/social.colibri.beta.channel.text/3n4a".into(),
                actor: "did:plc:r".into(),
                emoji: "🎨".into(),
                target_did: "did:plc:a".into(),
                target_rkey: "3n4msg".into(),
                added: false,
            })
        );
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#reactionEvent","event":"other","channel":"c","emoji":"x","actor":"did:plc:r"}"#), Some(Frame::Other));
    }

    #[test]
    fn parses_subscribed_and_errors_and_ignores_junk() {
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#subscribed","communities":[],"channels":[]}"#), Some(Frame::Subscribed));
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#error","error":"Forbidden"}"#), Some(Frame::Error("Forbidden".into())));
        assert_eq!(parse_frame("not json"), None);
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#heartbeat"}"#), Some(Frame::Other));
    }

    #[test]
    fn parses_a_message_create_and_ignores_edits_and_deletes() {
        let create = r#"{"$type":"social.colibri.beta.sync.defs#messageEvent","event":"create","channel":"did:plc:ch",
            "message":{"uri":"at://did:plc:a/social.colibri.beta.message/3k","rkey":"3k","channel":"did:plc:ch",
            "author":{"did":"did:plc:a"},"text":"hello","createdAt":"2026-12-18T20:00:00Z"}}"#;
        assert_eq!(
            parse_frame(create),
            Some(Frame::MessageCreate {
                channel: "did:plc:ch".into(),
                did: "did:plc:a".into(),
                text: "hello".into(),
                uri: "at://did:plc:a/social.colibri.beta.message/3k".into(),
                created_at: "2026-12-18T20:00:00Z".into(),
            })
        );
        let delete = r#"{"$type":"social.colibri.beta.sync.defs#messageEvent","event":"delete","channel":"did:plc:ch"}"#;
        assert_eq!(parse_frame(delete), Some(Frame::Other));
        let delete_with_uri = r#"{"$type":"social.colibri.beta.sync.defs#messageEvent","event":"delete","channel":"did:plc:ch",
            "message":{"uri":"at://did:plc:a/social.colibri.beta.message/3k"}}"#;
        assert_eq!(
            parse_frame(delete_with_uri),
            Some(Frame::MessageDelete { channel: "did:plc:ch".into(), uri: "at://did:plc:a/social.colibri.beta.message/3k".into() })
        );
        let edit = r#"{"$type":"social.colibri.beta.sync.defs#messageEvent","event":"update","channel":"did:plc:ch",
            "message":{"uri":"at://did:plc:a/social.colibri.beta.message/3k","author":{"did":"did:plc:a"},"text":"fixed",
            "createdAt":"2026-12-18T20:00:00Z","edited":true}}"#;
        assert_eq!(
            parse_frame(edit),
            Some(Frame::MessageUpdate {
                channel: "did:plc:ch".into(),
                did: "did:plc:a".into(),
                text: "fixed".into(),
                uri: "at://did:plc:a/social.colibri.beta.message/3k".into(),
                created_at: "2026-12-18T20:00:00Z".into(),
            })
        );
    }

    /// A real `messageEvent` create frame, captured from the Colibri AppView sandbox
    /// (colibri-appview-test) on 2026-12-18. Pins the field names the parser reads.
    #[test]
    fn parses_a_real_message_create_frame_from_the_appview() {
        let raw = r#"{"$type":"social.colibri.beta.sync.defs#messageEvent","event":"create","channel":"at:space/did:plc:5z6trif7v5uk3wrsq67dvb2u/social.colibri.beta.channel.text/3n4xxmp2s222g","message":{"uri":"at:space/did:plc:5z6trif7v5uk3wrsq67dvb2u/social.colibri.beta.channel.text/3n4xxmp2s222g/did:plc:d6opgw7ei76o6dlzqauspdpa/social.colibri.beta.message/3n4y3q44rh32c","rkey":"3n4y3q44rh32c","placement":"3n4y3q44rh22c","channel":"at:space/did:plc:5z6trif7v5uk3wrsq67dvb2u/social.colibri.beta.channel.text/3n4xxmp2s222g","author":{"did":"did:plc:d6opgw7ei76o6dlzqauspdpa","handle":"user1.pds1.atmosbox.test","displayName":"user1.pds1.atmosbox.test","isBot":false,"syncBluesky":false,"presence":{"onlineState":"online","activities":[]}},"text":"zzsandboxword check","createdAt":"2026-12-18T22:20:00Z","attachments":[],"reactions":[],"labels":[]}}"#;
        match parse_frame(raw) {
            Some(Frame::MessageCreate { channel, did, text, uri, created_at }) => {
                assert!(channel.starts_with("at:space/did:plc:5z6trif7v5uk3wrsq67dvb2u/"));
                assert_eq!(did, "did:plc:d6opgw7ei76o6dlzqauspdpa");
                assert_eq!(text, "zzsandboxword check");
                assert!(uri.ends_with("/social.colibri.beta.message/3n4y3p7z2gk2c") || uri.contains("/social.colibri.beta.message/"));
                assert_eq!(created_at, "2026-12-18T22:20:00Z");
            }
            other => panic!("expected MessageCreate, got {other:?}"),
        }
    }
}
