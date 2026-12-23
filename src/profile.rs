//! Writing the bot's own profile: the avatar picture.
//!
//! `set-avatar` uploads the Clyde logo (the River Clyde), which is checked in
//! as `assets/avatar.png` and rendered from `site/public/assets/logo.svg`.

use crate::avatar::{render_avatar, AvatarAccount};
use crate::bluesky::lookup_account;
use crate::colibri::{login, pds_get, Session};
use crate::png::encode_png;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

pub const AVATAR_SIZE: usize = 400;

/// The Clyde logo as a 400 x 400 PNG: the picture `set-avatar` uploads.
pub const LOGO_PNG: &[u8] = include_bytes!("../assets/avatar.png");

/// The only profile collection Clyde reads or writes: Colibri's actor profile.
pub const PROFILE_NSID: &str = "social.colibri.beta.actor.profile";

/// The account's DID and handle, looked up from the public profile.
pub async fn account_for(http: &reqwest::Client, identifier: &str) -> Result<AvatarAccount> {
    let (did, handle) = lookup_account(http, crate::bluesky::PUBLIC_APPVIEW, identifier).await?;
    Ok(AvatarAccount { did, handle })
}

/// Renders the account's avatar as a PNG file's bytes. Changes nothing on the account.
pub async fn avatar_png(
    http: &reqwest::Client,
    identifier: &str,
) -> Result<(AvatarAccount, Vec<u8>)> {
    let account = account_for(http, identifier).await?;
    let pixels = render_avatar(&account, AVATAR_SIZE);
    let png = encode_png(AVATAR_SIZE as u32, AVATAR_SIZE as u32, &pixels)?;
    Ok((account, png))
}

/// Sets the Clyde logo as the profile picture. With `dry_run`, signs in, then
/// returns `None` without uploading or writing anything.
pub async fn set_avatar(
    http: &reqwest::Client,
    identifier: &str,
    password: &str,
    dry_run: bool,
) -> Result<(AvatarAccount, Option<String>)> {
    let session: Session = login(
        http,
        identifier,
        password,
        crate::PLC_URL,
        crate::bluesky::PUBLIC_APPVIEW,
        None,
    )
    .await?;
    let account = account_for(http, &session.did).await?;
    if dry_run {
        return Ok((account, None));
    }

    let upload = session
        .client
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Not signed in to the PDS"))?
        .upload_blob(LOGO_PNG.to_vec(), "image/png")
        .await?;
    let blob = upload["blob"].clone();
    if blob.is_null() {
        bail!("uploadBlob returned no blob");
    }
    let cid = blob["ref"]["$link"]
        .as_str()
        .unwrap_or_default()
        .to_string();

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
        Ok(current) if current["value"].is_object() => current["value"].clone(),
        Ok(_) => bail!("Could not read the current profile: the reply held no record"),
        Err(e) if e.to_string().contains("RecordNotFound") => json!({}),
        // Writing on any other failure would replace the profile with only the avatar.
        Err(e) => return Err(e.context("Could not read the current profile")),
    };
    let mut record = existing.as_object().cloned().unwrap_or_default();
    record.insert("$type".into(), json!(PROFILE_NSID));
    record.insert("avatar".into(), blob);

    crate::colibri::pds_post(
        http,
        &session,
        "com.atproto.repo.putRecord",
        &json!({
            "repo": session.did,
            "collection": PROFILE_NSID,
            "rkey": "self",
            "record": Value::Object(record),
        }),
    )
    .await
    .context("putRecord failed")?;

    Ok((account, Some(cid)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_is_a_square_png_of_the_avatar_size() {
        assert_eq!(&LOGO_PNG[..8], b"\x89PNG\r\n\x1a\n");
        let width = u32::from_be_bytes(LOGO_PNG[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(LOGO_PNG[20..24].try_into().unwrap());
        assert_eq!((width, height), (AVATAR_SIZE as u32, AVATAR_SIZE as u32));
    }
}
