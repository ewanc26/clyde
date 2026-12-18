//! Writing the bot's own profile: the avatar picture.

use crate::avatar::{render_avatar, AvatarAccount};
use crate::bluesky::lookup_account;
use crate::colibri::{login, pds_get, Session};
use crate::png::encode_png;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

pub const AVATAR_SIZE: usize = 400;

/// The only profile collection Clyde reads or writes: Colibri's actor profile.
pub const PROFILE_NSID: &str = "social.colibri.beta.actor.profile";

/// The account's DID and handle, looked up from the public profile.
pub async fn account_for(http: &reqwest::Client, identifier: &str) -> Result<AvatarAccount> {
    let (did, handle) = lookup_account(http, identifier).await?;
    Ok(AvatarAccount { did, handle })
}

/// Renders the account's avatar as a PNG file's bytes. Changes nothing on the account.
pub async fn avatar_png(http: &reqwest::Client, identifier: &str) -> Result<(AvatarAccount, Vec<u8>)> {
    let account = account_for(http, identifier).await?;
    let pixels = render_avatar(&account, AVATAR_SIZE);
    let png = encode_png(AVATAR_SIZE as u32, AVATAR_SIZE as u32, &pixels)?;
    Ok((account, png))
}

/// Renders the avatar and sets it as the profile picture, keeping the rest of
/// the profile record.
/// Renders the avatar and sets it on the profile. With `dry_run`, signs in and
/// renders, then returns `None` without uploading or writing anything.
pub async fn set_avatar(
    http: &reqwest::Client,
    identifier: &str,
    password: &str,
    dry_run: bool,
) -> Result<(AvatarAccount, Option<String>)> {
    let session: Session = login(http, identifier, password, crate::PLC_URL).await?;
    let account = account_for(http, &session.did).await?;
    let pixels = render_avatar(&account, AVATAR_SIZE);
    let png = encode_png(AVATAR_SIZE as u32, AVATAR_SIZE as u32, &pixels)?;
    if dry_run {
        return Ok((account, None));
    }

    let upload: Value = http
        .post(format!("{}/xrpc/com.atproto.repo.uploadBlob", session.pds))
        .bearer_auth(&session.jwt)
        .header("content-type", "image/png")
        .body(png)
        .send()
        .await?
        .error_for_status()
        .context("uploadBlob failed")?
        .json()
        .await?;
    let blob = upload["blob"].clone();
    if blob.is_null() {
        bail!("uploadBlob returned no blob");
    }
    let cid = blob["ref"]["$link"].as_str().unwrap_or_default().to_string();

    // A missing profile record is fine: start from an empty one.
    let existing = match pds_get(
        http,
        &session,
        "com.atproto.repo.getRecord",
        &[
            ("repo", session.did.clone()),
            ("collection", PROFILE_NSID.into()),
            ("rkey", "self".into()),
        ],
    )
    .await
    {
        Ok(current) => current["value"].clone(),
        Err(_) => json!({}),
    };
    let mut record = existing.as_object().cloned().unwrap_or_default();
    record.insert("$type".into(), json!(PROFILE_NSID));
    record.insert("avatar".into(), blob);

    http.post(format!("{}/xrpc/com.atproto.repo.putRecord", session.pds))
        .bearer_auth(&session.jwt)
        .json(&json!({
            "repo": session.did,
            "collection": PROFILE_NSID,
            "rkey": "self",
            "record": Value::Object(record),
        }))
        .send()
        .await?
        .error_for_status()
        .context("putRecord failed")?;

    Ok((account, Some(cid)))
}
