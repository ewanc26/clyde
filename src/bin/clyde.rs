//! clyde command line.
//!
//!   clyde              run the role bot until stopped
//!   clyde avatar FILE  write the bot's avatar to FILE (changes nothing)
//!   clyde set-avatar   set the bot's profile picture to its avatar
//!   clyde jetstream    log new livestream records (changes nothing on Colibri)
//!   clyde settings show          print the settings stored for COLIBRI_BOT_SPACE_DID
//!   clyde settings set ROLE LIST store the settings (honours COLIBRI_BOT_DRY_RUN)

use anyhow::{anyhow, bail, Context, Result};
use clyde::colibri::{Session, Write};
use clyde::config::Config;
use clyde::events::{self, Frame};
use clyde::grant::{self, Outcome};
use clyde::jetstream;
use clyde::settings;
use clyde::{bluesky, colibri, config, profile, PLC_URL};
use futures_util::StreamExt;
use std::collections::HashSet;
use std::time::Duration;

fn log(message: &str) {
    println!("[clyde {}] {message}", timestamp());
}

/// ISO-8601 UTC timestamp, computed from the Unix time without a date crate.
fn timestamp() -> String {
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
    Ok(reqwest::Client::builder().user_agent("clyde").build()?)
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
            let dry_run = config::parse_dry_run(std::env::var("COLIBRI_BOT_DRY_RUN").ok())?;
            let (account, cid) = profile::set_avatar(&http()?, &identifier, &password, dry_run).await?;
            match cid {
                Some(cid) => log(&format!("set avatar for {} (blob {cid})", account.handle)),
                None => log(&format!("[dry run] would set avatar for {}; nothing uploaded", account.handle)),
            }
            Ok(())
        }
        Some("jetstream") => jetstream_listen().await,
        Some("settings") => settings_command(&args[1..]).await,
        None | Some("run") => run().await,
        Some(other) => bail!("unknown command \"{other}\"; use avatar, set-avatar, jetstream or run"),
    }
}

/// Logs each new livestream record from Jetstream, reconnecting with backoff
/// and resuming from the saved cursor. Announces nothing yet (see #15).
async fn jetstream_listen() -> Result<()> {
    let cursor_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_JETSTREAM_CURSOR_FILE").unwrap_or_else(|_| ".clyde-jetstream-cursor".into()),
    );
    let mut seen = jetstream::Seen::new(10_000);
    let mut backoff = Duration::from_secs(5);
    log(&format!("listening for {} on Jetstream; cursor in {}", jetstream::LIVESTREAM_COLLECTION, cursor_path.display()));
    loop {
        let mut on_livestream = |did: &str, uri: &str| log(&format!("livestream record from {did}: {uri}"));
        tokio::select! {
            result = jetstream::listen(jetstream::JETSTREAM_HOST, &cursor_path, &mut seen, &mut on_livestream) => {
                if let Err(e) = result {
                    log(&format!("jetstream connection lost: {e}; retrying in {}s", backoff.as_secs()));
                }
            }
            _ = tokio::signal::ctrl_c() => {
                log("stopped");
                return Ok(());
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(300));
    }
}

/// `clyde settings show` and `clyde settings set ROLE LIST`, for the bot's own repo.
async fn settings_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http()?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, PLC_URL).await?;
    session.dry_run = cfg.dry_run;
    match args.first().map(String::as_str) {
        Some("show") => match settings::get(&client, &session, &cfg.space_did).await? {
            Some(s) => println!("{}", serde_json::to_string_pretty(&s.to_record())?),
            None => log("no settings stored for this space"),
        },
        Some("set") => {
            let [_, role, list] = args else { bail!("usage: clyde settings set ROLE LIST_AT_URI") };
            let list = if list.starts_with("at://") { list.clone() } else { bluesky::resolve_list_uri(&client, list).await? };
            let record = settings::SpaceSettings { space: cfg.space_did.clone(), role_name: role.clone(), list };
            match settings::put(&client, &session, &record).await? {
                Write::Applied => log("stored settings for this space"),
                Write::DryRun => log("[dry run] would store settings for this space"),
            }
        }
        _ => bail!("usage: clyde settings show | clyde settings set ROLE LIST"),
    }
    Ok(())
}

/// Everything the bot needs to grant roles, resolved once at start-up.
struct Bot {
    client: reqwest::Client,
    session: Session,
    space: String,
    role_key: String,
    list_uri: String,
}

