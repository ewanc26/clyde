//! colibri-bot command line.
//!
//!   colibri-bot              run the role bot until stopped
//!   colibri-bot avatar FILE  write the bot's avatar to FILE (changes nothing)
//!   colibri-bot set-avatar   set the bot's profile picture to its avatar

use anyhow::{bail, Context, Result};
use colibri_bot::{bluesky, colibri, config, grant, profile, PLC_URL};
use std::collections::HashSet;
use std::time::Duration;

fn log(message: &str) {
    println!("[colibri-bot {}] {message}", chrono_like_now());
}

/// ISO-8601 UTC timestamp, computed from the Unix time without a date crate.
fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().user_agent("colibri-bot").build()?)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("avatar") => {
            let out = args.get(1).map(String::as_str).unwrap_or("avatar.png");
            let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE to the bot account")?;
            let (account, png) = profile::avatar_png(&http()?, &identifier).await?;
            std::fs::write(out, png)?;
            log(&format!("wrote avatar for {} to {out} (not uploaded)", account.handle));
            Ok(())
        }
        Some("set-avatar") => {
            let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE")?;
            let password = std::env::var("COLIBRI_BOT_PASSWORD").context("Set COLIBRI_BOT_PASSWORD")?;
            let (account, cid) = profile::set_avatar(&http()?, &identifier, &password).await?;
            log(&format!("set avatar for {} (blob {cid})", account.handle));
            Ok(())
        }
        None | Some("run") => run().await,
        Some(other) => bail!("unknown command \"{other}\"; use avatar, set-avatar or run"),
    }
}

async fn run() -> Result<()> {
    let cfg = config::from_env()?;
    let client = http()?;
    let session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, PLC_URL).await?;
    let space = cfg.space_did.clone();

    if let Some(invite) = &cfg.invite {
        let (did, code) = colibri::parse_invite(invite)?;
        if did != space {
            bail!("The invite is for {did}, not COLIBRI_BOT_SPACE_DID");
        }
        match colibri::join(&client, &session, &space, &code).await {
            Ok(()) => log("joined the space with the invite"),
            Err(e) if e.to_string().contains("AlreadyMember") => log("already a member of the space"),
            Err(e) => return Err(e),
        }
    }

    let role_key = grant::find_role_key(&colibri::list_roles(&client, &session, &space).await?, &cfg.role_name)?;
    let list_uri = bluesky::resolve_list_uri(&client, &cfg.list).await?;

    let reconcile_once = || async {
        let listed: HashSet<String> = match bluesky::fetch_list_members(&client, &list_uri).await {
            Ok(dids) => dids.into_iter().collect(),
            Err(e) => {
                log(&format!("reconcile skipped: {e}"));
                return;
            }
        };
        log(&format!("listed {} member(s)", listed.len()));
        match grant::reconcile(&client, &session, &space, &listed, &role_key, &log).await {
            Ok(o) => log(&format!("reconcile: checked {}, granted {}, failed {}", o.checked, o.granted, o.failed)),
            Err(e) => log(&format!("reconcile failed: {e}")),
        }
    };

    reconcile_once().await;
    log(&format!("running; reconciling every {} minute(s)", cfg.reconcile_minutes));
    let mut ticker = tokio::time::interval(Duration::from_secs(cfg.reconcile_minutes * 60));
    ticker.tick().await; // the first tick is immediate; the reconcile above already ran
    loop {
        tokio::select! {
            _ = ticker.tick() => reconcile_once().await,
            _ = tokio::signal::ctrl_c() => {
                log("stopped");
                return Ok(());
            }
        }
    }
}
