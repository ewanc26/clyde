//! Colibri's events socket: `social.colibri.beta.sync.subscribeEvents`.
//!
//! Subscription is explicit: the bot sends `subscribe` with the communities it
//! wants, and the server sends `memberEvent` frames for them. Membership changes
//! are not replayed, so callers must reconcile after every reconnect.

use anyhow::{anyhow, Result};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    connect_async,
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
    Error(String),
    Other,
}

/// Parses one server frame. Returns `None` for text that is not JSON.
pub fn parse_frame(raw: &str) -> Option<Frame> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let kind = v["$type"].as_str()?;
    Some(match kind {
        "social.colibri.beta.sync.defs#subscribed" => Frame::Subscribed,
        "social.colibri.beta.sync.defs#memberEvent" if v["event"].as_str() == Some("join") => {
            let community = v["community"].as_str().unwrap_or_default().to_string();
            let member = &v["member"];
            let did = member["subject"]
                .as_str()
                .or_else(|| member["actor"]["did"].as_str())
                .unwrap_or_default()
                .to_string();
            let roles = member["roles"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            if did.is_empty() || community.is_empty() {
                Frame::Other
            } else {
                Frame::MemberJoin { community, did, roles }
            }
        }
        k if k.ends_with("#error") => Frame::Error(v["error"].as_str().unwrap_or("unknown").to_string()),
        _ => Frame::Other,
    })
}

/// Opens the socket, authenticated with a service-auth token for the events method.
pub async fn connect(token: &str) -> Result<Socket> {
    let url = format!("wss://{EVENTS_HOST}/xrpc/{EVENTS_NSID}");
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    let (socket, _) = connect_async(request).await.map_err(|e| anyhow!("events socket connect failed: {e}"))?;
    Ok(socket)
}

pub async fn subscribe(writer: &mut Writer, space: &str) -> Result<()> {
    let frame = json!({ "$type": "social.colibri.beta.sync.defs#subscribe", "communities": [space] });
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
    fn leaves_and_updates_are_not_joins() {
        let leave = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"leave","community":"did:plc:s","subject":"did:plc:x"}"#;
        assert_eq!(parse_frame(leave), Some(Frame::Other));
        let update = r#"{"$type":"social.colibri.beta.sync.defs#memberEvent","event":"update","community":"did:plc:s","member":{"subject":"did:plc:x","roles":[]}}"#;
        assert_eq!(parse_frame(update), Some(Frame::Other));
    }

    #[test]
    fn parses_subscribed_and_errors_and_ignores_junk() {
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#subscribed","communities":[],"channels":[]}"#), Some(Frame::Subscribed));
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#error","error":"Forbidden"}"#), Some(Frame::Error("Forbidden".into())));
        assert_eq!(parse_frame("not json"), None);
        assert_eq!(parse_frame(r#"{"$type":"social.colibri.beta.sync.defs#heartbeat"}"#), Some(Frame::Other));
    }
}