impl Bot {
    /// Reads the list afresh and grants the role to every listed member who lacks it.
    async fn reconcile(&self) -> Result<Outcome> {
        let listed: HashSet<String> = bluesky::fetch_list_members(&self.client, &self.list_uri).await?.into_iter().collect();
        log(&format!("listed {} member(s)", listed.len()));
        grant::reconcile(&self.client, &self.session, &self.space, &listed, &self.role_key, &log).await
    }

    /// Grants the role to one member who has just joined, if they are listed.
    async fn on_join(&self, did: &str, roles: &[String]) -> Result<()> {
        let listed: HashSet<String> = bluesky::fetch_list_members(&self.client, &self.list_uri).await?.into_iter().collect();
        if !listed.contains(did) {
            return Ok(());
        }
        if let Some(next) = grant::roles_after_grant(roles, &self.role_key) {
            match colibri::set_member_roles(&self.client, &self.session, &self.space, did, &next).await? {
                colibri::Write::Applied => log(&format!("role applied on join for {did}")),
                colibri::Write::DryRun => log(&format!("[dry run] would apply role on join for {did}")),
            }
        }
        Ok(())
    }
}

async fn run() -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http()?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, PLC_URL).await?;
    session.dry_run = cfg.dry_run;
    if cfg.dry_run {
        log("DRY RUN: writes are logged as \"would ...\" and not sent");
    }
    let space = cfg.space_did.clone();

    if let Some(invite) = &cfg.invite {
        let (did, code) = colibri::parse_invite(invite)?;
        if did != space {
            bail!("The invite is for {did}, not COLIBRI_BOT_SPACE_DID");
        }
        match colibri::join(&client, &session, &space, &code).await {
            Ok(colibri::Write::Applied) => log("joined the space with the invite"),
            Ok(colibri::Write::DryRun) => log("[dry run] would join the space with the invite"),
            Err(e) if e.to_string().contains("AlreadyMember") => log("already a member of the space"),
            Err(e) => return Err(e),
        }
    }

    // A stored per-space settings record overrides the environment's role and list.
    let (role_name, list) = match settings::get(&client, &session, &space).await? {
        Some(stored) => {
            log(&format!("using stored settings for this space (role \"{}\")", stored.role_name));
            (stored.role_name, stored.list)
        }
        None => (cfg.role_name.clone(), cfg.list.clone()),
    };
    let role_key = grant::find_role_key(&colibri::list_roles(&client, &session, &space).await?, &role_name)?;
    let list_uri = bluesky::resolve_list_uri(&client, &list).await?;
    let bot = Bot { client, session, space, role_key, list_uri };

    log(&format!("running; reconciling every {} minute(s)", cfg.reconcile_minutes));
    let mut backoff = Duration::from_secs(5);
    loop {
        match serve(&bot, &cfg).await {
            Ok(()) => return Ok(()), // stopped with Ctrl-C
            Err(e) => log(&format!("events connection lost: {e}; retrying in {}s", backoff.as_secs())),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(300));
    }
}

/// One events connection: subscribe, reconcile, then act on joins until the
/// socket drops (an error) or Ctrl-C is pressed (`Ok`).
async fn serve(bot: &Bot, cfg: &Config) -> Result<()> {
    let token = colibri::events_token(&bot.client, &bot.session).await?;
    let socket = events::connect(&token).await?;
    let (mut writer, mut reader) = socket.split();
    events::subscribe(&mut writer, &bot.space).await?;
    log("subscribed to member events");

    // Joins are not replayed after a reconnect, so catch up first.
    if let Err(e) = bot.reconcile().await {
        log(&format!("reconcile failed: {e}"));
    }

    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
    let mut reconcile = tokio::time::interval(Duration::from_secs(cfg.reconcile_minutes * 60));
    reconcile.tick().await; // the catch-up above already ran

    loop {
        tokio::select! {
            _ = heartbeat.tick() => events::heartbeat(&mut writer).await.map_err(|e| anyhow!("heartbeat failed: {e}"))?,
            _ = reconcile.tick() => {
                if let Err(e) = bot.reconcile().await {
                    log(&format!("reconcile failed: {e}"));
                }
            }
            frame = events::next_frame(&mut reader) => match frame {
                None => return Err(anyhow!("socket closed")),
                Some(Err(e)) => return Err(e),
                Some(Ok(Frame::MemberJoin { community, did, roles })) if community == bot.space => {
                    log(&format!("member joined: {did}"));
                    if let Err(e) = bot.on_join(&did, &roles).await {
                        log(&format!("could not apply role on join for {did}: {e}"));
                    }
                }
                Some(Ok(Frame::Error(e))) => log(&format!("events error frame: {e}")),
                Some(Ok(_)) => {}
            },
            _ = tokio::signal::ctrl_c() => {
                log("stopped");
                return Ok(());
            }
        }
    }
}
