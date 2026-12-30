//! Writing the bot's own profile: the avatar picture.
//!
//! `set-avatar` uploads the Clyde logo (the River Clyde), which is checked in
//! as `assets/avatar.png` and rendered from `site/public/assets/logo.svg`.

use crate::atp::has_code;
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

/// The profile to build on, from the reply to `getRecord`. A missing record is
/// fine and starts an empty one. Any other failure stops, because writing would
/// replace the profile with only the avatar.
fn existing_profile(reply: Result<Value>) -> Result<Value> {
    match reply {
        Ok(current) if current["value"].is_object() => Ok(current["value"].clone()),
        Ok(_) => bail!("Could not read the current profile: the reply held no record"),
        Err(e) if has_code(&e, "RecordNotFound") => Ok(json!({})),
        Err(e) => Err(e.context("Could not read the current profile")),
    }
}

/// Who `set-avatar` says it acted for. The public Bluesky profile is only used
/// for this, and not every account has one (a `did:web` bot need not), so the
/// identifier that signed in stands in for the handle.
fn named(found: Result<AvatarAccount>, did: &str, identifier: &str) -> AvatarAccount {
    found.unwrap_or_else(|_| AvatarAccount {
        did: did.to_string(),
        handle: identifier.to_string(),
    })
}

/// Sets the Clyde logo as the profile picture. With `dry_run`, signs in, then
/// returns `None` without uploading or writing anything.
pub async fn set_avatar(
    http: &reqwest::Client,
    identifier: &str,
    auth: &crate::oauth::Auth,
    dry_run: bool,
) -> Result<(AvatarAccount, Option<String>)> {
    let session: Session = login(
        http,
        identifier,
        auth,
        crate::PLC_URL,
        crate::bluesky::PUBLIC_APPVIEW,
        None,
    )
    .await?;
    let account = named(
        account_for(http, &session.did).await,
        &session.did,
        identifier,
    );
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

    let existing = existing_profile(
        pds_get(
            http,
            &session,
            "com.atproto.repo.getRecord",
            &[
                ("repo", session.did.clone()),
                ("collection", PROFILE_NSID.into()),
                ("rkey", "self".into()),
            ],
        )
        .await,
    )?;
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

    #[test]
    fn an_account_without_a_public_profile_is_named_by_how_it_signed_in() {
        let account = named(
            Err(anyhow::anyhow!("Profile not found")),
            "did:web:bot.example",
            "bot.example",
        );
        assert_eq!(account.did, "did:web:bot.example");
        assert_eq!(account.handle, "bot.example");
    }

    #[test]
    fn only_a_missing_record_starts_an_empty_profile() {
        let found = existing_profile(Ok(json!({"value": {"displayName": "Clyde"}})));
        assert_eq!(found.unwrap(), json!({"displayName": "Clyde"}));
        let missing = existing_profile(Err(crate::atp::Rejected {
            code: Some("RecordNotFound".into()),
            full: "failed: 400 RecordNotFound".into(),
            brief: "failed: 400 RecordNotFound".into(),
        }
        .into()));
        assert_eq!(missing.unwrap(), json!({}));
        assert!(existing_profile(Ok(json!({}))).is_err());
        assert!(existing_profile(Err(anyhow::anyhow!("failed: 502 Bad Gateway"))).is_err());
    }
}
