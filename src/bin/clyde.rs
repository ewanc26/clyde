//! clyde command line.
//!
//!   clyde              run the role bot until stopped
//!   clyde avatar FILE  write the account's generated avatar to FILE (changes nothing)
//!   clyde set-avatar   set the bot's profile picture to the Clyde logo
//!   clyde oauth-keygen write a new OAuth client key (refuses to overwrite)
//!   clyde oauth-metadata print the client metadata JSON to host
//!   clyde authorize    sign in with OAuth, pasting the redirect URL back
//!   clyde logout       revoke the OAuth session and delete its file
//!   clyde doctor       check the setup: sign-in, membership, permissions, settings, sockets (changes nothing)
//!   clyde jetstream    log new livestream records (changes nothing on Colibri)
//!   clyde mod ACTION MEMBER [REASON] warn, kick, ban, unban or softban a member and log a case
//!   clyde mod warns [MEMBER] | removewarn RKEY | clearwarns MEMBER
//!   clyde automod      watch text channels and log or act on automod hits
//!   clyde command list|add|remove custom !name replies
//!   clyde trigger list|add|remove keyword triggers
//!   clyde rr list|add|panel|remove reaction roles
//!   clyde timedrole list|add|remove delayed join roles
//!   clyde temprole add|list|cancel temporary roles
//!   clyde repeater list|add|remove repeating scheduled messages
//!   clyde feed list|add|edit|enable|disable|remove external RSS/Atom and Bluesky feeds
//!   clyde levels list|reward add|remove levels and XP settings
//!   clyde suggest list|show|decide member suggestions
//!   clyde settings show          print the settings stored for COLIBRI_BOT_SPACE_DID
//!   clyde settings set ROLE LIST store the settings (honours COLIBRI_BOT_DRY_RUN)

use anyhow::{anyhow, bail, Context, Result};
use clyde::automod;
use clyde::birthdays;
use clyde::cases;
use clyde::colibri::{Session, Write};
use clyde::commands;
use clyde::config::Config;
use clyde::events::{self, Frame};
use clyde::grant::{self, Outcome};
use clyde::message_cache;
use clyde::settings;
use clyde::{
    announce, jetstream, lockdown, logging, notes, polls, purge, reminders, reports, sticky, warns,
    welcome,
};
use clyde::{
    bluesky, colibri, config, duration, feeds, levels, profile, reaction_roles, repeaters,
    richtext, schedule, starboard, suggestions, utility,
};
use futures_util::StreamExt;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

fn log(message: &str) {
    println!("[clyde {}] {message}", clyde::time::now_iso());
}

async fn login_cfg(client: &reqwest::Client, cfg: &Config) -> Result<Session> {
    let mut session = colibri::login_with_appview(
        client,
        &cfg.bot_identifier,
        &cfg.auth,
        &cfg.plc_url,
        &cfg.bsky_api,
        cfg.pds_url.as_deref(),
        &cfg.appview_did,
        cfg.invite.is_some(),
    )
    .await?;
    session.dry_run = cfg.dry_run;
    Ok(session)
}

fn http(ca_file: Option<&str>) -> Result<reqwest::Client> {
    clyde::atp::http_client(ca_file)
}

/// A ban that was sent but never answered counts as made, so that what undoes
/// it (the unban of a softban or tempban) still happens.
fn assume_banned(result: Result<Write>) -> Result<Write> {
    match result {
        Err(e) if clyde::atp::may_have_happened(&e) => {
            log(&format!("{e}; carrying on as if the member was banned"));
            Ok(Write::Applied)
        }
        other => other,
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(pos) = args.iter().position(|a| a == "--space") {
        let did = args
            .get(pos + 1)
            .cloned()
            .context("--space needs a space DID")?;
        args.drain(pos..=pos + 1);
        let _ = config::SELECTED_SPACE.set(did);
    }
    match args.first().map(String::as_str) {
        Some("avatar") => {
            let out = args.get(1).map(String::as_str).unwrap_or("avatar.png");
            let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE to the bot account")?;
            let (account, png) = profile::avatar_png(&http(None)?, &identifier).await?;
            std::fs::write(out, png)?;
            log(&format!("wrote avatar for {} to {out} (not uploaded)", account.handle));
            Ok(())
        }
        Some("oauth-keygen") => {
            let settings = config::oauth_settings_from_env()?;
            let kid = clyde::oauth::keygen(&settings.key_file)?;
            log(&format!("wrote OAuth key {} (kid {kid}); keep it secret", settings.key_file.display()));
            Ok(())
        }
        Some("oauth-metadata") => {
            let settings = config::oauth_settings_from_env()?;
            let appview = std::env::var("COLIBRI_BOT_APPVIEW")
                .unwrap_or_else(|_| colibri::DEFAULT_APPVIEW_DID.into());
            let invite = std::env::var("COLIBRI_BOT_INVITE").is_ok_and(|v| !v.trim().is_empty());
            let metadata = clyde::oauth::metadata(&settings, &appview, invite)?;
            println!("{}", serde_json::to_string_pretty(&metadata)?);
            eprintln!("Host that JSON at {} and assets/callback.html at {}", settings.client_id, settings.redirect_uri);
            Ok(())
        }
        Some("set-avatar") => {
            let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE")?;
            let auth = config::parse_auth(&|name| std::env::var(name).ok())?;
            let dry_run = config::parse_dry_run(std::env::var("COLIBRI_BOT_DRY_RUN").ok())?;
            let (account, cid) = profile::set_avatar(&http(None)?, &identifier, &auth, dry_run).await?;
            match cid {
                Some(cid) => log(&format!("set avatar for {} (blob {cid})", account.handle)),
                None => log(&format!("[dry run] would set avatar for {}; nothing uploaded", account.handle)),
            }
            Ok(())
        }
        Some("authorize") => authorize_command().await,
        Some("logout") => logout_command().await,
        Some("doctor") => doctor_command().await,
        Some("jetstream") => jetstream_listen().await,
        Some("settings") => settings_command(&args[1..]).await,
        Some("command") => command_command(&args[1..]).await,
        Some("trigger") => trigger_command(&args[1..]).await,
        Some("rr") => reaction_role_command(&args[1..]).await,
        Some("timedrole") => timed_role_command(&args[1..]).await,
        Some("temprole") => temp_role_command(&args[1..]).await,
        Some("role") => role_bulk_command(&args[1..]).await,
        Some("repeater") => repeater_command(&args[1..]).await,
        Some("feed") => feed_command(&args[1..]).await,
        Some("levels") => levels_command(&args[1..]).await,
        Some("suggest") => suggest_command(&args[1..]).await,
        Some("mod") => mod_command(&args[1..]).await,
        Some("automod") => automod_listen().await,
        None | Some("run") => run().await,
        Some(other) => bail!("unknown command \"{other}\"; use avatar, set-avatar, oauth-keygen, oauth-metadata, authorize, logout, jetstream, automod, mod, command, trigger, rr, timedrole, temprole, role, repeater, feed, levels, suggest, settings or run"),
    }
}

fn oauth_env() -> Result<(
    clyde::oauth::OAuthSettings,
    reqwest::Client,
    String,
    String,
    bool,
)> {
    let settings = config::oauth_settings_from_env()?;
    let ca = std::env::var("COLIBRI_BOT_CA_FILE").ok();
    let client = http(ca.as_deref())?;
    let plc = std::env::var("COLIBRI_BOT_PLC_URL").unwrap_or_else(|_| clyde::PLC_URL.into());
    let appview = std::env::var("COLIBRI_BOT_APPVIEW")
        .unwrap_or_else(|_| colibri::DEFAULT_APPVIEW_DID.into());
    let invite = std::env::var("COLIBRI_BOT_INVITE").is_ok_and(|v| !v.trim().is_empty());
    Ok((settings, client, plc, appview, invite))
}

async fn authorize_command() -> Result<()> {
    let (settings, client, plc, appview, invite) = oauth_env()?;
    let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE")?;
    let bsky =
        std::env::var("COLIBRI_BOT_BSKY_API").unwrap_or_else(|_| bluesky::PUBLIC_APPVIEW.into());
    let pending = clyde::oauth::begin_authorize(
        &settings,
        &client,
        &identifier,
        &plc,
        &bsky,
        &appview,
        invite,
    )
    .await?;
    println!("Open this URL, approve, then paste the whole redirect URL back here:");
    println!("{}", pending.url);
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    for note in pending.finish(line.trim()).await? {
        log(&note);
    }
    Ok(())
}

async fn logout_command() -> Result<()> {
    let (settings, client, plc, appview, invite) = oauth_env()?;
    for note in clyde::oauth::logout(&settings, &client, &plc, &appview, invite).await? {
        log(&note);
    }
    Ok(())
}

/// Logs each new livestream record and each new Bluesky post from feed
/// accounts on Jetstream, announces them according to the space's settings,
/// and keeps listening, reconnecting with backoff and resuming from the saved
/// cursors.
async fn jetstream_listen() -> Result<()> {
    let cfg: Config = config::from_env()?;
    let cursor_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_JETSTREAM_CURSOR_FILE")
            .unwrap_or_else(|_| ".clyde-jetstream-cursor".into()),
    );
    let posts_cursor_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_POSTS_CURSOR_FILE")
            .unwrap_or_else(|_| ".clyde-jetstream-posts-cursor".into()),
    );
    let announced_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_ANNOUNCED_FILE").unwrap_or_else(|_| ".clyde-announced".into()),
    );
    let feeds_file = feeds_path(&cfg);
    let host = std::env::var("COLIBRI_BOT_JETSTREAM_HOST")
        .unwrap_or_else(|_| jetstream::JETSTREAM_HOST.into());
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let mut announced = clyde::announced::Announced::load(&announced_path)?;

    let feed_settings = settings::get(&client, &session, &cfg.space_did)
        .await?
        .map(|stored| stored.feeds)
        .unwrap_or_default();
    let mut feed_state = feeds::Store::load(&feeds_file)
        .with_context(|| format!("could not load feed state from {}", feeds_file.display()))?;
    feed_state
        .sync(&cfg.space_did, &feed_settings, !session.dry_run)
        .with_context(|| format!("could not save feed state to {}", feeds_file.display()))?;
    let mut post_feeds: Vec<(settings::Feed, String)> = Vec::new();
    for feed in feed_settings
        .iter()
        .filter(|feed| feed.enabled && feed.kind == settings::FeedKind::Bluesky)
    {
        let resolved = if feed.source.starts_with("did:") {
            Ok(feed.source.clone())
        } else {
            bluesky::resolve_handle(&client, &cfg.bsky_api, &feed.source).await
        };
        match resolved {
            Ok(did) => post_feeds.push((feed.clone(), did)),
            Err(e) => log(&format!("Bluesky feed {} ignored: {e}", feed.name)),
        }
    }
    let mut post_dids: Vec<String> = post_feeds.iter().map(|(_, did)| did.clone()).collect();
    post_dids.sort();
    post_dids.dedup();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    if post_dids.is_empty() {
        log(&format!(
            "listening for {} on Jetstream at {host}; cursor in {}",
            jetstream::LIVESTREAM_COLLECTION,
            cursor_path.display()
        ));
    } else {
        log(&format!(
            "listening for {} and {} Bluesky feed account(s) on Jetstream at {host}; cursors in {} and {}",
            jetstream::LIVESTREAM_COLLECTION,
            post_dids.len(),
            cursor_path.display(),
            posts_cursor_path.display()
        ));
    }
    // The socket runs in its own task. Handling events in the same select would
    // cancel the socket read on every event and reconnect each time.
    let ca_file = cfg.ca_file.clone();
    let host_for_listener = host.clone();
    let listener_tx = tx.clone();
    let listener = tokio::spawn(async move {
        let mut seen = jetstream::Seen::new(10_000);
        let mut backoff = Duration::from_secs(5);
        loop {
            if let Err(e) = jetstream::listen(
                &host_for_listener,
                &cursor_path,
                &mut seen,
                &listener_tx,
                ca_file.as_deref(),
            )
            .await
            {
                log(&format!(
                    "jetstream connection lost: {e}; retrying in {}s",
                    backoff.as_secs()
                ));
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(300));
            }
        }
    });
    let post_listener = if post_dids.is_empty() {
        None
    } else {
        let host_for_posts = host.clone();
        let ca_file = cfg.ca_file.clone();
        let post_tx = tx.clone();
        Some(tokio::spawn(async move {
            let mut seen = jetstream::Seen::new(10_000);
            let mut backoff = Duration::from_secs(5);
            loop {
                if let Err(e) = jetstream::listen_posts(
                    &host_for_posts,
                    &posts_cursor_path,
                    &post_dids,
                    &mut seen,
                    &post_tx,
                    ca_file.as_deref(),
                )
                .await
                {
                    log(&format!(
                        "jetstream post connection lost: {e}; retrying in {}s",
                        backoff.as_secs()
                    ));
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(300));
                }
            }
        }))
    };
    drop(tx);

    loop {
        tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { break };
                match event {
                    jetstream::Event::Ended { uri } => log(&format!("livestream ended: {uri}")),
                    jetstream::Event::Created(livestream) => {
                        log(&format!("livestream record from {}: {}", livestream.did, livestream.uri));
                        if announced.contains(&livestream.uri) {
                            log(&format!("already announced {}", livestream.uri));
                        } else {
                            announce_livestream(&client, &session, &cfg, &livestream, &mut announced).await;
                        }
                    }
                    jetstream::Event::PostCreated(post) => {
                        log(&format!("post record from {}: {}", post.did, post.uri));
                        handle_feed_post(&client, &session, &cfg, &post_feeds, &mut feed_state, &post).await;
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                listener.abort();
                if let Some(handle) = &post_listener {
                    handle.abort();
                }
                log("stopped");
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Posts a new Bluesky post from a subscribed account into each matching feed
/// channel, recording the post URI so restarts and reconnects do not repeat it.
async fn handle_feed_post(
    client: &reqwest::Client,
    session: &Session,
    cfg: &Config,
    post_feeds: &[(settings::Feed, String)],
    feed_state: &mut feeds::Store,
    post: &jetstream::Post,
) {
    if post.is_reply || post.text.trim().is_empty() {
        return;
    }
    for (feed, _) in post_feeds
        .iter()
        .filter(|(feed, did)| feed.enabled && did == &post.did)
    {
        if feed_state.is_seen(&cfg.space_did, &feed.name, &post.uri) {
            log(&format!(
                "already posted feed item {} for {}",
                post.uri, feed.name
            ));
            continue;
        }
        let mention = feeds::mention_prefix(feed);
        let body =
            feeds::format_bluesky_post(&post.did, &post.rkey, &post.text, mention.as_deref());
        match colibri::post_message(client, session, &feed.channel, &body).await {
            Ok(Write::Applied) => {
                match feed_state.mark_seen(&cfg.space_did, &feed.name, &post.uri, true) {
                    Ok(_) => log(&format!(
                        "posted feed item {} from {} in {}",
                        post.uri, feed.name, feed.channel
                    )),
                    Err(e) => log(&format!(
                        "posted feed item {} from {} but could not save feed state: {e}",
                        post.uri, feed.name
                    )),
                }
            }
            Ok(Write::DryRun) => {
                if let Err(e) = feed_state.mark_seen(&cfg.space_did, &feed.name, &post.uri, false) {
                    log(&format!(
                        "could not update feed state for {}: {e}",
                        feed.name
                    ));
                }
                log(&format!(
                    "[dry run] would post feed item {} from {} in {}",
                    post.uri, feed.name, feed.channel
                ));
            }
            Err(e) => log(&format!(
                "could not post feed item {} from {}: {e}",
                post.uri, feed.name
            )),
        }
    }
}

/// Posts a log entry using the space's current logging settings. Failures are logged, not fatal.
async fn log_to_channel(
    client: &reqwest::Client,
    session: &Session,
    space: &str,
    entry: logging::LogEntry<'_>,
) {
    match settings::get(client, session, space).await {
        Ok(Some(stored)) => {
            let config = logging::LogConfig::from_settings(&stored);
            match logging::log_event(client, session, &config, entry).await {
                Ok(Some(Write::Applied)) => {}
                Ok(Some(Write::DryRun)) => log(&format!(
                    "[dry run] would log {}: {}",
                    entry.category.as_str(),
                    entry.line
                )),
                Ok(None) => {}
                Err(e) => log(&format!(
                    "could not write to the {} log channel: {e}",
                    entry.category.as_str()
                )),
            }
        }
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for logging: {e}")),
    }
}

fn allows(bot: &Bot, module: clyde::oauth::Module) -> bool {
    bot.session
        .modules
        .as_ref()
        .is_none_or(|modules| modules.has(module))
}

/// Posts a welcome message if the space has a welcome channel set.
async fn welcome_member(bot: &Bot, did: &str) {
    if !allows(bot, clyde::oauth::Module::Greetings) {
        return;
    }
    match settings::get(&bot.client, &bot.session, &bot.space).await {
        Ok(Some(stored)) => {
            match welcome::welcome(&bot.client, &bot.session, &stored, bot.lookup(), did).await {
                Ok(Some(Write::Applied)) => log(&format!("welcomed {did}")),
                Ok(Some(Write::DryRun)) => log(&format!("[dry run] would welcome {did}")),
                Ok(None) => {}
                Err(e) => log(&format!("could not welcome {did}: {e}")),
            }
        }
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for the welcome: {e}")),
    }
}

/// Posts the ban message, once per ban. The ban map makes a second signal for the same ban a no-op.
async fn announce_ban(bot: &mut Bot, did: &str) {
    if !allows(bot, clyde::oauth::Module::Greetings) {
        return;
    }
    bot.banned_recently
        .insert(did.to_string(), std::time::Instant::now());
    match settings::get(&bot.client, &bot.session, &bot.space).await {
        Ok(Some(stored)) => {
            match welcome::announce_ban(&bot.client, &bot.session, &stored, bot.lookup(), did).await
            {
                Ok(Some(Write::Applied)) => log(&format!("posted the ban message for {did}")),
                Ok(Some(Write::DryRun)) => {
                    log(&format!("[dry run] would post the ban message for {did}"))
                }
                Ok(None) => {}
                Err(e) => log(&format!("could not post the ban message for {did}: {e}")),
            }
        }
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for the ban message: {e}")),
    }
}

/// Posts a farewell message if the space has a farewell channel set.
async fn farewell_member(bot: &Bot, did: &str) {
    if !allows(bot, clyde::oauth::Module::Greetings) {
        return;
    }
    match settings::get(&bot.client, &bot.session, &bot.space).await {
        Ok(Some(stored)) => {
            match welcome::farewell(&bot.client, &bot.session, &stored, bot.lookup(), did).await {
                Ok(Some(Write::Applied)) => log(&format!("said goodbye to {did}")),
                Ok(Some(Write::DryRun)) => log(&format!("[dry run] would say goodbye to {did}")),
                Ok(None) => {}
                Err(e) => log(&format!("could not say goodbye to {did}: {e}")),
            }
        }
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for the farewell: {e}")),
    }
}

/// Posts one livestream announcement if the space wants it, and remembers it.
async fn announce_livestream(
    client: &reqwest::Client,
    session: &Session,
    cfg: &Config,
    livestream: &jetstream::Livestream,
    announced: &mut clyde::announced::Announced,
) {
    match settings::get(client, session, &cfg.space_did).await {
        Ok(Some(stored)) => {
            match announce::announce(client, session, &stored, &cfg.bsky_api, livestream).await {
                Ok(Some(Write::Applied)) => {
                    log(&format!("announced {}", livestream.uri));
                    if let Err(e) = announced.record(&livestream.uri) {
                        log(&format!("could not save announced record: {e}"));
                    }
                }
                Ok(Some(Write::DryRun)) => {
                    log(&format!("[dry run] would announce {}", livestream.uri))
                }
                Ok(None) => {}
                Err(e) => log(&format!("could not announce {}: {e}", livestream.uri)),
            }
        }
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for announcements: {e}")),
    }
}

/// The DID a `mod` command acts on, saying which account a handle turned out to be.
async fn mod_member(client: &reqwest::Client, bsky_api: &str, member: &str) -> Result<String> {
    let did = bluesky::member_did(client, bsky_api, member).await?;
    if did != member {
        log(&format!("{member} is {did}"));
    }
    Ok(did)
}

/// `clyde mod warn|kick|ban|unban|softban MEMBER [REASON...] [--hide-messages]`.
/// `clyde mod warns [MEMBER]`, `clyde mod removewarn RKEY` and `clyde mod clearwarns MEMBER`.
/// `MEMBER` is a handle or a DID.
/// Performs the action (kick, ban, unban, softban; warn is case-only), then writes a case
/// record to the bot's repo. Every step honours COLIBRI_BOT_DRY_RUN.
async fn mod_command(args: &[String]) -> Result<()> {
    let hide_messages = args.iter().any(|a| a == "--hide-messages");
    let rest: Vec<&String> = args.iter().filter(|a| *a != "--hide-messages").collect();
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let space = cfg.space_did.clone();

    // Notes and warning management work on existing records.
    match rest.first().map(|s| s.as_str()) {
        Some("notes") => {
            let subject = match rest.get(1) {
                Some(member) => Some(mod_member(&client, &cfg.bsky_api, member).await?),
                None => None,
            };
            let subject = subject.as_deref();
            let all = notes::list(&client, &session).await?;
            let mut found = false;
            for stored in all.iter().filter(|n| n.note.space == space) {
                if subject.is_some_and(|did| did != stored.note.subject) {
                    continue;
                }
                found = true;
                println!(
                    "{}  {}  {}  {}",
                    stored.rkey,
                    stored.note.subject,
                    stored.note.created_at,
                    stored.note.note.replace('\n', " ")
                );
            }
            if !found {
                log("no notes found");
            }
            return Ok(());
        }
        Some("addnote") => {
            let Some(member) = rest.get(1).map(|s| s.as_str()) else {
                bail!("usage: clyde mod addnote MEMBER NOTE...")
            };
            let note_text = rest[2..]
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if note_text.trim().is_empty() {
                bail!("usage: clyde mod addnote MEMBER NOTE...");
            }
            let did = mod_member(&client, &cfg.bsky_api, member).await?;
            let did = did.as_str();
            let note = notes::Note {
                space: space.clone(),
                subject: did.to_string(),
                moderator: session.did.clone(),
                note: note_text.trim().to_string(),
                created_at: clyde::time::now_iso(),
            };
            match notes::record(&client, &session, &note, &cases::rkey_now()).await? {
                Write::Applied => log(&format!("note saved for {did}")),
                Write::DryRun => log(&format!("[dry run] would save a note for {did}")),
            }
            return Ok(());
        }
        Some("removenote") => {
            let Some(rkey) = rest.get(1).map(|s| s.as_str()) else {
                bail!("usage: clyde mod removenote RKEY")
            };
            let all = notes::list(&client, &session).await?;
            let Some(stored) = all
                .into_iter()
                .find(|n| n.rkey == rkey && n.note.space == space)
            else {
                bail!("no note with record key {rkey} in this space");
            };
            match notes::delete(&client, &session, &stored.rkey).await? {
                Write::Applied => log(&format!("removed note {rkey} for {}", stored.note.subject)),
                Write::DryRun => log(&format!(
                    "[dry run] would remove note {rkey} for {}",
                    stored.note.subject
                )),
            }
            return Ok(());
        }
        Some("warns") => {
            let subject = match rest.get(1) {
                Some(member) => Some(mod_member(&client, &cfg.bsky_api, member).await?),
                None => None,
            };
            let subject = subject.as_deref();
            let all = cases::list(&client, &session).await?;
            let mut found = false;
            for stored in all
                .iter()
                .filter(|c| c.case.space == space && c.case.action == cases::CaseAction::Warn)
            {
                if subject.is_some_and(|did| did != stored.case.subject) {
                    continue;
                }
                found = true;
                println!(
                    "{}  {}  {}  {}",
                    stored.rkey,
                    stored.case.subject,
                    stored.case.created_at,
                    stored.case.reason.as_deref().unwrap_or("")
                );
            }
            if !found {
                log("no warnings found");
            }
            return Ok(());
        }
        Some("removewarn") => {
            let Some(rkey) = rest.get(1).map(|s| s.as_str()) else {
                bail!("usage: clyde mod removewarn RKEY")
            };
            let all = cases::list(&client, &session).await?;
            let Some(stored) = all.into_iter().find(|c| {
                c.rkey == rkey && c.case.space == space && c.case.action == cases::CaseAction::Warn
            }) else {
                bail!("no warning with record key {rkey} in this space");
            };
            match cases::delete(&client, &session, &stored.rkey).await? {
                Write::Applied => log(&format!(
                    "removed warning {rkey} for {}",
                    stored.case.subject
                )),
                Write::DryRun => log(&format!(
                    "[dry run] would remove warning {rkey} for {}",
                    stored.case.subject
                )),
            }
            return Ok(());
        }
        Some("clearwarns") => {
            let Some(member) = rest.get(1).map(|s| s.as_str()) else {
                bail!("usage: clyde mod clearwarns MEMBER")
            };
            let did = mod_member(&client, &cfg.bsky_api, member).await?;
            let did = did.as_str();
            let all = cases::list(&client, &session).await?;
            let targets: Vec<cases::StoredCase> = all
                .into_iter()
                .filter(|c| {
                    c.case.space == space
                        && c.case.action == cases::CaseAction::Warn
                        && c.case.subject == did
                })
                .collect();
            if targets.is_empty() {
                log(&format!("no warnings for {did}"));
                return Ok(());
            }
            let mut removed = 0usize;
            for stored in &targets {
                match cases::delete(&client, &session, &stored.rkey).await? {
                    Write::Applied => removed += 1,
                    Write::DryRun => {
                        log(&format!("[dry run] would remove warning {}", stored.rkey))
                    }
                }
            }
            if session.dry_run {
                log(&format!(
                    "[dry run] would clear {} warning(s) for {did}",
                    targets.len()
                ));
            } else {
                log(&format!("cleared {removed} warning(s) for {did}"));
            }
            return Ok(());
        }
        _ => {}
    }

    if rest.first().map(|s| s.as_str()) == Some("purge") {
        let purge_args: Vec<&str> = rest.iter().skip(1).map(|s| s.as_str()).collect();
        return purge_command(&client, &session, &cfg.bsky_api, &purge_args).await;
    }
    match rest.first().map(|s| s.as_str()) {
        Some("lockdown") => {
            let Some(channel) = rest.get(1).map(|s| s.as_str()) else {
                bail!("usage: clyde mod lockdown CHANNEL")
            };
            return channel_lockdown(&client, &session, &space, channel, true).await;
        }
        Some("unlockdown") => {
            let Some(channel) = rest.get(1).map(|s| s.as_str()) else {
                bail!("usage: clyde mod unlockdown CHANNEL")
            };
            return channel_lockdown(&client, &session, &space, channel, false).await;
        }
        _ => {}
    }

    if rest.first().map(|s| s.as_str()) == Some("tempban") {
        let Some(member) = rest.get(1).map(|s| s.as_str()) else {
            bail!("usage: clyde mod tempban MEMBER DURATION [REASON...] [--hide-messages]")
        };
        let Some(raw_duration) = rest.get(2).map(|s| s.as_str()) else {
            bail!("tempban needs a duration, like 2h30m or 7d")
        };
        let seconds = duration::parse_duration(raw_duration)?;
        let did = mod_member(&client, &cfg.bsky_api, member).await?;
        let did = did.as_str();
        let reason = Some(
            rest[3..]
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        )
        .filter(|r| !r.is_empty());
        let reason_ref = reason.as_deref();
        // Read the schedule before banning: if it cannot be read, the unban could
        // not be saved, so nothing should happen.
        let path = schedule_path(&cfg);
        schedule::Schedule::load(&path)
            .with_context(|| format!("could not load schedule from {}", path.display()))?;
        let banned = colibri::ban(&client, &session, &space, did, reason_ref, hide_messages).await;
        match assume_banned(banned)? {
            Write::Applied => log(&format!("tempban applied to {did} for {raw_duration}")),
            Write::DryRun => log(&format!("[dry run] would tempban {did} for {raw_duration}")),
        }
        let now = schedule::now_secs();
        let task = schedule::Task {
            id: schedule::new_task_id(),
            due_at: now.saturating_add(seconds),
            space: space.clone(),
            subject: did.to_string(),
            action: schedule::TaskAction::Unban,
            created_at: now,
        };
        // A failure here is reported after the case is written, so the ban is on record.
        let scheduled = if session.dry_run {
            log(&format!(
                "[dry run] would schedule an unban for {did} in {raw_duration}"
            ));
            Ok(())
        } else {
            // Read it again: it may have changed while the ban was in flight.
            schedule::Schedule::load(&path)
                .and_then(|mut sched| sched.upsert(task))
                .map(|_| log(&format!("scheduled an unban for {did} in {raw_duration}")))
        };
        let case = cases::Case {
            space: space.clone(),
            action: cases::CaseAction::Tempban,
            subject: did.to_string(),
            moderator: session.did.clone(),
            reason: reason.clone(),
            created_at: clyde::time::now_iso(),
        };
        let recorded = cases::record(&client, &session, &case, &cases::rkey_now()).await;
        // Said before the case result is looked at, which may return early.
        if let Err(e) = &scheduled {
            log(&format!(
                "{did} is banned but no unban is scheduled; unban by hand: {e:#}"
            ));
        }
        match recorded? {
            Write::Applied => {
                log(&format!("case logged for tempban on {did}"));
                let suffix = reason_ref.map(|r| format!(": {r}")).unwrap_or_default();
                let line = format!("tempban {did} by {}{suffix}", session.did);
                log_to_channel(
                    &client,
                    &session,
                    &cfg.space_did,
                    logging::LogEntry {
                        category: logging::Category::Member,
                        channel: None,
                        member: Some(did),
                        text: None,
                        line: &line,
                    },
                )
                .await;
            }
            Write::DryRun => log(&format!("[dry run] would log a case for tempban on {did}")),
        }
        scheduled
            .with_context(|| format!("{did} is banned but no unban is scheduled; unban by hand"))?;
        return Ok(());
    }

    let (action, subject) = match (rest.first().map(|s| s.as_str()), rest.get(1)) {
        (Some("warn"), Some(d)) => (cases::CaseAction::Warn, d.to_string()),
        (Some("kick"), Some(d)) => (cases::CaseAction::Kick, d.to_string()),
        (Some("ban"), Some(d)) => (cases::CaseAction::Ban, d.to_string()),
        (Some("unban"), Some(d)) => (cases::CaseAction::Unban, d.to_string()),
        (Some("softban"), Some(d)) => (cases::CaseAction::Softban, d.to_string()),
        _ => bail!("usage: clyde mod warn|kick|ban|unban|softban|tempban MEMBER [REASON...] [--hide-messages] | warns [MEMBER] | removewarn RKEY | clearwarns MEMBER | notes [MEMBER] | addnote MEMBER NOTE... | removenote RKEY | purge CHANNEL [--author MEMBER] [--links] [--limit N] | lockdown CHANNEL | unlockdown CHANNEL"),
    };
    let subject = mod_member(&client, &cfg.bsky_api, &subject).await?;
    let reason = Some(
        rest[2..]
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    )
    .filter(|r| !r.is_empty());
    let reason_ref = reason.as_deref();

    // A softban whose unban failed still gets its case, then reports this.
    let mut still_banned = None;
    let performed = match action {
        cases::CaseAction::Warn => Write::Applied,
        cases::CaseAction::Kick => {
            colibri::kick(&client, &session, &space, &subject, reason_ref).await?
        }
        cases::CaseAction::Ban => {
            colibri::ban(
                &client,
                &session,
                &space,
                &subject,
                reason_ref,
                hide_messages,
            )
            .await?
        }
        cases::CaseAction::Unban => {
            colibri::unban(&client, &session, &space, &subject, reason_ref).await?
        }
        cases::CaseAction::Softban => {
            let banned = colibri::ban(&client, &session, &space, &subject, reason_ref, true).await;
            let unsure = banned.as_ref().is_err_and(clyde::atp::may_have_happened);
            let banned = assume_banned(banned)?;
            let unbanned = colibri::unban(&client, &session, &space, &subject, reason_ref)
                .await
                .unwrap_or_else(|e| {
                    log(&format!(
                        "could not unban {subject}, who may still be banned; unban by hand: {e}"
                    ));
                    still_banned = Some(e);
                    Write::Applied
                });
            if unsure {
                log(&format!(
                    "the ban of {subject} was not confirmed and may land after the unban; check they are not still banned"
                ));
            }
            if banned == Write::DryRun || unbanned == Write::DryRun {
                Write::DryRun
            } else {
                Write::Applied
            }
        }
        cases::CaseAction::Tempban => bail!("tempban needs a duration"),
    };
    let verb = format!("{action:?}").to_lowercase();
    match (action, performed) {
        (cases::CaseAction::Warn, _) => log(&format!(
            "warning recorded for {subject} (no Colibri action)"
        )),
        (_, Write::Applied) if still_banned.is_none() => {
            log(&format!("{verb} applied to {subject}"))
        }
        (_, Write::Applied) => {}
        (_, Write::DryRun) => log(&format!("[dry run] would {verb} {subject}")),
    }

    let case = cases::Case {
        space,
        action,
        subject: subject.clone(),
        moderator: session.did.clone(),
        reason: reason.clone(),
        created_at: clyde::time::now_iso(),
    };
    match cases::record(&client, &session, &case, &cases::rkey_now()).await? {
        Write::Applied => {
            log(&format!("case logged for {verb} on {subject}"));
            let who = session.did.clone();
            let suffix = reason_ref.map(|r| format!(": {r}")).unwrap_or_default();
            let line = format!("{verb} {subject} by {who}{suffix}");
            log_to_channel(
                &client,
                &session,
                &cfg.space_did,
                logging::LogEntry {
                    category: logging::Category::Member,
                    channel: None,
                    member: Some(&subject),
                    text: None,
                    line: &line,
                },
            )
            .await;
        }
        Write::DryRun => log(&format!(
            "[dry run] would log a case for {verb} on {subject}"
        )),
    }
    if let Some(e) = still_banned {
        return Err(e.context(format!("{subject} may still be banned; unban by hand")));
    }
    if action == cases::CaseAction::Warn {
        enforce_warn_threshold(
            &client,
            &session,
            &cfg.space_did,
            &schedule_path(&cfg),
            &subject,
        )
        .await;
    }
    Ok(())
}

/// After a warning is recorded, kick, ban or tempban the member if it was every Nth warning
/// inside the window. Does nothing when no threshold is set. Failures are logged, never raised:
/// the warning itself has already been recorded.
async fn enforce_warn_threshold(
    client: &reqwest::Client,
    session: &Session,
    space: &str,
    schedule_file: &std::path::Path,
    subject: &str,
) {
    let stored = match settings::get(client, session, space).await {
        Ok(Some(stored)) => stored,
        Ok(None) => return,
        Err(e) => {
            return log(&format!(
                "could not read the settings to check the warning threshold: {e:#}"
            ))
        }
    };
    let Some(threshold) = warns::from_settings(&stored) else {
        return;
    };
    let all = match cases::list(client, session).await {
        Ok(all) => all,
        Err(e) => {
            return log(&format!(
                "could not read the cases to check the warning threshold: {e:#}"
            ))
        }
    };
    let mut count = warns::count_warnings(
        &all,
        space,
        subject,
        schedule::now_secs() as i64,
        threshold.window_secs,
    );
    if session.dry_run {
        // A dry run did not store the warning it is checking, so count it here.
        count += 1;
    }
    if !warns::reached(&threshold, count) {
        return;
    }
    let reason = format!("warning threshold reached ({count} warnings)");
    let (case_action, performed) = match threshold.punishment {
        warns::Punishment::Kick => (
            cases::CaseAction::Kick,
            colibri::kick(client, session, space, subject, Some(&reason)).await,
        ),
        warns::Punishment::Ban => (
            cases::CaseAction::Ban,
            colibri::ban(client, session, space, subject, Some(&reason), false).await,
        ),
        warns::Punishment::Tempban { .. } => (
            cases::CaseAction::Tempban,
            colibri::ban(client, session, space, subject, Some(&reason), false).await,
        ),
    };
    let verb = threshold.punishment.describe();
    let performed = match threshold.punishment {
        warns::Punishment::Kick => performed,
        _ => assume_banned(performed),
    };
    match performed {
        Ok(Write::Applied) => log(&format!("{verb} applied to {subject}: {reason}")),
        Ok(Write::DryRun) => log(&format!("[dry run] would {verb} {subject}: {reason}")),
        Err(e) => {
            return log(&format!(
                "warning threshold {verb} failed for {subject}: {e:#}"
            ))
        }
    }
    let case = cases::Case {
        space: space.to_string(),
        action: case_action,
        subject: subject.to_string(),
        moderator: session.did.clone(),
        reason: Some(reason.clone()),
        created_at: clyde::time::now_iso(),
    };
    match cases::record(client, session, &case, &cases::rkey_now()).await {
        Ok(Write::Applied) => {
            log(&format!("case logged for {verb} on {subject}"));
            let line = format!("{verb} {subject} by {}: {reason}", session.did);
            log_to_channel(
                client,
                session,
                space,
                logging::LogEntry {
                    category: logging::Category::Member,
                    channel: None,
                    member: Some(subject),
                    text: None,
                    line: &line,
                },
            )
            .await;
        }
        Ok(Write::DryRun) => log(&format!(
            "[dry run] would log a case for {verb} on {subject}"
        )),
        Err(e) => log(&format!(
            "could not log the {verb} case for {subject}: {e:#}"
        )),
    }
    if let warns::Punishment::Tempban { seconds } = threshold.punishment {
        if session.dry_run {
            log(&format!(
                "[dry run] would schedule an unban for {subject} in {seconds} seconds"
            ));
            return;
        }
        let now = schedule::now_secs();
        let task = schedule::Task {
            id: schedule::new_task_id(),
            due_at: now.saturating_add(seconds),
            space: space.to_string(),
            subject: subject.to_string(),
            action: schedule::TaskAction::Unban,
            created_at: now,
        };
        let path = schedule_file;
        match schedule::Schedule::load(path).and_then(|mut sched| sched.upsert(task)) {
            Ok(()) => log(&format!(
                "scheduled an unban for {subject} in {seconds} seconds"
            )),
            Err(e) => log(&format!(
                "could not schedule the unban for {subject}: {e:#}"
            )),
        }
    }
}

/// `clyde mod purge CHANNEL [--author MEMBER] [--links] [--limit N]`.
/// Hides matching messages in a channel with the AppView's `hidden` label.
async fn purge_command(
    client: &reqwest::Client,
    session: &Session,
    bsky_api: &str,
    args: &[&str],
) -> Result<()> {
    let usage = "usage: clyde mod purge CHANNEL [--author MEMBER] [--links] [--limit N]";
    let mut channel: Option<&str> = None;
    let mut author: Option<String> = None;
    let mut links_only = false;
    let mut limit: u64 = 50;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match *arg {
            "--author" => {
                let member = it
                    .next()
                    .ok_or_else(|| anyhow!("--author needs a handle or DID"))?;
                author = Some(mod_member(client, bsky_api, member).await?);
            }
            "--links" => links_only = true,
            "--limit" => {
                let value = it.next().ok_or_else(|| anyhow!("--limit needs a number"))?;
                limit = value
                    .parse()
                    .map_err(|_| anyhow!("--limit takes a whole number"))?;
                if limit == 0 || limit > 100 {
                    bail!("--limit must be 1 to 100");
                }
            }
            other if other.starts_with("--") => bail!("unknown flag {other}; {usage}"),
            other => {
                if channel.is_some() {
                    bail!("{usage}");
                }
                channel = Some(other);
            }
        }
    }
    let Some(channel) = channel else {
        bail!("{usage}")
    };
    if !channel.starts_with("at:space/") {
        bail!("channel must be a channel space-ref (at:space/...)");
    }
    // The starboard may also read messages, so purge checks for itself.
    if session
        .modules
        .as_ref()
        .is_some_and(|modules| !modules.has(clyde::oauth::Module::Moderation))
    {
        bail!("purge needs the moderation module");
    }
    let messages = colibri::list_messages(client, session, channel, limit).await?;
    let filter = purge::Filter { author, links_only };
    let selected = purge::select(&messages, &filter);
    if selected.is_empty() {
        log(&format!(
            "no messages matched the purge filters in {channel}"
        ));
        return Ok(());
    }
    let matched = selected.len();
    let mut hidden = 0usize;
    for message in selected {
        let target = colibri::MessageTarget {
            channel: channel.to_string(),
            uri: message.uri.clone(),
            author: message.author.clone(),
            rkey: message.rkey.clone(),
        };
        match colibri::hide_message(
            client,
            session,
            channel,
            &target,
            Some("purged by moderator"),
        )
        .await
        {
            Ok(Write::Applied) => {
                hidden += 1;
                log(&format!(
                    "hid message {} by {} in {channel}",
                    message.rkey, message.author
                ));
            }
            Ok(Write::DryRun) => log(&format!(
                "[dry run] would hide message {} by {} in {channel}",
                message.rkey, message.author
            )),
            Err(e) => log(&format!(
                "could not hide message {} by {}: {e}",
                message.rkey, message.author
            )),
        }
    }
    if session.dry_run {
        log(&format!(
            "[dry run] would hide {matched} matching message(s) in {channel}"
        ));
    } else {
        log(&format!(
            "hid {hidden} of {matched} matching message(s) in {channel}"
        ));
    }
    Ok(())
}

/// Locks or unlocks a channel by denying the default role `message.send` in its permission overrides.
async fn channel_lockdown(
    client: &reqwest::Client,
    session: &Session,
    space: &str,
    channel: &str,
    lock: bool,
) -> Result<()> {
    if !channel.starts_with("at:space/") {
        bail!("channel must be a channel space-ref (at:space/...)");
    }
    let roles = colibri::list_roles(client, session, space).await?;
    let Some(default_role) = roles.iter().find(|r| r.default) else {
        bail!("this space has no default role, so the channel cannot be locked down");
    };
    let info = colibri::get_channel(client, session, channel).await?;
    let next = if lock {
        lockdown::lock(&info.overrides, &default_role.rkey)
    } else {
        lockdown::unlock(&info.overrides, &default_role.rkey)
    };
    if next == info.overrides {
        log(if lock {
            "channel is already locked down"
        } else {
            "channel is not locked down"
        });
        return Ok(());
    }
    match colibri::update_channel_overrides(client, session, channel, &next).await? {
        Write::Applied => log(&format!(
            "{} {channel}",
            if lock { "locked down" } else { "unlocked" }
        )),
        Write::DryRun => log(&format!(
            "[dry run] would {} {channel}",
            if lock { "lock down" } else { "unlock" }
        )),
    }
    Ok(())
}

/// `clyde automod`: subscribes to the space's text channels, logs automod hits,
/// and applies the space's configured automodAction (default log-only).
async fn automod_listen() -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let stored = settings::get(&client, &session, &cfg.space_did).await?;
    let mut words: Vec<String> = std::env::var("COLIBRI_BOT_AUTOMOD_WORDS")
        .unwrap_or_default()
        .split(',')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    if let Some(stored) = &stored {
        for word in &stored.automod_words {
            let word = word.trim().to_lowercase();
            if !word.is_empty() && !words.contains(&word) {
                words.push(word);
            }
        }
    }
    let action = stored
        .as_ref()
        .and_then(|s| s.automod_action)
        .unwrap_or(settings::AutomodAction::Log);
    let commands = stored
        .as_ref()
        .map(|s| s.commands.clone())
        .unwrap_or_default();
    let triggers = stored
        .as_ref()
        .map(|s| s.triggers.clone())
        .unwrap_or_default();
    let welcome_message = stored.as_ref().and_then(|s| s.welcome_message.clone());
    let levels_enabled = stored.as_ref().is_some_and(|s| s.levels_enabled);
    let levels_file = levels_path(&cfg);
    let levels_store = levels::Store::load(&levels_file)
        .with_context(|| format!("could not load levels from {}", levels_file.display()))?;
    let rules = automod::Rules {
        words,
        max_messages: stored
            .as_ref()
            .and_then(|s| s.automod_spam_max)
            .unwrap_or(5),
        window_ms: stored
            .as_ref()
            .and_then(|s| s.automod_spam_window_secs)
            .unwrap_or(10) as i64
            * 1000,
        caps: stored.as_ref().is_some_and(|s| s.automod_caps),
        links: stored.as_ref().is_some_and(|s| s.automod_links),
        duplicates: stored.as_ref().and_then(|s| s.automod_duplicates),
        mentions: stored.as_ref().and_then(|s| s.automod_mentions),
    };
    let exemptions = automod::Exemptions {
        channels: stored
            .as_ref()
            .map(|s| s.automod_ignore_channels.clone())
            .unwrap_or_default(),
        members: stored
            .as_ref()
            .map(|s| s.automod_ignore_members.clone())
            .unwrap_or_default(),
        roles: stored
            .as_ref()
            .map(|s| s.automod_ignore_roles.clone())
            .unwrap_or_default(),
        moderators: stored.as_ref().is_some_and(|s| s.automod_ignore_moderators),
    };
    let mut role_cache = RoleCache::default();
    let (channels, channel_names) =
        colibri::text_channels_with_names(&client, &session, &cfg.space_did).await?;
    log(&format!(
        "automod ({}) watching {} text channel(s), {} word(s)",
        action.as_str(),
        channels.len(),
        rules.words.len()
    ));

    let token = colibri::events_token(&client, &session).await?;
    let socket = events::connect(&cfg.events_host, &token, cfg.ca_file.as_deref()).await?;
    let (mut writer, mut reader) = socket.split();
    events::subscribe(&mut writer, &cfg.space_did).await?;
    events::subscribe_channels(&mut writer, &channels).await?;
    let mut history = automod::History::default();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
    loop {
        tokio::select! {
            _ = heartbeat.tick() => events::heartbeat(&mut writer).await?,
            frame = events::next_frame(&mut reader) => match frame {
                None => bail!("events socket closed"),
                Some(Err(e)) => return Err(e),
                Some(Ok(Frame::MessageCreate { channel, did, text, uri, mentions, .. })) if did != session.did => {
                    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64;
                    let exempt = exemptions.exempt_without_roles(&channel, &did)
                        || (exemptions.needs_roles() && {
                            let (author_roles, all_roles) = role_cache.roles_of(&client, &session, &cfg.space_did, &did).await;
                            exemptions.exempt_by_roles(&author_roles, &all_roles)
                        });
                    let hits = if exempt { Vec::new() } else { automod::check(&rules, &mut history, &did, &text, mentions, now_ms) };
                    if hits.is_empty() {
                        let state = CommandState {
                            client: &client,
                            session: &session,
                            space: &cfg.space_did,
                            lookup: welcome::Lookup {
                                bsky_api: &cfg.bsky_api,
                                plc_url: &cfg.plc_url,
                            },
                            channel_names: &channel_names,
                            welcome_message: welcome_message.as_deref(),
                            commands: &commands,
                            triggers: &triggers,
                            levels_enabled,
                            levels_store: &levels_store,
                        };
                        dispatch_command(&state, &channel, &did, &text).await;
                        continue;
                    }
                    for hit in &hits {
                        log(&format!("[automod] {hit:?} by {did} in {channel}: {uri}"));
                    }
                    let message = AutomodMessage { did: &did, channel: &channel, uri: &uri, hits: &hits };
                    automod_act(&client, &session, &cfg, action, &message).await;
                }
                Some(Ok(_)) => {}
            },
            _ = tokio::signal::ctrl_c() => {
                log("stopped");
                return Ok(());
            }
        }
    }
}

/// Members' roles and the space's roles, refreshed at most once a minute, so a role-based
/// exemption does not cost a member listing for every message.
#[derive(Default)]
struct RoleCache {
    fetched: Option<std::time::Instant>,
    members: HashMap<String, Vec<String>>,
    roles: Vec<colibri::Role>,
}

impl RoleCache {
    const MAX_AGE: Duration = Duration::from_secs(60);
    /// How soon an author missing from the cache (a new member) may trigger another refresh.
    const MIN_RETRY: Duration = Duration::from_secs(5);

    async fn roles_of(
        &mut self,
        client: &reqwest::Client,
        session: &Session,
        space: &str,
        did: &str,
    ) -> (Vec<String>, Vec<colibri::Role>) {
        let age = self.fetched.map(|at| at.elapsed());
        let stale = age.is_none_or(|age| age > Self::MAX_AGE);
        let unknown_and_due =
            !self.members.contains_key(did) && age.is_none_or(|age| age > Self::MIN_RETRY);
        if stale || unknown_and_due {
            match (
                colibri::list_members(client, session, space).await,
                colibri::list_roles(client, session, space).await,
            ) {
                (Ok(members), Ok(roles)) => {
                    self.members = members.into_iter().map(|m| (m.did, m.roles)).collect();
                    self.roles = roles;
                }
                (members, roles) => {
                    let e = members
                        .err()
                        .or(roles.err())
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_default();
                    log(&format!(
                        "[automod] could not refresh member roles, using the last known: {e}"
                    ));
                }
            }
            self.fetched = Some(std::time::Instant::now());
        }
        (
            self.members.get(did).cloned().unwrap_or_default(),
            self.roles.clone(),
        )
    }
}

/// One automod-hit message, grouped so the action helper takes fewer arguments.
struct AutomodMessage<'a> {
    did: &'a str,
    channel: &'a str,
    uri: &'a str,
    hits: &'a [automod::Hit],
}

/// Applies the space's automod action to a message that tripped a rule. Log-only
/// writes nothing; the others honour COLIBRI_BOT_DRY_RUN through the session.
async fn automod_act(
    client: &reqwest::Client,
    session: &Session,
    cfg: &Config,
    action: settings::AutomodAction,
    message: &AutomodMessage<'_>,
) {
    if action == settings::AutomodAction::Log {
        return;
    }
    let AutomodMessage {
        did,
        channel,
        uri,
        hits,
    } = *message;
    let reason = format!("automod: {}", automod::describe_hits(hits));
    let result: Result<(String, Write)> = match action {
        settings::AutomodAction::Log => return,
        settings::AutomodAction::Hide => match colibri::parse_message_uri(uri) {
            Some(target) => colibri::hide_message(client, session, channel, &target, Some(&reason))
                .await
                .map(|w| ("hide message".to_string(), w)),
            None => Err(anyhow!("message URI {uri} is not a Colibri message at-uri")),
        },
        settings::AutomodAction::Kick => {
            colibri::kick(client, session, &cfg.space_did, did, Some(&reason))
                .await
                .map(|w| ("kick".to_string(), w))
        }
        settings::AutomodAction::Ban => {
            colibri::ban(client, session, &cfg.space_did, did, Some(&reason), false)
                .await
                .map(|w| ("ban".to_string(), w))
        }
        settings::AutomodAction::Warn => Ok((
            "warn".to_string(),
            if session.dry_run {
                Write::DryRun
            } else {
                Write::Applied
            },
        )),
    };
    match result {
        Ok((what, Write::DryRun)) => log(&format!("[dry run] would {what} {did} ({reason})")),
        Ok((what, Write::Applied)) => {
            log(&format!("automod: {what} {did} in {channel} ({reason})"));
            let case_action = match action {
                settings::AutomodAction::Warn => Some(cases::CaseAction::Warn),
                settings::AutomodAction::Kick => Some(cases::CaseAction::Kick),
                settings::AutomodAction::Ban => Some(cases::CaseAction::Ban),
                settings::AutomodAction::Hide | settings::AutomodAction::Log => None,
            };
            if let Some(case_action) = case_action {
                let case = cases::Case {
                    space: cfg.space_did.clone(),
                    action: case_action,
                    subject: did.to_string(),
                    moderator: session.did.clone(),
                    reason: Some(reason.clone()),
                    created_at: clyde::time::now_iso(),
                };
                match cases::record(client, session, &case, &cases::rkey_now()).await {
                    Ok(Write::Applied) => log(&format!("automod case logged for {did}")),
                    Ok(Write::DryRun) => {
                        log(&format!("[dry run] would log an automod case for {did}"))
                    }
                    Err(e) => log(&format!("could not log automod case for {did}: {e}")),
                }
                if case_action == cases::CaseAction::Warn {
                    enforce_warn_threshold(
                        client,
                        session,
                        &cfg.space_did,
                        &schedule_path(cfg),
                        did,
                    )
                    .await;
                }
            }
            let where_ = channel.rsplit('/').next().unwrap_or(channel);
            let line = format!("automod {what}: {did} in {where_} ({reason})");
            log_to_channel(
                client,
                session,
                &cfg.space_did,
                logging::LogEntry {
                    category: logging::Category::Member,
                    channel: Some(channel),
                    member: Some(did),
                    text: None,
                    line: &line,
                },
            )
            .await;
        }
        Err(e) => log(&format!(
            "automod {} failed for {did}: {e}",
            action.as_str()
        )),
    }
}

/// `clyde command list`, `clyde command add NAME REPLY...` and `clyde command remove NAME`.
/// Commands live in the space's settings record, so the space needs settings first.
async fn command_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde command list | add NAME REPLY... [--rich] | remove NAME";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let mut rich = false;
    let mut rest: Vec<String> = Vec::new();
    for arg in args {
        if arg == "--rich" {
            rich = true;
        } else {
            rest.push(arg.clone());
        }
    }
    let rest_refs: Vec<&str> = rest.iter().map(String::as_str).collect();
    let saved = match rest_refs.as_slice() {
        ["list"] => {
            for c in &stored.commands {
                println!(
                    "!{}  {}{}",
                    c.name,
                    if c.rich { "[rich] " } else { "" },
                    c.reply
                );
            }
            return Ok(());
        }
        ["add", name, reply @ ..] if !reply.is_empty() => {
            let name = name.trim_start_matches('!').to_lowercase();
            stored.commands.retain(|c| c.name != name);
            stored.commands.push(settings::Command {
                name: name.clone(),
                reply: reply.join(" "),
                rich,
            });
            stored.commands.sort_by(|a, b| a.name.cmp(&b.name));
            settings::put(&client, &session, &stored).await?;
            format!("command !{name}")
        }
        ["remove", name] => {
            let name = name.trim_start_matches('!').to_lowercase();
            let before = stored.commands.len();
            stored.commands.retain(|c| c.name != name);
            if stored.commands.len() == before {
                bail!("no command named !{name}");
            }
            settings::put(&client, &session, &stored).await?;
            format!("removed !{name}")
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde trigger list`, `clyde trigger add PHRASE REPLY...` and `clyde trigger remove PHRASE`.
/// Triggers live in the space's settings record, so the space needs settings first.
async fn trigger_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde trigger list | add PHRASE REPLY... [--mode contains|exact|prefix] [--channel CHANNEL]... [--role ROLE]... [--rich] | remove PHRASE";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let mut mode = settings::TriggerMode::Contains;
    let mut channels: Vec<String> = Vec::new();
    let mut roles: Vec<String> = Vec::new();
    let mut rich = false;
    let mut rest: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--mode" => {
                let value = it.next().ok_or_else(|| anyhow!("--mode needs a value"))?;
                mode = settings::TriggerMode::parse(value)
                    .ok_or_else(|| anyhow!("--mode takes contains, exact or prefix"))?;
            }
            "--channel" => {
                let value = it
                    .next()
                    .ok_or_else(|| anyhow!("--channel needs a channel space-ref"))?;
                channels.push(value.clone());
            }
            "--role" => {
                let value = it
                    .next()
                    .ok_or_else(|| anyhow!("--role needs a role name or key"))?;
                roles.push(value.clone());
            }
            "--rich" => rich = true,
            _ => rest.push(arg.clone()),
        }
    }
    let rest_refs: Vec<&str> = rest.iter().map(String::as_str).collect();
    let saved = match rest_refs.as_slice() {
        ["list"] => {
            for t in &stored.triggers {
                let mut extras = vec![format!("mode={}", t.mode.as_str())];
                if !t.channels.is_empty() {
                    extras.push(format!("channels={}", t.channels.join(",")));
                }
                if !t.roles.is_empty() {
                    extras.push(format!("roles={}", t.roles.join(",")));
                }
                if t.rich {
                    extras.push("rich".into());
                }
                println!("{}  [{}]  ->  {}", t.contains, extras.join(" "), t.reply);
            }
            return Ok(());
        }
        ["add", phrase, reply @ ..] if !reply.is_empty() => {
            let phrase = phrase.trim().to_string();
            stored
                .triggers
                .retain(|t| !t.contains.eq_ignore_ascii_case(&phrase));
            stored.triggers.push(settings::Trigger {
                contains: phrase.clone(),
                reply: reply.join(" "),
                mode,
                channels: channels.clone(),
                roles: roles.clone(),
                rich,
            });
            stored.triggers.sort_by_key(|t| t.contains.to_lowercase());
            settings::put(&client, &session, &stored).await?;
            format!("trigger {phrase}")
        }
        ["remove", phrase] => {
            let before = stored.triggers.len();
            stored
                .triggers
                .retain(|t| !t.contains.eq_ignore_ascii_case(phrase.trim()));
            if stored.triggers.len() == before {
                bail!("no trigger containing \"{}\"", phrase.trim());
            }
            settings::put(&client, &session, &stored).await?;
            format!("removed trigger {}", phrase.trim())
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde rr list`, `add MESSAGE_URI EMOJI ROLE [--mode MODE]`,
/// `panel CHANNEL EMOJI ROLE [EMOJI ROLE ...] [--mode MODE]` and
/// `remove MESSAGE_RKEY_OR_URI EMOJI [ROLE]`.
async fn reaction_role_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde rr list | add MESSAGE_URI EMOJI ROLE [--mode normal|reversed|verify|unique|binding] | panel CHANNEL EMOJI ROLE [EMOJI ROLE ...] [--mode ...] | remove MESSAGE_RKEY_OR_URI EMOJI [ROLE]";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let mut mode = settings::ReactionRoleMode::Normal;
    let mut rest: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--mode" {
            let value = it.next().ok_or_else(|| anyhow!("--mode needs a value"))?;
            mode = settings::ReactionRoleMode::parse(value).ok_or_else(|| {
                anyhow!("--mode takes normal, reversed, verify, unique or binding")
            })?;
        } else {
            rest.push(arg.clone());
        }
    }
    let rest_refs: Vec<&str> = rest.iter().map(String::as_str).collect();
    let saved = match rest_refs.as_slice() {
        ["list"] => {
            for rr in &stored.reaction_roles {
                println!(
                    "{}  {}  {}  {}  {}",
                    rr.channel,
                    rr.message,
                    rr.emoji,
                    rr.role,
                    rr.mode.as_str()
                );
            }
            return Ok(());
        }
        ["add", message_uri, emoji, role] => {
            let target = colibri::parse_message_uri(message_uri)
                .ok_or_else(|| anyhow!("message must be a Colibri message at-uri"))?;
            stored.reaction_roles.retain(|rr| {
                !(rr.channel == target.channel
                    && rr.message == target.rkey
                    && rr.emoji == *emoji
                    && rr.role == *role)
            });
            stored.reaction_roles.push(settings::ReactionRole {
                channel: target.channel,
                message: target.rkey,
                emoji: (*emoji).to_string(),
                role: (*role).to_string(),
                mode,
            });
            stored.reaction_roles.sort_by(|a, b| {
                (&a.channel, &a.message, &a.emoji, &a.role)
                    .cmp(&(&b.channel, &b.message, &b.emoji, &b.role))
            });
            settings::put(&client, &session, &stored).await?;
            format!("reaction role {emoji} -> {role}")
        }
        ["panel", channel, pairs @ ..] if pairs.len() >= 2 && pairs.len() % 2 == 0 => {
            let mut bindings = Vec::new();
            for pair in pairs.chunks(2) {
                bindings.push((pair[0], pair[1]));
            }
            let lines: Vec<String> = bindings.iter().map(|(e, r)| format!("{e} → {r}")).collect();
            let body = format!("React to get a role:\n{}", lines.join("\n"));
            let posted = colibri::post_message_ref(&client, &session, channel, &body).await?;
            let target = colibri::MessageTarget {
                channel: (*channel).to_string(),
                uri: posted.uri,
                author: session.did.clone(),
                rkey: posted.rkey.clone(),
            };
            let mut seen_emojis: Vec<&str> = Vec::new();
            for (emoji, _) in &bindings {
                if !seen_emojis.contains(emoji) {
                    seen_emojis.push(emoji);
                    if let Err(e) = colibri::add_reaction(&client, &session, &target, emoji).await {
                        log(&format!("could not add {emoji} to the panel: {e}"));
                    }
                }
            }
            for (emoji, role) in &bindings {
                stored.reaction_roles.push(settings::ReactionRole {
                    channel: (*channel).to_string(),
                    message: posted.rkey.clone(),
                    emoji: (*emoji).to_string(),
                    role: (*role).to_string(),
                    mode,
                });
            }
            settings::put(&client, &session, &stored).await?;
            format!("reaction role panel {} in {channel}", posted.rkey)
        }
        ["remove", message, emoji] => {
            let (channel_filter, rkey) = match colibri::parse_message_uri(message) {
                Some(target) => (Some(target.channel), target.rkey),
                None => (None, (*message).to_string()),
            };
            let before = stored.reaction_roles.len();
            stored.reaction_roles.retain(|rr| {
                !(rr.message == rkey
                    && rr.emoji == *emoji
                    && channel_filter.as_ref().is_none_or(|c| c == &rr.channel))
            });
            if stored.reaction_roles.len() == before {
                bail!("no reaction role for {emoji} on {rkey}");
            }
            settings::put(&client, &session, &stored).await?;
            format!(
                "removed {} reaction role binding(s) for {emoji} on {rkey}",
                before - stored.reaction_roles.len()
            )
        }
        ["remove", message, emoji, role] => {
            let (channel_filter, rkey) = match colibri::parse_message_uri(message) {
                Some(target) => (Some(target.channel), target.rkey),
                None => (None, (*message).to_string()),
            };
            let before = stored.reaction_roles.len();
            stored.reaction_roles.retain(|rr| {
                !(rr.message == rkey
                    && rr.emoji == *emoji
                    && rr.role == *role
                    && channel_filter.as_ref().is_none_or(|c| c == &rr.channel))
            });
            if stored.reaction_roles.len() == before {
                bail!("no reaction role for {role} with {emoji} on {rkey}");
            }
            settings::put(&client, &session, &stored).await?;
            format!(
                "removed {} reaction role binding(s) for {role} on {rkey}",
                before - stored.reaction_roles.len()
            )
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde timedrole list | add DELAY ROLE... | remove ROLE...`.
async fn timed_role_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde timedrole list | add DELAY ROLE... | remove ROLE...";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let saved = match args {
        [sub] if sub == "list" => {
            for tr in &stored.timed_roles {
                println!("{}  {}s", tr.role, tr.delay_seconds);
            }
            return Ok(());
        }
        [sub, delay, role @ ..] if sub == "add" && !role.is_empty() => {
            let seconds = duration::parse_duration(delay)?;
            let role = role.join(" ");
            if role.trim().is_empty() || role.chars().count() > 100 {
                bail!("role name must be 1 to 100 characters");
            }
            stored.timed_roles.retain(|t| t.role != role);
            stored.timed_roles.push(settings::TimedRole {
                role: role.clone(),
                delay_seconds: seconds,
            });
            stored.timed_roles.sort_by(|a, b| a.role.cmp(&b.role));
            settings::put(&client, &session, &stored).await?;
            format!("timed role {role} after {seconds}s")
        }
        [sub, role @ ..] if sub == "remove" && !role.is_empty() => {
            let role = role.join(" ");
            let before = stored.timed_roles.len();
            stored.timed_roles.retain(|t| t.role != role);
            if stored.timed_roles.len() == before {
                bail!("no timed role named {role}");
            }
            settings::put(&client, &session, &stored).await?;
            format!("removed timed role {role}")
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde role bulk add|remove ROLE [--has ROLE] [--limit N] [--yes]`: adds or
/// removes one role for every member (or every member holding `--has`). Without
/// `--yes` it only prints the plan. A failure on one member is logged and the run
/// carries on.
async fn role_bulk_command(args: &[String]) -> Result<()> {
    let usage = "usage: clyde role bulk add|remove ROLE [--has ROLE] [--limit N] [--yes]";
    let (action, rest) = match args {
        [sub, action, rest @ ..] if sub == "bulk" => match action.as_str() {
            "add" => (grant::BulkAction::Add, rest),
            "remove" => (grant::BulkAction::Remove, rest),
            _ => bail!("{usage}"),
        },
        _ => bail!("{usage}"),
    };
    let mut names: Vec<String> = Vec::new();
    let mut has: Option<String> = None;
    let mut limit: Option<usize> = None;
    let mut confirmed = false;
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--yes" => confirmed = true,
            "--has" => has = Some(iter.next().context("--has needs a role name")?.clone()),
            "--limit" => {
                let raw = iter.next().context("--limit needs a number")?;
                let n: usize = raw
                    .parse()
                    .with_context(|| format!("--limit must be a whole number, got {raw}"))?;
                if n == 0 {
                    bail!("--limit must be at least 1");
                }
                limit = Some(n);
            }
            other => names.push(other.to_string()),
        }
    }
    if names.is_empty() {
        bail!("{usage}");
    }
    let role_name = names.join(" ");

    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;

    let roles = colibri::list_roles(&client, &session, &cfg.space_did).await?;
    let role_key = grant::find_role_key(&roles, &role_name)?;
    let role = roles
        .iter()
        .find(|r| r.rkey == role_key)
        .cloned()
        .context("role vanished while reading roles")?;
    let has_key = match &has {
        Some(name) => Some(grant::find_role_key(&roles, name)?),
        None => None,
    };
    let members = colibri::list_members(&client, &session, &cfg.space_did).await?;
    let bot_roles = members
        .iter()
        .find(|m| m.did == session.did)
        .map(|m| m.roles.clone())
        .context("the bot is not a member of this space")?;

    if role.protected {
        bail!("the role \"{role_name}\" is protected and cannot be changed");
    }
    if !utility::outranks_position(&bot_roles, &roles, role.position) {
        bail!("the role \"{role_name}\" outranks the bot, so the bot cannot change it");
    }
    if action == grant::BulkAction::Remove && role.default {
        bail!("the role \"{role_name}\" is held by every member and cannot be removed");
    }

    let plan = grant::plan_bulk(
        &members,
        &roles,
        &bot_roles,
        &role,
        action,
        has_key.as_deref(),
        limit,
    );
    let verb = if action == grant::BulkAction::Add {
        "give"
    } else {
        "remove"
    };
    let filter = has
        .as_ref()
        .map(|h| format!(" who hold {h}"))
        .unwrap_or_default();
    log(&format!(
        "plan: {verb} {role_name} for {} member(s){filter}; {} already in that state, {} skipped by role rules, {} past --limit",
        plan.changes.len(),
        plan.already,
        plan.blocked,
        plan.past_limit
    ));
    if plan.changes.is_empty() {
        return Ok(());
    }
    if !confirmed {
        for (member, _) in plan.changes.iter().take(20) {
            log(&format!("  would change {}", member.did));
        }
        if plan.changes.len() > 20 {
            log(&format!("  ...and {} more", plan.changes.len() - 20));
        }
        log("nothing changed; run again with --yes to apply");
        return Ok(());
    }

    let (mut done, mut failed) = (0usize, 0usize);
    for (member, next) in &plan.changes {
        match colibri::set_member_roles(&client, &session, &cfg.space_did, &member.did, next).await
        {
            Ok(Write::Applied) => {
                done += 1;
                log(&format!("{verb} {role_name} for {}", member.did));
            }
            Ok(Write::DryRun) => {
                done += 1;
                log(&format!(
                    "[dry run] would {verb} {role_name} for {}",
                    member.did
                ));
            }
            Err(e) => {
                failed += 1;
                log(&format!(
                    "could not change {} for {}: {e}",
                    role_name, member.did
                ));
            }
        }
    }
    log(&format!("done: {done} changed, {failed} failed"));
    Ok(())
}

/// `clyde temprole add MEMBER DURATION ROLE... | list | cancel ID`.
async fn temp_role_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde temprole add MEMBER DURATION ROLE... | list | cancel ID";
    let path = schedule_path(&cfg);
    let mut sched = schedule::Schedule::load(&path)
        .with_context(|| format!("could not load schedule from {}", path.display()))?;
    match args {
        [sub] if sub == "list" => {
            for task in sched.all().iter().filter(|t| {
                t.space == cfg.space_did
                    && matches!(
                        t.action,
                        schedule::TaskAction::AddRole { .. }
                            | schedule::TaskAction::RemoveRole { .. }
                    )
            }) {
                println!(
                    "{}  due {}  {}  {}",
                    task.id,
                    task.due_at,
                    task.subject,
                    task.action.label()
                );
            }
            Ok(())
        }
        [sub, id] if sub == "cancel" => {
            let Some(task) = sched
                .all()
                .iter()
                .find(|t| t.id == *id && t.space == cfg.space_did)
                .cloned()
            else {
                bail!("no scheduled task with id {id}");
            };
            if session.dry_run {
                log(&format!("[dry run] would cancel scheduled task {id}"));
            } else {
                sched.remove(id)?;
                log(&format!(
                    "cancelled {} for {}",
                    task.action.label(),
                    task.subject
                ));
            }
            Ok(())
        }
        [sub, member, raw_duration, role @ ..] if sub == "add" && !role.is_empty() => {
            let seconds = duration::parse_duration(raw_duration)?;
            let did = &mod_member(&client, &cfg.bsky_api, member).await?;
            let role_name = role.join(" ");
            let roles = colibri::list_roles(&client, &session, &cfg.space_did).await?;
            let role_key = grant::find_role_key(&roles, &role_name)?;
            let members = colibri::list_members(&client, &session, &cfg.space_did).await?;
            let Some(member) = members.into_iter().find(|m| m.did == *did) else {
                bail!("{did} is not a member of this space");
            };
            if let Some(next) =
                grant::roles_after_join(&member.roles, std::slice::from_ref(&role_key))
            {
                match colibri::set_member_roles(&client, &session, &cfg.space_did, did, &next)
                    .await?
                {
                    Write::Applied => log(&format!("gave role {role_name} to {did}")),
                    Write::DryRun => {
                        log(&format!("[dry run] would give role {role_name} to {did}"))
                    }
                }
            }
            let now = schedule::now_secs();
            let task = schedule::Task {
                id: schedule::new_task_id(),
                due_at: now.saturating_add(seconds),
                space: cfg.space_did.clone(),
                subject: did.to_string(),
                action: schedule::TaskAction::RemoveRole { role_key },
                created_at: now,
            };
            if session.dry_run {
                log(&format!(
                    "[dry run] would schedule removal of {role_name} from {did} in {raw_duration}"
                ));
            } else {
                sched.upsert(task)?;
                log(&format!(
                    "scheduled removal of {role_name} from {did} in {raw_duration}"
                ));
            }
            Ok(())
        }
        _ => bail!("{usage}"),
    }
}

/// `clyde repeater list`, `add ...`, `edit NAME ...`, `enable NAME`,
/// `disable NAME` and `remove NAME`. Repeaters live in the space's settings
/// record and are posted by `clyde run`.
async fn repeater_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde repeater list | add NAME CHANNEL INTERVAL TEXT... [--rich] [--disabled] | edit NAME [--channel CHANNEL] [--interval INTERVAL] [--text TEXT...] [--rich|--plain] [--enable|--disable] | enable NAME | disable NAME | remove NAME";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let saved = match args.first().map(String::as_str) {
        Some("list") => {
            for r in &stored.repeaters {
                let mut markers = Vec::new();
                if !r.enabled {
                    markers.push("disabled");
                }
                if r.rich {
                    markers.push("rich");
                }
                let marker = if markers.is_empty() {
                    String::new()
                } else {
                    format!("[{}] ", markers.join(" "))
                };
                println!(
                    "{}  {}  every {}s  {}{}",
                    r.name, r.channel, r.interval_seconds, marker, r.text
                );
            }
            return Ok(());
        }
        Some("add") => {
            let mut rich = false;
            let mut disabled = false;
            let mut rest: Vec<String> = Vec::new();
            for arg in &args[1..] {
                match arg.as_str() {
                    "--rich" => rich = true,
                    "--disabled" => disabled = true,
                    _ => rest.push(arg.clone()),
                }
            }
            let rest_refs: Vec<&str> = rest.iter().map(String::as_str).collect();
            let [name, channel, raw_interval, text @ ..] = rest_refs.as_slice() else {
                bail!("{usage}")
            };
            if text.is_empty() {
                bail!("{usage}");
            }
            let name = name.trim().trim_start_matches('!').to_lowercase();
            let interval_seconds = duration::parse_duration(raw_interval)?;
            let text = text.join(" ");
            stored.repeaters.retain(|r| r.name != name);
            stored.repeaters.push(settings::Repeater {
                name: name.clone(),
                channel: (*channel).to_string(),
                text,
                interval_seconds,
                rich,
                enabled: !disabled,
            });
            stored.repeaters.sort_by(|a, b| a.name.cmp(&b.name));
            settings::put(&client, &session, &stored).await?;
            format!("repeater {name}")
        }
        Some("edit") => {
            let Some(raw_name) = args.get(1) else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let mut channel: Option<String> = None;
            let mut interval: Option<u64> = None;
            let mut text: Option<String> = None;
            let mut rich: Option<bool> = None;
            let mut enabled: Option<bool> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--channel" => {
                        i += 1;
                        channel = Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--channel needs a channel space-ref"))?
                                .clone(),
                        );
                        i += 1;
                    }
                    "--interval" => {
                        i += 1;
                        let raw = args
                            .get(i)
                            .ok_or_else(|| anyhow!("--interval needs a duration"))?;
                        interval = Some(duration::parse_duration(raw)?);
                        i += 1;
                    }
                    "--text" => {
                        i += 1;
                        let mut parts = Vec::new();
                        while i < args.len()
                            && !matches!(
                                args[i].as_str(),
                                "--channel"
                                    | "--interval"
                                    | "--text"
                                    | "--rich"
                                    | "--plain"
                                    | "--enable"
                                    | "--disable"
                            )
                        {
                            parts.push(args[i].clone());
                            i += 1;
                        }
                        if parts.is_empty() {
                            bail!("--text needs a value");
                        }
                        text = Some(parts.join(" "));
                    }
                    "--rich" => {
                        rich = Some(true);
                        i += 1;
                    }
                    "--plain" => {
                        rich = Some(false);
                        i += 1;
                    }
                    "--enable" => {
                        enabled = Some(true);
                        i += 1;
                    }
                    "--disable" => {
                        enabled = Some(false);
                        i += 1;
                    }
                    other => bail!("unknown repeater edit option \"{other}\"; {usage}"),
                }
            }
            if channel.is_none()
                && interval.is_none()
                && text.is_none()
                && rich.is_none()
                && enabled.is_none()
            {
                bail!("no changes given; {usage}");
            }
            let Some(repeater) = stored.repeaters.iter_mut().find(|r| r.name == name) else {
                bail!("no repeater named {name}");
            };
            if let Some(channel) = channel {
                repeater.channel = channel;
            }
            if let Some(interval) = interval {
                repeater.interval_seconds = interval;
            }
            if let Some(text) = text {
                repeater.text = text;
            }
            if let Some(rich) = rich {
                repeater.rich = rich;
            }
            if let Some(enabled) = enabled {
                repeater.enabled = enabled;
            }
            settings::put(&client, &session, &stored).await?;
            format!("repeater {name}")
        }
        Some(sub) if sub == "enable" || sub == "disable" => {
            let [_, raw_name] = args else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let turn_on = sub == "enable";
            let Some(repeater) = stored.repeaters.iter_mut().find(|r| r.name == name) else {
                bail!("no repeater named {name}");
            };
            repeater.enabled = turn_on;
            settings::put(&client, &session, &stored).await?;
            format!(
                "{} repeater {name}",
                if turn_on { "enabled" } else { "disabled" }
            )
        }
        Some("remove") => {
            let [_, raw_name] = args else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let before = stored.repeaters.len();
            stored.repeaters.retain(|r| r.name != name);
            if stored.repeaters.len() == before {
                bail!("no repeater named {name}");
            }
            settings::put(&client, &session, &stored).await?;
            format!("removed repeater {name}")
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde feed list`, `clyde feed add NAME CHANNEL SOURCE [--kind rss|bluesky]
/// [--mention TEXT] [--role ROLE] [--disabled]`, `clyde feed edit NAME ...`,
/// `clyde feed enable NAME`, `clyde feed disable NAME` and
/// `clyde feed remove NAME`. Feeds live in the space's settings record.
async fn feed_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde feed list | add NAME CHANNEL SOURCE [--kind rss|bluesky] [--mention TEXT] [--role ROLE] [--disabled] | edit NAME [--channel CHANNEL] [--kind rss|bluesky] [--source SOURCE] [--mention TEXT|--clear-mention] [--role ROLE|--clear-role] [--enable|--disable] | enable NAME | disable NAME | remove NAME";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let saved = match args.first().map(String::as_str) {
        Some("list") => {
            for feed in &stored.feeds {
                let mut extras = Vec::new();
                if let Some(mention) = &feed.mention {
                    extras.push(format!("mention: {mention}"));
                }
                if let Some(role) = &feed.role {
                    extras.push(format!("role: {role}"));
                }
                let suffix = if extras.is_empty() {
                    String::new()
                } else {
                    format!("  {}", extras.join("  "))
                };
                let marker = if feed.enabled {
                    String::new()
                } else {
                    "[disabled] ".to_string()
                };
                println!(
                    "{}  {}  {}  {}{}{}",
                    feed.name,
                    feed.kind.as_str(),
                    feed.channel,
                    marker,
                    feed.source,
                    suffix
                );
            }
            return Ok(());
        }
        Some("add") => {
            let mut kind: Option<settings::FeedKind> = None;
            let mut mention: Option<String> = None;
            let mut role: Option<String> = None;
            let mut disabled = false;
            let mut rest: Vec<String> = Vec::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--kind" => {
                        i += 1;
                        let value = args
                            .get(i)
                            .ok_or_else(|| anyhow!("--kind needs rss or bluesky"))?;
                        kind = Some(
                            settings::FeedKind::parse(value)
                                .ok_or_else(|| anyhow!("--kind takes rss or bluesky"))?,
                        );
                        i += 1;
                    }
                    "--mention" => {
                        i += 1;
                        mention = Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--mention needs a value"))?
                                .clone(),
                        );
                        i += 1;
                    }
                    "--role" => {
                        i += 1;
                        role = Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--role needs a role name"))?
                                .clone(),
                        );
                        i += 1;
                    }
                    "--disabled" => {
                        disabled = true;
                        i += 1;
                    }
                    _ => {
                        rest.push(args[i].clone());
                        i += 1;
                    }
                }
            }
            let rest_refs: Vec<&str> = rest.iter().map(String::as_str).collect();
            let [raw_name, channel, source] = rest_refs.as_slice() else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let kind = kind.unwrap_or(
                if source.starts_with("http://") || source.starts_with("https://") {
                    settings::FeedKind::Rss
                } else {
                    settings::FeedKind::Bluesky
                },
            );
            stored.feeds.retain(|feed| feed.name != name);
            stored.feeds.push(settings::Feed {
                name: name.clone(),
                kind,
                source: (*source).to_string(),
                channel: (*channel).to_string(),
                mention,
                role,
                enabled: !disabled,
            });
            stored.feeds.sort_by(|a, b| a.name.cmp(&b.name));
            settings::put(&client, &session, &stored).await?;
            format!("feed {name}")
        }
        Some("edit") => {
            let Some(raw_name) = args.get(1) else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let mut channel: Option<String> = None;
            let mut kind: Option<settings::FeedKind> = None;
            let mut source: Option<String> = None;
            let mut mention: Option<Option<String>> = None;
            let mut role: Option<Option<String>> = None;
            let mut enabled: Option<bool> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--channel" => {
                        i += 1;
                        channel = Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--channel needs a channel space-ref"))?
                                .clone(),
                        );
                        i += 1;
                    }
                    "--kind" => {
                        i += 1;
                        let value = args
                            .get(i)
                            .ok_or_else(|| anyhow!("--kind needs rss or bluesky"))?;
                        kind = Some(
                            settings::FeedKind::parse(value)
                                .ok_or_else(|| anyhow!("--kind takes rss or bluesky"))?,
                        );
                        i += 1;
                    }
                    "--source" => {
                        i += 1;
                        source = Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--source needs a URL, handle or DID"))?
                                .clone(),
                        );
                        i += 1;
                    }
                    "--mention" => {
                        i += 1;
                        mention = Some(Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--mention needs a value"))?
                                .clone(),
                        ));
                        i += 1;
                    }
                    "--clear-mention" => {
                        mention = Some(None);
                        i += 1;
                    }
                    "--role" => {
                        i += 1;
                        role = Some(Some(
                            args.get(i)
                                .ok_or_else(|| anyhow!("--role needs a role name"))?
                                .clone(),
                        ));
                        i += 1;
                    }
                    "--clear-role" => {
                        role = Some(None);
                        i += 1;
                    }
                    "--enable" => {
                        enabled = Some(true);
                        i += 1;
                    }
                    "--disable" => {
                        enabled = Some(false);
                        i += 1;
                    }
                    other => bail!("unknown feed edit option \"{other}\"; {usage}"),
                }
            }
            if channel.is_none()
                && kind.is_none()
                && source.is_none()
                && mention.is_none()
                && role.is_none()
                && enabled.is_none()
            {
                bail!("no changes given; {usage}");
            }
            let Some(feed) = stored.feeds.iter_mut().find(|f| f.name == name) else {
                bail!("no feed named {name}");
            };
            if let Some(channel) = channel {
                feed.channel = channel;
            }
            if let Some(kind) = kind {
                feed.kind = kind;
            }
            if let Some(source) = source {
                feed.source = source;
            }
            if let Some(mention) = mention {
                feed.mention = mention;
            }
            if let Some(role) = role {
                feed.role = role;
            }
            if let Some(enabled) = enabled {
                feed.enabled = enabled;
            }
            settings::put(&client, &session, &stored).await?;
            format!("feed {name}")
        }
        Some(sub) if sub == "enable" || sub == "disable" => {
            let [_, raw_name] = args else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let turn_on = sub == "enable";
            let Some(feed) = stored.feeds.iter_mut().find(|f| f.name == name) else {
                bail!("no feed named {name}");
            };
            feed.enabled = turn_on;
            settings::put(&client, &session, &stored).await?;
            format!(
                "{} feed {name}",
                if turn_on { "enabled" } else { "disabled" }
            )
        }
        Some("remove") => {
            let [_, raw_name] = args else {
                bail!("{usage}")
            };
            let name = raw_name.trim().trim_start_matches('!').to_lowercase();
            let before = stored.feeds.len();
            stored.feeds.retain(|feed| feed.name != name);
            if stored.feeds.len() == before {
                bail!("no feed named {name}");
            }
            settings::put(&client, &session, &stored).await?;
            format!("removed feed {name}")
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde levels list`, `levels reward add LEVEL ROLE...` and
/// `levels reward remove LEVEL`. Levels settings live in the space's settings record.
async fn levels_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde levels list | reward add LEVEL ROLE... | reward remove LEVEL | reset [MEMBER] --yes";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let saved = match args {
        [sub] if sub == "list" => {
            let rules = stored.levels_rules();
            println!(
                "levels: {}",
                if stored.levels_enabled {
                    "enabled"
                } else {
                    "disabled"
                }
            );
            println!(
                "xp per message: {}..={} every {}s",
                rules.xp_min, rules.xp_max, rules.cooldown_seconds
            );
            for channel in &stored.levels_ignore_channels {
                println!("no XP in channel: {channel}");
            }
            for role in &stored.levels_ignore_roles {
                println!("no XP for role: {role}");
            }
            for m in &stored.levels_multipliers {
                match (&m.channel, &m.role) {
                    (Some(channel), _) => println!("multiplier: channel {channel} x{}%", m.percent),
                    (_, Some(role)) => println!("multiplier: role {role} x{}%", m.percent),
                    _ => {}
                }
            }
            if stored.levels_rewards.is_empty() {
                println!("rewards: none");
            } else {
                for reward in &stored.levels_rewards {
                    println!("reward: level {} -> {}", reward.level, reward.role);
                }
            }
            return Ok(());
        }
        [sub, action, raw_level, role @ ..]
            if sub == "reward" && action == "add" && !role.is_empty() =>
        {
            let level: u64 = raw_level
                .parse()
                .map_err(|_| anyhow!("reward level must be a whole number"))?;
            if level == 0 {
                bail!("reward level must be at least 1");
            }
            let role = role.join(" ");
            if role.trim().is_empty() || role.chars().count() > 100 {
                bail!("role name must be 1 to 100 characters");
            }
            let roles = colibri::list_roles(&client, &session, &cfg.space_did).await?;
            grant::find_role_key(&roles, &role)?;
            stored.levels_rewards.retain(|r| r.level != level);
            stored.levels_rewards.push(settings::LevelReward {
                level,
                role: role.clone(),
            });
            stored.levels_rewards.sort_by_key(|r| r.level);
            settings::put(&client, &session, &stored).await?;
            format!("level {level} reward {role}")
        }
        [sub, action, raw_level] if sub == "reward" && action == "remove" => {
            let level: u64 = raw_level
                .parse()
                .map_err(|_| anyhow!("reward level must be a whole number"))?;
            let before = stored.levels_rewards.len();
            stored.levels_rewards.retain(|r| r.level != level);
            if stored.levels_rewards.len() == before {
                bail!("no reward at level {level}");
            }
            settings::put(&client, &session, &stored).await?;
            format!("removed level {level} reward")
        }
        [sub, rest @ ..] if sub == "reset" => {
            let confirmed = rest.iter().any(|a| a == "--yes");
            let targets: Vec<&String> = rest.iter().filter(|a| *a != "--yes").collect();
            if targets.len() > 1 {
                bail!("{usage}");
            }
            let did = match targets.first() {
                Some(member) => Some(mod_member(&client, &cfg.bsky_api, member).await?),
                None => None,
            };
            let did = did.as_deref();
            let who = did
                .map(|d| d.to_string())
                .unwrap_or_else(|| "every member".to_string());
            if !confirmed {
                bail!("this removes the saved XP of {who}; run it again with --yes to confirm");
            }
            let mut store = levels::Store::load(&levels_path(&cfg))?;
            let removed = store.reset(&cfg.space_did, did, !session.dry_run)?;
            if session.dry_run {
                log(&format!(
                    "[dry run] would reset XP for {who} ({removed} entr{})",
                    if removed == 1 { "y" } else { "ies" }
                ));
            } else {
                log(&format!(
                    "reset XP for {who} ({removed} entr{})",
                    if removed == 1 { "y" } else { "ies" }
                ));
            }
            return Ok(());
        }
        _ => bail!("{usage}"),
    };
    if session.dry_run {
        log(&format!("[dry run] would save {saved}"));
    } else {
        log(&format!("saved {saved}"));
    }
    Ok(())
}

/// `clyde suggest list | show ID | decide ID STATUS [REASON...]`.
async fn suggest_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    let usage = "usage: clyde suggest list | show ID | decide ID STATUS [REASON...]";
    match args {
        [sub] if sub == "list" => {
            let all = suggestions::list(&client, &session).await?;
            let mut found = false;
            for stored in all
                .into_iter()
                .filter(|s| s.suggestion.space == cfg.space_did)
            {
                found = true;
                let (up, down) = suggestion_votes(&client, &session, &stored.suggestion).await;
                println!(
                    "{}  {}  👍 {up}  👎 {down}  {}  {}",
                    stored.rkey,
                    stored.suggestion.status.as_str(),
                    stored.suggestion.author,
                    stored.suggestion.text.replace('\n', " ")
                );
            }
            if !found {
                log("no suggestions found");
            }
            Ok(())
        }
        [sub, id] if sub == "show" => {
            let Some(suggestion) = suggestions::get(&client, &session, id).await? else {
                bail!("no suggestion with record key {id}");
            };
            println!("{}", serde_json::to_string_pretty(&suggestion.to_record())?);
            let (up, down) = suggestion_votes(&client, &session, &suggestion).await;
            println!("votes: 👍 {up}  👎 {down}");
            Ok(())
        }
        [sub, id, status, reason @ ..] if sub == "decide" => {
            let status = suggestions::SuggestionStatus::parse(status).ok_or_else(|| {
                anyhow!("status must be open, approved, denied, considered or implemented")
            })?;
            let Some(mut suggestion) = suggestions::get(&client, &session, id).await? else {
                bail!("no suggestion with record key {id}");
            };
            suggestion.status = status;
            suggestion.reason = Some(reason.join(" ")).filter(|r| !r.is_empty());
            match suggestions::record(&client, &session, &suggestion, id).await? {
                Write::Applied => {
                    log(&format!("suggestion {id} marked {}", status.as_str()));
                    if let Ok(Some(space_settings)) =
                        settings::get(&client, &session, &suggestion.space).await
                    {
                        if let Some(log_channel) = space_settings.suggestions_log_channel.as_ref() {
                            let reason_text = suggestion
                                .reason
                                .as_ref()
                                .map(|r| format!(": {r}"))
                                .unwrap_or_default();
                            let line = format!(
                                "suggestion {id} ({}) {}{reason_text}",
                                suggestion.author,
                                status.as_str()
                            );
                            if let Err(e) =
                                colibri::post_message(&client, &session, log_channel, &line).await
                            {
                                log(&format!("could not post the suggestion decision to the log channel: {e}"));
                            }
                        }
                    }
                }
                Write::DryRun => log(&format!(
                    "[dry run] would mark suggestion {id} as {}",
                    status.as_str()
                )),
            }
            Ok(())
        }
        _ => bail!("{usage}"),
    }
}

/// Current 👍 and 👎 votes on a suggestion's message. Reads fail to 0 with a log line, so listing still works.
async fn suggestion_votes(
    client: &reqwest::Client,
    session: &Session,
    suggestion: &suggestions::Suggestion,
) -> (u64, u64) {
    let target = colibri::MessageTarget {
        channel: suggestion.channel.clone(),
        uri: String::new(),
        author: session.did.clone(),
        rkey: suggestion.message.clone(),
    };
    let mut counts = [0u64; 2];
    for (i, emoji) in ["👍", "👎"].iter().enumerate() {
        match colibri::reaction_votes(client, session, &target, emoji, &session.did).await {
            Ok(n) => counts[i] = n,
            Err(e) => log(&format!(
                "could not read votes on suggestion {}: {e}",
                suggestion.message
            )),
        }
    }
    (counts[0], counts[1])
}

/// `clyde settings show` and `clyde settings set ROLE LIST`, for the bot's own repo.
/// Checks the setup and prints a report. Reads only; exits non-zero when a check fails.
async fn doctor_command() -> Result<()> {
    use clyde::doctor::{self, Check};
    let mut checks: Vec<Check> = Vec::new();
    let cfg: Config = match config::from_env() {
        Ok(cfg) => cfg,
        Err(e) => {
            println!(
                "{}",
                doctor::format_report(&[Check::fail("configuration", format!("{e:#}"))])
            );
            std::process::exit(1);
        }
    };
    checks.push(Check::pass(
        "configuration",
        format!("space {}", cfg.space_did),
    ));
    checks.extend(doctor::check_auth(&cfg));
    let client = http(cfg.ca_file.as_deref())?;
    let session = match login_cfg(&client, &cfg).await {
        Ok(session) => {
            checks.push(Check::pass(
                "sign-in",
                format!("{} on {}", session.did, session.pds),
            ));
            Some(session)
        }
        Err(e) => {
            checks.push(Check::fail("sign-in", format!("{e:#}")));
            None
        }
    };

    if let Some(session) = &session {
        match (
            colibri::list_members(&client, session, &cfg.space_did).await,
            colibri::list_roles(&client, session, &cfg.space_did).await,
        ) {
            (Ok(members), Ok(roles)) => {
                let (membership, bot_roles) = doctor::check_membership(&members, &session.did);
                checks.push(membership);
                if let Some(bot_roles) = &bot_roles {
                    if cfg.auth.allows(clyde::oauth::Module::Roles) {
                        checks.push(doctor::check_role_manage(bot_roles, &roles));
                    }
                }
                match settings::get(&client, session, &cfg.space_did).await {
                    Ok(stored) => {
                        checks.push(doctor::check_settings(stored.as_ref()));
                        if let Some(stored) = &stored {
                            if let Some(bot_roles) = &bot_roles {
                                checks.extend(doctor::check_roles(stored, &roles, bot_roles));
                            }
                            match colibri::text_channels(&client, session, &cfg.space_did).await {
                                Ok(channels) => {
                                    checks.extend(doctor::check_channels(stored, &channels))
                                }
                                Err(e) => checks.push(Check::fail(
                                    "channels",
                                    format!("could not list the space's channels: {e:#}"),
                                )),
                            }
                        }
                    }
                    Err(e) => checks.push(Check::fail(
                        "settings",
                        format!("could not read the stored settings: {e:#}"),
                    )),
                }
            }
            (members, roles) => {
                let e = members
                    .err()
                    .or(roles.err())
                    .map(|e| format!("{e:#}"))
                    .unwrap_or_default();
                checks.push(Check::fail(
                    "space",
                    format!("could not read the space's members and roles: {e}"),
                ));
            }
        }
        match colibri::events_token(&client, session).await {
            Ok(token) => {
                let url = format!("wss://{}/xrpc/{}", cfg.events_host, events::EVENTS_NSID);
                checks.push(
                    doctor::probe_socket(
                        "events socket",
                        &url,
                        Some(&token),
                        cfg.ca_file.as_deref(),
                    )
                    .await,
                );
            }
            Err(e) => checks.push(Check::fail(
                "events socket",
                format!("could not get an events token: {e:#}"),
            )),
        }
    }
    let host = std::env::var("COLIBRI_BOT_JETSTREAM_HOST")
        .unwrap_or_else(|_| jetstream::JETSTREAM_HOST.into());
    checks.push(
        doctor::probe_socket(
            "jetstream",
            &jetstream::subscribe_url(&host, None),
            None,
            cfg.ca_file.as_deref(),
        )
        .await,
    );

    println!("{}", doctor::format_report(&checks));
    if doctor::any_failed(&checks) {
        std::process::exit(1);
    }
    Ok(())
}

async fn settings_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    match args.first().map(String::as_str) {
        Some("show") => match settings::get(&client, &session, &cfg.space_did).await? {
            Some(s) => println!("{}", serde_json::to_string_pretty(&s.to_record())?),
            None => log("no settings stored for this space"),
        },
        Some("set") => {
            let usage = "usage: clyde settings set ROLE LIST_AT_URI [--announce CHANNEL] [--welcome CHANNEL] [--welcome-message TEXT] [--farewell CHANNEL] [--farewell-message TEXT] [--ban-message TEXT] [--birthday-channel CHANNEL] [--birthday-message TEXT] [--log CHANNEL] [--log-message-channel CHANNEL] [--log-member-channel CHANNEL] [--log-join-channel CHANNEL] [--log-server-channel CHANNEL] [--log-ignore-channel CHANNEL]... [--log-ignore-member MEMBER]... [--log-ignore-prefix PREFIX]... [--log-messages true|false] [--automod-ignore-channel CHANNEL]... [--automod-ignore-member MEMBER]... [--automod-ignore-role NAME]... [--automod-ignore-moderators true|false] [--warn-threshold N] [--warn-action kick|ban|tempban] [--warn-tempban DURATION] [--warn-window DURATION] [--automod-caps true|false] [--spam-max N] [--spam-window-secs N] [--automod-links true|false] [--automod-duplicates N] [--automod-mentions N] [--join-role NAME]... [--sticky-roles true|false] [--sticky-blacklist NAME]... [--automod-action log|hide|warn|kick|ban] [--automod-word WORD]... [--suggestions CHANNEL] [--suggestions-log CHANNEL] [--suggestions-anonymous true|false] [--reports CHANNEL] [--starboard CHANNEL] [--starboard-emoji EMOJI] [--starboard-threshold N] [--levels true|false] [--levels-xp-min N] [--levels-xp-max N] [--levels-cooldown SECONDS] [--levels-ignore-channel CHANNEL]... [--levels-ignore-role NAME]... [--levels-multiplier-channel CHANNEL=PERCENT]... [--levels-multiplier-role NAME=PERCENT]...";
            let [_, role, list, flags @ ..] = args else {
                bail!("{usage}")
            };
            // Flags replace one field each. Anything not given keeps its stored value.
            let mut stored = settings::get(&client, &session, &cfg.space_did)
                .await?
                .unwrap_or_else(|| settings::SpaceSettings {
                    space: cfg.space_did.clone(),
                    role_name: String::new(),
                    list: String::new(),
                    dids: vec![],
                    announce_channel: None,
                    welcome_channel: None,
                    farewell_channel: None,
                    log_channel: None,
                    log_message_channel: None,
                    log_member_channel: None,
                    log_join_channel: None,
                    log_server_channel: None,
                    log_ignore_channels: vec![],
                    log_ignore_members: vec![],
                    log_ignore_prefixes: vec![],
                    join_roles: vec![],
                    log_messages: false,
                    warn_threshold: None,
                    warn_action: None,
                    warn_tempban_secs: None,
                    warn_window_secs: None,
                    automod_ignore_channels: vec![],
                    automod_ignore_members: vec![],
                    automod_ignore_roles: vec![],
                    automod_ignore_moderators: false,
                    automod_caps: false,
                    automod_links: false,
                    automod_spam_max: None,
                    automod_duplicates: None,
                    automod_mentions: None,
                    automod_spam_window_secs: None,
                    commands: vec![],
                    welcome_message: None,
                    farewell_message: None,
                    ban_message: None,
                    birthday_channel: None,
                    birthday_message: None,
                    sticky_roles: false,
                    sticky_role_blacklist: vec![],
                    automod_words: vec![],
                    automod_action: None,
                    triggers: vec![],
                    reaction_roles: vec![],
                    timed_roles: vec![],
                    repeaters: vec![],
                    feeds: vec![],
                    levels_enabled: false,
                    levels_xp_min: None,
                    levels_xp_max: None,
                    levels_cooldown_seconds: None,
                    levels_rewards: vec![],
                    levels_ignore_channels: vec![],
                    levels_ignore_roles: vec![],
                    levels_multipliers: vec![],
                    suggestions_channel: None,
                    suggestions_log_channel: None,
                    suggestions_anonymous: false,
                    reports_channel: None,
                    starboard_channel: None,
                    starboard_emoji: None,
                    starboard_threshold: None,
                });
            let mut rest = flags.iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().cloned();
                match (flag.as_str(), value) {
                    ("--announce", Some(channel)) => stored.announce_channel = Some(channel),
                    ("--welcome", Some(channel)) => stored.welcome_channel = Some(channel),
                    ("--welcome-message", Some(message)) => stored.welcome_message = Some(message),
                    ("--farewell", Some(channel)) => stored.farewell_channel = Some(channel),
                    ("--farewell-message", Some(message)) => {
                        stored.farewell_message = Some(message)
                    }
                    ("--ban-message", Some(message)) => stored.ban_message = Some(message),
                    ("--birthday-channel", Some(channel)) => {
                        stored.birthday_channel = Some(channel)
                    }
                    ("--birthday-message", Some(message)) => {
                        stored.birthday_message = Some(message)
                    }
                    ("--log", Some(channel)) => stored.log_channel = Some(channel),
                    ("--log-message-channel", Some(channel)) => {
                        stored.log_message_channel = Some(channel)
                    }
                    ("--log-member-channel", Some(channel)) => {
                        stored.log_member_channel = Some(channel)
                    }
                    ("--log-join-channel", Some(channel)) => {
                        stored.log_join_channel = Some(channel)
                    }
                    ("--log-server-channel", Some(channel)) => {
                        stored.log_server_channel = Some(channel)
                    }
                    ("--automod-ignore-channel", Some(channel)) => {
                        if !stored.automod_ignore_channels.contains(&channel) {
                            stored.automod_ignore_channels.push(channel);
                        }
                    }
                    ("--automod-ignore-member", Some(member)) => {
                        let did = mod_member(&client, &cfg.bsky_api, &member).await?;
                        if !stored.automod_ignore_members.contains(&did) {
                            stored.automod_ignore_members.push(did);
                        }
                    }
                    ("--automod-ignore-role", Some(role)) => {
                        if !stored.automod_ignore_roles.contains(&role) {
                            stored.automod_ignore_roles.push(role);
                        }
                    }
                    ("--automod-ignore-moderators", Some(value)) => {
                        stored.automod_ignore_moderators = value.parse::<bool>().map_err(|_| {
                            anyhow!("--automod-ignore-moderators takes true or false")
                        })?
                    }
                    ("--log-ignore-channel", Some(channel)) => {
                        if !stored.log_ignore_channels.contains(&channel) {
                            stored.log_ignore_channels.push(channel);
                        }
                    }
                    ("--log-ignore-member", Some(member)) => {
                        let did = mod_member(&client, &cfg.bsky_api, &member).await?;
                        if !stored.log_ignore_members.contains(&did) {
                            stored.log_ignore_members.push(did);
                        }
                    }
                    ("--log-ignore-prefix", Some(prefix)) => {
                        if !stored.log_ignore_prefixes.contains(&prefix) {
                            stored.log_ignore_prefixes.push(prefix);
                        }
                    }
                    ("--spam-max", Some(value)) => {
                        stored.automod_spam_max = Some(
                            value
                                .parse::<usize>()
                                .map_err(|_| anyhow!("--spam-max takes a number"))?,
                        )
                    }
                    ("--automod-duplicates", Some(value)) => {
                        let max: usize = value.parse().map_err(|_| {
                            anyhow!("--automod-duplicates takes a number (0 turns the rule off)")
                        })?;
                        stored.automod_duplicates = (max != 0).then_some(max);
                    }
                    ("--automod-mentions", Some(value)) => {
                        let max: usize = value.parse().map_err(|_| {
                            anyhow!("--automod-mentions takes a number (0 turns the rule off)")
                        })?;
                        stored.automod_mentions = (max != 0).then_some(max);
                    }
                    ("--spam-window-secs", Some(value)) => {
                        stored.automod_spam_window_secs = Some(
                            value
                                .parse::<u64>()
                                .map_err(|_| anyhow!("--spam-window-secs takes a number"))?,
                        )
                    }
                    ("--automod-caps", Some(value)) => {
                        stored.automod_caps = value
                            .parse::<bool>()
                            .map_err(|_| anyhow!("--automod-caps takes true or false"))?
                    }
                    ("--automod-links", Some(value)) => {
                        stored.automod_links = value
                            .parse::<bool>()
                            .map_err(|_| anyhow!("--automod-links takes true or false"))?
                    }
                    ("--log-messages", Some(value)) => {
                        stored.log_messages = value
                            .parse::<bool>()
                            .map_err(|_| anyhow!("--log-messages takes true or false"))?
                    }
                    ("--join-role", Some(name)) => {
                        if !stored.join_roles.contains(&name) {
                            stored.join_roles.push(name);
                        }
                    }
                    ("--sticky-roles", Some(value)) => {
                        stored.sticky_roles = value
                            .parse::<bool>()
                            .map_err(|_| anyhow!("--sticky-roles takes true or false"))?
                    }
                    ("--sticky-blacklist", Some(name)) => {
                        if !stored.sticky_role_blacklist.contains(&name) {
                            stored.sticky_role_blacklist.push(name);
                        }
                    }
                    ("--automod-action", Some(value)) => {
                        stored.automod_action =
                            Some(settings::AutomodAction::parse(&value).ok_or_else(|| {
                                anyhow!("--automod-action takes log, hide, warn, kick or ban")
                            })?);
                    }
                    ("--warn-threshold", Some(value)) => {
                        let count = value.parse::<u32>().map_err(|_| {
                            anyhow!("--warn-threshold takes a number, or 0 to turn it off")
                        })?;
                        if count == 0 {
                            stored.warn_threshold = None;
                            stored.warn_action = None;
                            stored.warn_tempban_secs = None;
                        } else {
                            stored.warn_threshold = Some(count);
                        }
                    }
                    ("--warn-action", Some(value)) => {
                        stored.warn_action =
                            Some(settings::WarnAction::parse(&value).ok_or_else(|| {
                                anyhow!("--warn-action takes kick, ban or tempban")
                            })?);
                    }
                    ("--warn-tempban", Some(value)) => {
                        stored.warn_tempban_secs = Some(duration::parse_duration(&value)?)
                    }
                    ("--warn-window", Some(value)) => {
                        stored.warn_window_secs = if value == "0" {
                            None
                        } else {
                            Some(duration::parse_duration(&value)?)
                        };
                    }
                    ("--automod-word", Some(word)) => {
                        let word = word.trim().to_lowercase();
                        if !word.is_empty() && !stored.automod_words.contains(&word) {
                            stored.automod_words.push(word);
                        }
                    }
                    ("--suggestions", Some(channel)) => stored.suggestions_channel = Some(channel),
                    ("--suggestions-log", Some(channel)) => {
                        stored.suggestions_log_channel = Some(channel)
                    }
                    ("--suggestions-anonymous", Some(value)) => {
                        stored.suggestions_anonymous = value
                            .parse::<bool>()
                            .map_err(|_| anyhow!("--suggestions-anonymous takes true or false"))?;
                    }
                    ("--reports", Some(channel)) => stored.reports_channel = Some(channel),
                    ("--starboard", Some(channel)) => stored.starboard_channel = Some(channel),
                    ("--starboard-emoji", Some(emoji)) => stored.starboard_emoji = Some(emoji),
                    ("--starboard-threshold", Some(value)) => {
                        let threshold: u64 = value
                            .parse()
                            .map_err(|_| anyhow!("--starboard-threshold takes a whole number"))?;
                        if threshold == 0 {
                            bail!("--starboard-threshold must be at least 1");
                        }
                        stored.starboard_threshold = Some(threshold);
                    }
                    ("--levels", Some(value)) => {
                        stored.levels_enabled = value
                            .parse::<bool>()
                            .map_err(|_| anyhow!("--levels takes true or false"))?;
                    }
                    ("--levels-xp-min", Some(value)) => {
                        let xp: u64 = value
                            .parse()
                            .map_err(|_| anyhow!("--levels-xp-min takes a whole number"))?;
                        if xp == 0 {
                            bail!("--levels-xp-min must be at least 1");
                        }
                        stored.levels_xp_min = Some(xp);
                    }
                    ("--levels-xp-max", Some(value)) => {
                        let xp: u64 = value
                            .parse()
                            .map_err(|_| anyhow!("--levels-xp-max takes a whole number"))?;
                        if xp == 0 {
                            bail!("--levels-xp-max must be at least 1");
                        }
                        stored.levels_xp_max = Some(xp);
                    }
                    ("--levels-ignore-channel", Some(channel)) => {
                        if !stored.levels_ignore_channels.contains(&channel) {
                            stored.levels_ignore_channels.push(channel);
                        }
                    }
                    ("--levels-ignore-role", Some(role)) => {
                        if !stored.levels_ignore_roles.contains(&role) {
                            stored.levels_ignore_roles.push(role);
                        }
                    }
                    ("--levels-multiplier-channel", Some(value))
                    | ("--levels-multiplier-role", Some(value)) => {
                        let (target, raw) = value.rsplit_once('=').ok_or_else(|| {
                            anyhow!("{flag} takes TARGET=PERCENT, for example {flag} Regulars=150")
                        })?;
                        let percent: u64 = raw.trim().parse().map_err(|_| {
                            anyhow!("{flag} percent must be a whole number from 10 to 500")
                        })?;
                        let by_channel = flag == "--levels-multiplier-channel";
                        stored.levels_multipliers.retain(|m| {
                            if by_channel {
                                m.channel.as_deref() != Some(target)
                            } else {
                                m.role.as_deref().map(str::to_lowercase)
                                    != Some(target.to_lowercase())
                            }
                        });
                        stored.levels_multipliers.push(settings::LevelMultiplier {
                            channel: by_channel.then(|| target.to_string()),
                            role: (!by_channel).then(|| target.to_string()),
                            percent,
                        });
                    }
                    ("--levels-cooldown", Some(value)) => {
                        let seconds: u64 = value.parse().map_err(|_| {
                            anyhow!("--levels-cooldown takes a whole number of seconds")
                        })?;
                        if seconds == 0 {
                            bail!("--levels-cooldown must be at least 1 second");
                        }
                        stored.levels_cooldown_seconds = Some(seconds);
                    }
                    _ => bail!("{usage}"),
                }
            }
            let list = if list.starts_with("at://") {
                list.clone()
            } else {
                bluesky::resolve_list_uri(&client, &cfg.bsky_api, list).await?
            };
            let record = settings::SpaceSettings {
                role_name: role.clone(),
                list,
                ..stored
            };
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
    /// Record keys of the roles granted to every joiner.
    join_role_keys: Vec<String>,
    /// Record keys of roles that currently exist in the space.
    role_keys: HashSet<String>,
    /// Role names by record key, for readable role-change logs.
    role_names: HashMap<String, String>,
    list_uri: String,
    bsky_api: String,
    plc_url: String,
    /// Custom `!name` replies, read when clyde starts.
    commands: Vec<settings::Command>,
    /// Keyword triggers, read when clyde starts.
    triggers: Vec<settings::Trigger>,
    /// Text channels (space-refs) where commands are answered and messages are logged.
    channels: Vec<String>,
    /// Channel names by space-ref, for readable server logs.
    channel_names: HashMap<String, String>,
    /// Logging channels and ignore filters, read when clyde starts.
    logging: logging::LogConfig,
    /// Whether roles are remembered and restored when members rejoin.
    sticky_enabled: bool,
    /// Role keys sticky roles never restores.
    sticky_blacklist: HashSet<String>,
    sticky: sticky::StickyRoles,
    /// Latest known role set per member, used to remember roles when they leave.
    member_roles: std::collections::HashMap<String, Vec<String>>,
    /// Recent message text by at-uri, for edit and delete logging.
    messages: message_cache::MessageCache,
    /// Members banned recently, and when. Their goodbye is replaced by the ban message, for a short window only.
    banned_recently: std::collections::HashMap<String, std::time::Instant>,
    /// Reaction-role bindings resolved to role record keys.
    reaction_bindings: Vec<reaction_roles::Binding>,
    /// Delayed join roles resolved to role record keys.
    timed_roles: Vec<TimedRoleBinding>,
    /// Repeating scheduled messages, read when clyde starts.
    repeaters: Vec<settings::Repeater>,
    /// Persisted next-run state for repeaters.
    repeater_state: repeaters::Store,
    /// External feed subscriptions, read when clyde starts.
    feeds: Vec<settings::Feed>,
    /// Persisted feed dedupe state.
    feed_state: feeds::Store,
    /// Whether message XP and levels commands are enabled.
    levels_enabled: bool,
    /// XP range and cooldown per eligible message.
    levels_rules: levels::Rules,
    /// Channels and roles where XP is ignored or scaled.
    levels_controls: levels::Controls,
    /// Member roles for the role-based XP controls, refreshed at most once a minute.
    role_cache: RoleCache,
    /// Level role rewards resolved to role record keys.
    level_rewards: Vec<LevelRewardBinding>,
    /// Persisted XP and leaderboard state.
    levels_store: levels::Store,
    /// Where `!suggest` posts suggestions, if configured.
    suggestions_channel: Option<String>,
    /// Where suggestion decisions are logged, if configured.
    suggestions_log_channel: Option<String>,
    /// Whether posted suggestions hide their author.
    suggestions_anonymous: bool,
    /// Where `!report` posts member reports, if configured.
    reports_channel: Option<String>,
    /// Custom welcome template, for `!testgreet`.
    welcome_message: Option<String>,
    /// Pending timed-role and temporary-moderation tasks.
    schedule: schedule::Schedule,
    /// Birthday channel and message template, from the space settings.
    birthday_channel: Option<String>,
    birthday_message: Option<String>,
    /// Members' birthdays, kept in a local file.
    birthdays: birthdays::Birthdays,
    /// Channel where starred messages are echoed, if configured.
    starboard_channel: Option<String>,
    /// Emoji that counts as a star.
    starboard_emoji: String,
    /// Stars needed before a message is echoed.
    starboard_threshold: u64,
    /// Persisted source-message to starboard-message mappings.
    starboard: starboard::Store,
}

#[derive(Clone)]
struct TimedRoleBinding {
    role_key: String,
    delay_seconds: u64,
}

#[derive(Clone)]
struct LevelRewardBinding {
    level: u64,
    role_key: String,
    role_name: String,
}

/// The state file for `cfg`'s space. The primary space keeps `path`. Other spaces get their own
/// file, with the space DID before the extension, so spaces never share a state file.
fn space_file(cfg: &Config, path: std::path::PathBuf) -> std::path::PathBuf {
    config::space_state_file(&cfg.space_dids, &cfg.space_did, path)
}

fn schedule_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_SCHEDULE_FILE")
                .unwrap_or_else(|_| ".clyde-schedule.json".into()),
        ),
    )
}

fn birthdays_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_BIRTHDAYS_FILE")
                .unwrap_or_else(|_| ".clyde-birthdays.json".into()),
        ),
    )
}

fn starboard_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_STARBOARD_FILE")
                .unwrap_or_else(|_| ".clyde-starboard.json".into()),
        ),
    )
}

fn repeaters_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_REPEATERS_FILE")
                .unwrap_or_else(|_| ".clyde-repeaters.json".into()),
        ),
    )
}

fn feeds_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_FEEDS_FILE").unwrap_or_else(|_| ".clyde-feeds.json".into()),
        ),
    )
}

fn levels_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_LEVELS_FILE")
                .unwrap_or_else(|_| ".clyde-levels.json".into()),
        ),
    )
}

/// How long after a ban event the member's leave event is treated as part of the ban.
const BAN_GOODBYE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

fn messages_path(cfg: &Config) -> std::path::PathBuf {
    space_file(
        cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_MESSAGES_FILE")
                .unwrap_or_else(|_| ".clyde-messages.json".into()),
        ),
    )
}

impl Bot {
    fn lookup(&self) -> welcome::Lookup<'_> {
        welcome::Lookup {
            bsky_api: &self.bsky_api,
            plc_url: &self.plc_url,
        }
    }

    fn role_label(&self, rkey: &str) -> String {
        self.role_names
            .get(rkey)
            .cloned()
            .unwrap_or_else(|| rkey.to_string())
    }

    /// Writes a log entry using the start-up logging config. Failures are logged, not fatal.
    async fn log_event(&self, entry: logging::LogEntry<'_>) {
        match logging::log_event(&self.client, &self.session, &self.logging, entry).await {
            Ok(Some(Write::Applied)) | Ok(None) => {}
            Ok(Some(Write::DryRun)) => log(&format!(
                "[dry run] would log {}: {}",
                entry.category.as_str(),
                entry.line
            )),
            Err(e) => log(&format!(
                "could not write to the {} log channel: {e}",
                entry.category.as_str()
            )),
        }
    }

    /// Reads the list afresh and grants the role to every listed member who lacks it.
    async fn reconcile(&mut self) -> Result<Outcome> {
        let listed: HashSet<String> =
            bluesky::fetch_list_members(&self.client, &self.bsky_api, &self.list_uri)
                .await?
                .into_iter()
                .collect();
        log(&format!("listed {} member(s)", listed.len()));
        if !allows(self, clyde::oauth::Module::Roles) {
            for member in colibri::list_members(&self.client, &self.session, &self.space).await? {
                self.member_roles.insert(member.did, member.roles);
            }
            self.sticky.prune(sticky::now_secs());
            return Ok(Outcome::default());
        }
        let (outcome, members) = grant::reconcile_members(
            &self.client,
            &self.session,
            &self.space,
            &listed,
            &self.role_key,
            &log,
        )
        .await?;
        for member in members {
            self.member_roles.insert(member.did, member.roles);
        }
        self.sticky.prune(sticky::now_secs());
        Ok(outcome)
    }

    /// Grants join roles, the list role and remembered sticky roles to a member who has just joined.
    async fn on_join(&mut self, did: &str, roles: &[String]) -> Result<()> {
        if !allows(self, clyde::oauth::Module::Roles) {
            self.member_roles.insert(did.to_string(), roles.to_vec());
            return Ok(());
        }
        let listed: HashSet<String> =
            bluesky::fetch_list_members(&self.client, &self.bsky_api, &self.list_uri)
                .await?
                .into_iter()
                .collect();
        let mut grants = self.join_role_keys.clone();
        if listed.contains(did) {
            grants.push(self.role_key.clone());
        }
        if self.sticky_enabled {
            let saved =
                self.sticky
                    .roles_for(&self.space, did, sticky::now_secs(), &self.sticky_blacklist);
            for key in saved {
                if self.role_keys.contains(&key) && !grants.contains(&key) {
                    grants.push(key);
                }
            }
        }
        match grant::roles_after_join(roles, &grants) {
            Some(next) => match colibri::set_member_roles(
                &self.client,
                &self.session,
                &self.space,
                did,
                &next,
            )
            .await?
            {
                colibri::Write::Applied => {
                    log(&format!("role applied on join for {did}"));
                    self.member_roles.insert(did.to_string(), next);
                    if self.sticky_enabled && !self.session.dry_run {
                        if let Err(e) = self.sticky.forget(&self.space, did) {
                            log(&format!("could not clear sticky roles for {did}: {e}"));
                        }
                    }
                }
                colibri::Write::DryRun => {
                    log(&format!("[dry run] would apply role on join for {did}"))
                }
            },
            None => {
                self.member_roles.insert(did.to_string(), roles.to_vec());
                if self.sticky_enabled && !self.session.dry_run {
                    if let Err(e) = self.sticky.forget(&self.space, did) {
                        log(&format!("could not clear sticky roles for {did}: {e}"));
                    }
                }
            }
        }
        let effective = self
            .member_roles
            .get(did)
            .cloned()
            .unwrap_or_else(|| roles.to_vec());
        let timed_roles = self.timed_roles.clone();
        let now = schedule::now_secs();
        for tr in timed_roles {
            if effective.contains(&tr.role_key) {
                continue;
            }
            if self.session.dry_run {
                log(&format!(
                    "[dry run] would schedule role {} for {did} in {}s",
                    tr.role_key, tr.delay_seconds
                ));
                continue;
            }
            let task = schedule::Task {
                id: schedule::new_task_id(),
                due_at: now.saturating_add(tr.delay_seconds),
                space: self.space.clone(),
                subject: did.to_string(),
                action: schedule::TaskAction::AddRole {
                    role_key: tr.role_key.clone(),
                },
                created_at: now,
            };
            match self.schedule.upsert(task) {
                Ok(()) => log(&format!(
                    "scheduled role {} for {did} in {}s",
                    tr.role_key, tr.delay_seconds
                )),
                Err(e) => log(&format!(
                    "could not schedule role {} for {did}: {e}",
                    tr.role_key
                )),
            }
        }
        Ok(())
    }
}

/// Applies reaction-role and starboard changes for a reaction event.
async fn handle_reaction(
    bot: &mut Bot,
    channel: &str,
    actor: &str,
    emoji: &str,
    target_did: &str,
    target_rkey: &str,
    added: bool,
) {
    handle_reaction_role(bot, channel, actor, emoji, target_rkey, added).await;
    handle_starboard_reaction(bot, channel, emoji, target_did, target_rkey).await;
}

/// Applies reaction-role changes for a reaction event, preserving the full role set.
async fn handle_reaction_role(
    bot: &mut Bot,
    channel: &str,
    actor: &str,
    emoji: &str,
    target_rkey: &str,
    added: bool,
) {
    let matches = bot
        .reaction_bindings
        .iter()
        .any(|b| b.channel == channel && b.message == target_rkey && b.emoji == emoji);
    if !matches {
        return;
    }
    let members = match colibri::list_members(&bot.client, &bot.session, &bot.space).await {
        Ok(members) => members,
        Err(e) => {
            log(&format!("could not read members for a reaction role: {e}"));
            return;
        }
    };
    let Some(member) = members.into_iter().find(|m| m.did == actor) else {
        return;
    };
    let Some(next) = reaction_roles::plan(
        &bot.reaction_bindings,
        channel,
        target_rkey,
        emoji,
        added,
        &member.roles,
    ) else {
        return;
    };
    match colibri::set_member_roles(&bot.client, &bot.session, &bot.space, actor, &next).await {
        Ok(Write::Applied) => {
            log(&format!("reaction role updated for {actor} in {channel}"));
            bot.member_roles.insert(actor.to_string(), next);
        }
        Ok(Write::DryRun) => log(&format!(
            "[dry run] would update reaction roles for {actor} in {channel}"
        )),
        Err(e) => log(&format!("could not update reaction roles for {actor}: {e}")),
    }
}

/// Reads the source text of a starred message from cache, falling back to its channel.
async fn starboard_source_text(
    bot: &Bot,
    target: &colibri::MessageTarget,
    uri: &str,
) -> Option<String> {
    if let Some(text) = bot.messages.get(uri).map(|m| m.text.clone()) {
        return Some(text);
    }
    match colibri::message_text(&bot.client, &bot.session, target).await {
        Ok(text) => Some(text),
        Err(e) => {
            log(&format!("could not read starred message {uri}: {e}"));
            None
        }
    }
}

/// Adds, updates or removes a starboard entry after a star reaction changes.
async fn handle_starboard_reaction(
    bot: &mut Bot,
    channel: &str,
    emoji: &str,
    target_did: &str,
    target_rkey: &str,
) {
    let Some(starboard_channel) = bot.starboard_channel.clone() else {
        return;
    };
    if emoji != bot.starboard_emoji || channel == starboard_channel {
        return;
    }
    let uri = colibri::message_uri(channel, target_did, target_rkey);
    // An echo left in an earlier starboard channel is not a message to echo.
    if target_did == bot.session.did && bot.starboard.is_echo(&bot.space, channel, target_rkey) {
        return;
    }
    let existing = bot.starboard.get(&bot.space, &uri).cloned();
    let target = colibri::MessageTarget {
        channel: channel.to_string(),
        uri: uri.clone(),
        author: target_did.to_string(),
        rkey: target_rkey.to_string(),
    };
    let count =
        match colibri::reaction_count(&bot.client, &bot.session, &target, &bot.starboard_emoji)
            .await
        {
            Ok(count) => count,
            Err(e) => {
                log(&format!("could not count stars on {uri}: {e}"));
                return;
            }
        };
    match starboard::decide(
        count,
        bot.starboard_threshold,
        existing
            .as_ref()
            .map(|e| (e.count, e.starboard_channel.as_str())),
        &starboard_channel,
    ) {
        starboard::Decision::None => {}
        starboard::Decision::Post { count } | starboard::Decision::Move { count } => {
            let Some(text) = starboard_source_text(bot, &target, &uri).await else {
                return;
            };
            let body =
                starboard::entry_text(&bot.starboard_emoji, count, target_did, channel, &text);
            let posted = match colibri::post_message_ref(
                &bot.client,
                &bot.session,
                &starboard_channel,
                &body,
            )
            .await
            {
                Ok(posted) => posted,
                Err(e) => {
                    log(&format!("could not post {uri} to the starboard: {e}"));
                    return;
                }
            };
            match posted.write {
                Write::DryRun => log(&format!(
                    "[dry run] would add a starboard entry for {uri} ({count} {})",
                    bot.starboard_emoji
                )),
                Write::Applied => {
                    // Only a move has an earlier entry.
                    let left_behind = existing.as_ref().map_or_else(Vec::new, |old| {
                        let mut all = old.left_behind.clone();
                        all.push((old.starboard_channel.clone(), old.starboard_rkey.clone()));
                        all
                    });
                    let entry = starboard::Entry {
                        left_behind,
                        space: bot.space.clone(),
                        source_uri: uri.clone(),
                        source_channel: channel.to_string(),
                        source_author: target_did.to_string(),
                        source_rkey: target_rkey.to_string(),
                        starboard_channel: starboard_channel.clone(),
                        starboard_rkey: posted.rkey,
                        starboard_created_at: clyde::time::now_iso(),
                        count,
                    };
                    match bot.starboard.upsert(entry.clone()) {
                        Ok(()) => log(&format!(
                            "starboard entry {} for {uri} ({count} {})",
                            if existing.is_some() { "moved" } else { "added" },
                            bot.starboard_emoji
                        )),
                        Err(e) => {
                            log(&format!("could not save starboard entry for {uri}: {e}"));
                            return;
                        }
                    }
                    // Old echoes go last, and only once their replacement is
                    // known to exist, so a move never leaves none.
                    if posted.confirmed {
                        delete_left_behind(bot, entry).await;
                    } else if let Some(old) = existing {
                        log(&format!(
                            "no reply when moving {uri}, so the old echo {} in {} is kept",
                            old.starboard_rkey, old.starboard_channel
                        ));
                    }
                }
            }
        }
        starboard::Decision::Update { count } => {
            let Some(entry) = existing else {
                return;
            };
            let Some(text) = starboard_source_text(bot, &target, &uri).await else {
                return;
            };
            let body = starboard::entry_text(
                &bot.starboard_emoji,
                count,
                &entry.source_author,
                &entry.source_channel,
                &text,
            );
            match colibri::update_message(
                &bot.client,
                &bot.session,
                &entry.starboard_channel,
                &entry.starboard_rkey,
                &body,
                &entry.starboard_created_at,
            )
            .await
            {
                Ok(Write::Applied) => {
                    let mut updated = entry;
                    updated.count = count;
                    match bot.starboard.upsert(updated.clone()) {
                        Ok(()) => log(&format!(
                            "starboard entry updated for {uri} ({count} {})",
                            bot.starboard_emoji
                        )),
                        Err(e) => log(&format!("could not save starboard entry for {uri}: {e}")),
                    }
                    delete_left_behind(bot, updated).await;
                }
                Ok(Write::DryRun) => log(&format!(
                    "[dry run] would update the starboard entry for {uri} ({count} {})",
                    bot.starboard_emoji
                )),
                Err(e) => log(&format!(
                    "could not update the starboard entry for {uri}: {e}"
                )),
            }
        }
        starboard::Decision::Remove => {
            let Some(entry) = existing else {
                return;
            };
            remove_starboard_entry(bot, entry, "below threshold").await;
        }
    }
}

/// Deletes the echoes that moves left behind, keeping any that fail so a later
/// update can retry them.
async fn delete_left_behind(bot: &mut Bot, mut entry: starboard::Entry) {
    if entry.left_behind.is_empty() {
        return;
    }
    let mut kept = Vec::new();
    for (channel, rkey) in std::mem::take(&mut entry.left_behind) {
        match colibri::delete_message(&bot.client, &bot.session, &channel, &rkey).await {
            Ok(Write::Applied) => {}
            Ok(Write::DryRun) => kept.push((channel, rkey)),
            Err(e) if clyde::atp::has_code(&e, "RecordNotFound") => {}
            Err(e) => {
                log(&format!(
                    "could not delete the old echo {rkey} in {channel}: {e}"
                ));
                kept.push((channel, rkey));
            }
        }
    }
    entry.left_behind = kept;
    let uri = entry.source_uri.clone();
    if let Err(e) = bot.starboard.upsert(entry) {
        log(&format!("could not save starboard entry for {uri}: {e}"));
    }
}

/// Deletes the echoed message and drops its persistent mapping.
async fn remove_starboard_entry(bot: &mut Bot, entry: starboard::Entry, reason: &str) {
    // The entry goes below, so this is the last try; failures are logged.
    delete_left_behind(bot, entry.clone()).await;
    match colibri::delete_message(
        &bot.client,
        &bot.session,
        &entry.starboard_channel,
        &entry.starboard_rkey,
    )
    .await
    {
        Ok(Write::Applied) => match bot.starboard.remove(&bot.space, &entry.source_uri) {
            Ok(_) => log(&format!(
                "starboard entry removed for {} ({reason})",
                entry.source_uri
            )),
            Err(e) => log(&format!(
                "could not remove starboard mapping for {}: {e}",
                entry.source_uri
            )),
        },
        Ok(Write::DryRun) => log(&format!(
            "[dry run] would remove the starboard entry for {} ({reason})",
            entry.source_uri
        )),
        Err(e) if clyde::atp::has_code(&e, "RecordNotFound") => {
            let _ = bot.starboard.remove(&bot.space, &entry.source_uri);
            log(&format!(
                "starboard message for {} was already gone; mapping removed ({reason})",
                entry.source_uri
            ));
        }
        Err(e) => log(&format!(
            "could not remove the starboard entry for {}: {e}",
            entry.source_uri
        )),
    }
}

/// Handles `!suggest`: posts the idea with vote reactions and stores a suggestion record.
async fn handle_suggestion(bot: &Bot, author: &str, idea: &str) {
    let Some(channel) = bot.suggestions_channel.as_ref() else {
        log(&format!("!suggest from {author} ignored: no suggestions channel configured (use --suggestions CHANNEL)"));
        return;
    };
    let idea = idea.trim();
    if idea.is_empty() || idea.chars().count() > 1000 {
        log(&format!(
            "!suggest from {author} ignored: suggestion must be 1 to 1000 characters"
        ));
        return;
    }
    let body = if bot.suggestions_anonymous {
        format!("💡 Anonymous suggestion:\n{idea}")
    } else {
        format!("💡 Suggestion from {author}:\n{idea}")
    };
    let posted = match colibri::post_message_ref(&bot.client, &bot.session, channel, &body).await {
        Ok(posted) => posted,
        Err(e) => {
            log(&format!("could not post a suggestion from {author}: {e}"));
            return;
        }
    };
    let target = colibri::MessageTarget {
        channel: channel.clone(),
        uri: posted.uri.clone(),
        author: bot.session.did.clone(),
        rkey: posted.rkey.clone(),
    };
    for emoji in ["👍", "👎"] {
        if let Err(e) = colibri::add_reaction(&bot.client, &bot.session, &target, emoji).await {
            log(&format!(
                "could not add a vote reaction to suggestion {}: {e}",
                posted.rkey
            ));
        }
    }
    match posted.write {
        Write::Applied => log(&format!(
            "posted suggestion {} from {author} in {channel}",
            posted.rkey
        )),
        Write::DryRun => log(&format!(
            "[dry run] would post suggestion from {author} in {channel}"
        )),
    }
    let suggestion = suggestions::Suggestion {
        space: bot.space.clone(),
        channel: channel.clone(),
        message: posted.rkey.clone(),
        author: author.to_string(),
        text: idea.to_string(),
        status: suggestions::SuggestionStatus::Open,
        reason: None,
        created_at: clyde::time::now_iso(),
    };
    let rkey = colibri::next_tid();
    match suggestions::record(&bot.client, &bot.session, &suggestion, &rkey).await {
        Ok(Write::Applied) => log(&format!("stored suggestion {rkey}")),
        Ok(Write::DryRun) => log(&format!("[dry run] would store suggestion {rkey}")),
        Err(e) => log(&format!("could not store suggestion for {author}: {e}")),
    }
    if let Some(log_channel) = bot
        .suggestions_log_channel
        .as_ref()
        .filter(|c| *c != channel)
    {
        let line = format!("suggestion {} from {author}: {idea}", posted.rkey);
        if let Err(e) = colibri::post_message(&bot.client, &bot.session, log_channel, &line).await {
            log(&format!("could not log suggestion {}: {e}", posted.rkey));
        }
    }
}

/// Commands that need the bot's schedule, so they are handled here and not in
/// the shared dispatcher. A custom command of the same name takes precedence.
enum TimedCommand {
    Remind(reminders::RemindCommand),
    Poll(Result<polls::Poll, String>),
}

fn timed_command(bot: &Bot, text: &str) -> Option<TimedCommand> {
    if commands::find_command(&bot.commands, text).is_some() {
        return None;
    }
    if let Some(command) = reminders::parse(text) {
        return Some(TimedCommand::Remind(command));
    }
    polls::parse(text).map(TimedCommand::Poll)
}

/// Reminders this member has pending in the space, soonest first.
fn pending_reminders<'a>(bot: &'a Bot, did: &str) -> Vec<&'a schedule::Task> {
    bot.schedule
        .all()
        .iter()
        .filter(|t| {
            t.space == bot.space
                && t.subject == did
                && matches!(t.action, schedule::TaskAction::Remind { .. })
        })
        .collect()
}

/// Handles `!remind`, `!reminders` and `!remind cancel`. Replies are public, so
/// the listing shows IDs and times, not reminder text.
async fn handle_reminder(
    bot: &mut Bot,
    channel: &str,
    author: &str,
    command: reminders::RemindCommand,
) {
    use reminders::RemindCommand as Cmd;
    let reply = match command {
        Cmd::Usage => reminders::REMIND_USAGE.to_string(),
        Cmd::List => {
            let mine = pending_reminders(bot, author);
            if mine.is_empty() {
                "You have no pending reminders.".to_string()
            } else {
                let now = schedule::now_secs();
                let lines: Vec<String> = mine
                    .iter()
                    .map(|t| format!("{} due in {} min", t.id, t.due_at.saturating_sub(now) / 60))
                    .collect();
                format!("Your reminders:\n{}", lines.join("\n"))
            }
        }
        Cmd::Cancel(id) => {
            let owned = pending_reminders(bot, author).iter().any(|t| t.id == id);
            if !owned {
                format!("No pending reminder {id} of yours.")
            } else if bot.session.dry_run {
                format!("[dry run] would cancel reminder {id}")
            } else {
                match bot.schedule.remove(&id) {
                    Ok(_) => format!("Cancelled reminder {id}."),
                    Err(e) => {
                        log(&format!("could not cancel reminder {id}: {e}"));
                        "Could not cancel that reminder.".to_string()
                    }
                }
            }
        }
        Cmd::Set { delay, text } => {
            let pending = pending_reminders(bot, author).len();
            match reminders::validate_new(&delay, &text, pending) {
                Err(e) => format!("Could not set the reminder: {e}"),
                Ok(seconds) => {
                    let now = schedule::now_secs();
                    let id = schedule::new_task_id();
                    let task = schedule::Task {
                        id: id.clone(),
                        due_at: now.saturating_add(seconds),
                        space: bot.space.clone(),
                        subject: author.to_string(),
                        action: schedule::TaskAction::Remind {
                            channel: channel.to_string(),
                            text: text.trim().to_string(),
                            note: id.clone(),
                        },
                        created_at: now,
                    };
                    if bot.session.dry_run {
                        format!("[dry run] would set reminder {id} for {delay}")
                    } else {
                        match bot.schedule.upsert(task) {
                            Ok(()) => format!("Reminder {id} set for {delay}."),
                            Err(e) => {
                                log(&format!("could not save a reminder for {author}: {e}"));
                                "Could not save the reminder.".to_string()
                            }
                        }
                    }
                }
            }
        }
    };
    if let Err(e) = colibri::post_message(&bot.client, &bot.session, channel, &reply).await {
        log(&format!(
            "could not reply to a reminder command from {author}: {e}"
        ));
    }
}

/// Handles `!poll`: posts the question with numbered reactions, and schedules
/// the result when the poll has a duration.
async fn handle_poll(
    bot: &mut Bot,
    channel: &str,
    author: &str,
    poll: Result<polls::Poll, String>,
) {
    let poll = match poll {
        Ok(poll) => poll,
        Err(e) => {
            if let Err(post) =
                colibri::post_message(&bot.client, &bot.session, channel, &e.to_string()).await
            {
                log(&format!("could not reply to a poll from {author}: {post}"));
            }
            return;
        }
    };
    let posted = match colibri::post_message_ref(
        &bot.client,
        &bot.session,
        channel,
        &polls::poll_message(&poll),
    )
    .await
    {
        Ok(posted) => posted,
        Err(e) => {
            log(&format!("could not post a poll from {author}: {e}"));
            return;
        }
    };
    let target = colibri::MessageTarget {
        channel: channel.to_string(),
        uri: posted.uri.clone(),
        author: bot.session.did.clone(),
        rkey: posted.rkey.clone(),
    };
    for i in 0..poll.options.len() {
        let Some(emoji) = polls::emoji_for(i) else {
            break;
        };
        if let Err(e) = colibri::add_reaction(&bot.client, &bot.session, &target, emoji).await {
            log(&format!(
                "could not add poll reaction {emoji} to {}: {e}",
                posted.rkey
            ));
        }
    }
    match posted.write {
        Write::Applied => log(&format!(
            "posted poll {} from {author} in {channel}",
            posted.rkey
        )),
        Write::DryRun => log(&format!(
            "[dry run] would post poll from {author} in {channel}"
        )),
    }
    let Some(seconds) = poll.duration_secs else {
        return;
    };
    if bot.session.dry_run {
        log(&format!(
            "[dry run] would schedule the result of poll {}",
            posted.rkey
        ));
        return;
    }
    let now = schedule::now_secs();
    let task = schedule::Task {
        id: schedule::new_task_id(),
        due_at: now.saturating_add(seconds),
        space: bot.space.clone(),
        subject: bot.session.did.clone(),
        action: schedule::TaskAction::PollResult {
            channel: channel.to_string(),
            rkey: posted.rkey.clone(),
            uri: posted.uri.clone(),
            question: poll.question.clone(),
            options: poll.options.clone(),
        },
        created_at: now,
    };
    if let Err(e) = bot.schedule.upsert(task) {
        log(&format!(
            "could not schedule the result of poll {}: {e}",
            posted.rkey
        ));
    }
}

/// Posts a due reminder in its channel, mentioning the member it is for.
/// Handles `!birthday`. The reply never repeats the date, so a birthday is not echoed in the channel.
async fn handle_birthday(
    bot: &mut Bot,
    channel: &str,
    author: &str,
    command: birthdays::BirthdayCommand,
) {
    use birthdays::BirthdayCommand as Cmd;
    let reply = match command {
        Cmd::Usage => birthdays::BIRTHDAY_USAGE.to_string(),
        Cmd::Invalid => birthdays::INVALID_DATE.to_string(),
        Cmd::Set(_) | Cmd::Clear if bot.session.dry_run => {
            "[dry run] would update your birthday".to_string()
        }
        Cmd::Set(date) => match bot.birthdays.set(&bot.space, author, &date) {
            Ok(()) => birthdays::SAVED.to_string(),
            Err(e) => {
                log(&format!("could not save a birthday for {author}: {e}"));
                "Could not save your birthday.".to_string()
            }
        },
        Cmd::Clear => match bot.birthdays.clear(&bot.space, author) {
            Ok(true) => birthdays::CLEARED.to_string(),
            Ok(false) => "You have no birthday set.".to_string(),
            Err(e) => {
                log(&format!("could not clear a birthday for {author}: {e}"));
                "Could not clear your birthday.".to_string()
            }
        },
    };
    if let Err(e) = colibri::post_message(&bot.client, &bot.session, channel, &reply).await {
        log(&format!("could not reply to !birthday: {e}"));
    }
}

/// Posts today's birthday messages in the space's birthday channel. Each member is marked
/// before posting, so a restart does not post them again on the same day.
async fn run_due_birthdays(bot: &mut Bot) {
    if bot.session.dry_run {
        return;
    }
    let Some(channel) = bot.birthday_channel.clone() else {
        return;
    };
    let today = birthdays::today_from_secs(schedule::now_secs());
    for did in bot.birthdays.due(&bot.space, &today) {
        if let Err(e) = bot.birthdays.mark_posted(&bot.space, &did, &today.ymd) {
            log(&format!("could not record a birthday for {did}: {e}"));
            continue;
        }
        let template = bot
            .birthday_message
            .as_deref()
            .unwrap_or(birthdays::DEFAULT_MESSAGE);
        let name = welcome::member_name(&bot.client, bot.lookup(), Some(template), &did).await;
        let (body, facets) = birthdays::message(Some(template), &bot.space, &did, &name);
        match colibri::post_message_with_facets(&bot.client, &bot.session, &channel, &body, &facets)
            .await
        {
            Ok(_) => log(&format!("posted a birthday message for {did} in {channel}")),
            Err(e) => log(&format!("could not post a birthday message for {did}: {e}")),
        }
    }
}

async fn fire_reminder(bot: &Bot, did: &str, channel: &str, text: &str) -> Result<()> {
    let (body, facets) = reminders::reminder_message(did, text);
    colibri::post_message_with_facets(&bot.client, &bot.session, channel, &body, &facets).await?;
    log(&format!("delivered a reminder for {did} in {channel}"));
    Ok(())
}

/// Counts the votes on a poll and posts the result in its channel.
async fn finish_poll(
    bot: &Bot,
    channel: &str,
    rkey: &str,
    uri: &str,
    question: &str,
    options: &[String],
) -> Result<()> {
    let target = colibri::MessageTarget {
        channel: channel.to_string(),
        uri: uri.to_string(),
        author: bot.session.did.clone(),
        rkey: rkey.to_string(),
    };
    let mut counts = Vec::with_capacity(options.len());
    for i in 0..options.len() {
        let emoji = polls::emoji_for(i).context("a poll has more options than reactions")?;
        counts.push(
            colibri::reaction_votes(&bot.client, &bot.session, &target, emoji, &bot.session.did)
                .await?,
        );
    }
    colibri::post_message(
        &bot.client,
        &bot.session,
        channel,
        &polls::result_message(question, options, &counts),
    )
    .await?;
    log(&format!("posted the result of poll {rkey} in {channel}"));
    Ok(())
}

/// Handles `!report`: posts the report to the space's reports channel.
async fn handle_report(bot: &Bot, author: &str, report: &reports::Report) {
    let Some(channel) = bot.reports_channel.as_ref() else {
        log(&format!(
            "!report from {author} ignored: no reports channel configured (use --reports CHANNEL)"
        ));
        return;
    };
    if let Err(e) = report.validate() {
        log(&format!("!report from {author} ignored: {e}"));
        return;
    }
    let line = reports::report_line(author, report);
    match colibri::post_message(&bot.client, &bot.session, channel, &line).await {
        Ok(Write::Applied) => log(&format!("report from {author} posted in {channel}")),
        Ok(Write::DryRun) => log(&format!(
            "[dry run] would post a report from {author} in {channel}"
        )),
        Err(e) => log(&format!("could not post a report from {author}: {e}")),
    }
}

/// Awards message XP when levels are enabled and logs level-ups. Role rewards
/// are granted for newly crossed reward levels; dry runs log the intended role
/// write without sending it and keep XP state in memory only.
async fn award_message_xp(bot: &mut Bot, channel: &str, did: &str, text: &str) {
    if !bot.levels_enabled || text.trim().is_empty() {
        return;
    }
    let roles = if bot.levels_controls.needs_roles() {
        let (keys, all) = bot
            .role_cache
            .roles_of(&bot.client, &bot.session, &bot.space, did)
            .await;
        commands::role_names_for(&keys, &all)
    } else {
        Vec::new()
    };
    let Some(percent) = bot.levels_controls.percent(channel, &roles) else {
        return;
    };
    let now = schedule::now_secs();
    let seed = levels::seed(&bot.space, did, now);
    let persist = !bot.session.dry_run;
    let award = match bot.levels_store.award_scaled(
        &bot.space,
        did,
        now,
        bot.levels_rules,
        seed,
        percent,
        persist,
    ) {
        Ok(Some(award)) => award,
        Ok(None) => return,
        Err(e) => {
            log(&format!("could not award XP to {did}: {e}"));
            return;
        }
    };
    if !award.level_up() {
        return;
    }
    log(&format!(
        "{did} reached level {} ({} XP, +{})",
        award.level, award.xp, award.gained_xp
    ));
    let crossed: Vec<LevelRewardBinding> = bot
        .level_rewards
        .iter()
        .filter(|reward| reward.level > award.previous_level && reward.level <= award.level)
        .cloned()
        .collect();
    if !crossed.is_empty() {
        grant_level_rewards(bot, did, &crossed, award.level).await;
    }
}

/// Grants any missing roles for the reward levels a member just crossed in one
/// `setMemberRoles` write, preserving the rest of their role set.
async fn grant_level_rewards(bot: &mut Bot, did: &str, rewards: &[LevelRewardBinding], level: u64) {
    let members = match colibri::list_members(&bot.client, &bot.session, &bot.space).await {
        Ok(members) => members,
        Err(e) => {
            log(&format!(
                "could not read members to grant a level reward to {did}: {e}"
            ));
            return;
        }
    };
    let Some(member) = members.into_iter().find(|m| m.did == did) else {
        log(&format!(
            "{did} is no longer in the space; skipping level {level} reward"
        ));
        return;
    };
    let missing: Vec<String> = rewards
        .iter()
        .map(|reward| reward.role_key.clone())
        .filter(|key| !member.roles.contains(key))
        .collect();
    if missing.is_empty() {
        return;
    }
    let Some(next) = grant::roles_after_join(&member.roles, &missing) else {
        return;
    };
    let mut names: Vec<&str> = rewards
        .iter()
        .filter(|reward| missing.contains(&reward.role_key))
        .map(|reward| reward.role_name.as_str())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    let role_list = names.join(", ");
    match colibri::set_member_roles(&bot.client, &bot.session, &bot.space, did, &next).await {
        Ok(Write::Applied) => {
            bot.member_roles.insert(did.to_string(), next);
            log(&format!(
                "granted level {level} reward role(s) {role_list} to {did}"
            ));
        }
        Ok(Write::DryRun) => log(&format!(
            "[dry run] would grant level {level} reward role(s) {role_list} to {did}"
        )),
        Err(e) => log(&format!(
            "could not grant level {level} reward role(s) {role_list} to {did}: {e}"
        )),
    }
}

/// Runs scheduled tasks whose due time has passed. Failed tasks stay queued for retry.
async fn run_due_tasks(bot: &mut Bot) {
    // Other `clyde` commands schedule unbans and role removals in the same file.
    if let Err(e) = bot.schedule.reload() {
        log(&format!("could not reload the schedule: {e:#}"));
    }
    let due = bot.schedule.due(schedule::now_secs());
    for task in due {
        if task.space != bot.space {
            continue;
        }
        if bot.session.dry_run {
            log(&format!(
                "[dry run] would run scheduled task {}: {} for {}",
                task.id,
                task.action.label(),
                task.subject
            ));
            continue;
        }
        let outcome: Result<()> = match task.action.clone() {
            schedule::TaskAction::Unban => colibri::unban(
                &bot.client,
                &bot.session,
                &bot.space,
                &task.subject,
                Some("temporary ban expired"),
            )
            .await
            .map(|_| ()),
            schedule::TaskAction::AddRole { role_key } => {
                apply_scheduled_role(bot, &task, &role_key, true).await
            }
            schedule::TaskAction::RemoveRole { role_key } => {
                apply_scheduled_role(bot, &task, &role_key, false).await
            }
            schedule::TaskAction::Remind { channel, text, .. } => {
                fire_reminder(bot, &task.subject, &channel, &text).await
            }
            schedule::TaskAction::PollResult {
                channel,
                rkey,
                uri,
                question,
                options,
            } => finish_poll(bot, &channel, &rkey, &uri, &question, &options).await,
        };
        match outcome {
            Ok(()) => {
                if let Err(e) = bot.schedule.remove(&task.id) {
                    log(&format!(
                        "could not remove finished scheduled task {}: {e}",
                        task.id
                    ));
                } else {
                    log(&format!(
                        "ran scheduled task {}: {} for {}",
                        task.id,
                        task.action.label(),
                        task.subject
                    ));
                }
            }
            Err(e) => log(&format!(
                "scheduled task {} failed for {}: {e}",
                task.id, task.subject
            )),
        }
    }
}

/// Posts repeaters whose next due time has passed. The next due time is saved
/// after each post so restarts keep the cadence and do not post the same
/// occurrence twice; failed posts stay due for the next tick. Dry runs advance
/// only the in-memory schedule and write no state.
async fn run_due_repeaters(bot: &mut Bot) {
    let due = bot.repeater_state.due(&bot.space, schedule::now_secs());
    for entry in due {
        let Some(repeater) = bot.repeaters.iter().find(|r| r.name == entry.name).cloned() else {
            continue;
        };
        let now = schedule::now_secs();
        if !repeater.enabled {
            if !bot.session.dry_run {
                if let Err(e) = bot
                    .repeater_state
                    .advance(&bot.space, &repeater.name, now, true)
                {
                    log(&format!(
                        "could not advance disabled repeater {}: {e}",
                        repeater.name
                    ));
                }
            }
            continue;
        }
        let rendered = repeaters::render(
            &repeater.text,
            &bot.space,
            &repeater.channel,
            bot.channel_names.get(&repeater.channel).map(String::as_str),
        );
        let (text, facets) = if repeater.rich {
            let parsed = richtext::parse(&rendered);
            let facets = parsed.facets_json();
            (parsed.text, facets)
        } else {
            (rendered, Vec::new())
        };
        let result = if facets.is_empty() {
            colibri::post_message(&bot.client, &bot.session, &repeater.channel, &text).await
        } else {
            colibri::post_message_with_facets(
                &bot.client,
                &bot.session,
                &repeater.channel,
                &text,
                &facets,
            )
            .await
        };
        match result {
            Ok(Write::Applied) => {
                match bot
                    .repeater_state
                    .mark_posted(&bot.space, &repeater.name, now, true)
                {
                    Ok(()) => log(&format!(
                        "posted repeater {} in {}",
                        repeater.name, repeater.channel
                    )),
                    Err(e) => log(&format!(
                        "posted repeater {} but could not save its next run: {e}",
                        repeater.name
                    )),
                }
            }
            Ok(Write::DryRun) => {
                if let Err(e) =
                    bot.repeater_state
                        .mark_posted(&bot.space, &repeater.name, now, false)
                {
                    log(&format!(
                        "could not advance repeater {} state: {e}",
                        repeater.name
                    ));
                }
                log(&format!(
                    "[dry run] would post repeater {} in {}",
                    repeater.name, repeater.channel
                ));
            }
            Err(e) => log(&format!("could not post repeater {}: {e}", repeater.name)),
        }
    }
}

/// Polls enabled RSS and Atom subscriptions for new items. A subscription's
/// first successful fetch seeds its seen IDs without posting so existing items
/// are not announced in a burst. Disabled subscriptions are skipped. Failed
/// fetches and posts leave items unseen for the next tick; dry runs log
/// intended posts and keep state in memory only.
async fn poll_feeds(bot: &mut Bot) {
    let subscriptions: Vec<settings::Feed> = bot
        .feeds
        .iter()
        .filter(|feed| feed.enabled && feed.kind == settings::FeedKind::Rss)
        .cloned()
        .collect();
    for feed in subscriptions {
        poll_rss_feed(bot, &feed).await;
    }
}

async fn poll_rss_feed(bot: &mut Bot, feed: &settings::Feed) {
    let response = match bot.client.get(&feed.source).send().await {
        Ok(response) => match response.error_for_status() {
            Ok(response) => response,
            Err(e) => {
                log(&format!(
                    "could not fetch feed {} from {}: {e}",
                    feed.name, feed.source
                ));
                return;
            }
        },
        Err(e) => {
            log(&format!(
                "could not fetch feed {} from {}: {e}",
                feed.name, feed.source
            ));
            return;
        }
    };
    let body = match response.text().await {
        Ok(body) => body,
        Err(e) => {
            log(&format!(
                "could not read feed {} from {}: {e}",
                feed.name, feed.source
            ));
            return;
        }
    };
    let parsed = match feeds::parse_feed(&body) {
        Ok(parsed) => parsed,
        Err(e) => {
            log(&format!(
                "could not parse feed {} from {}: {e}",
                feed.name, feed.source
            ));
            return;
        }
    };
    let persist = !bot.session.dry_run;
    if bot.feed_state.get(&bot.space, &feed.name).is_none() {
        let ids: Vec<String> = parsed
            .entries
            .iter()
            .map(|entry| entry.id.clone())
            .collect();
        match bot.feed_state.seed(&bot.space, &feed.name, &ids, persist) {
            Ok(()) => log(&format!(
                "seeded {} existing item(s) for feed {} from {}",
                parsed.entries.len(),
                feed.name,
                feed.source
            )),
            Err(e) => log(&format!("could not save feed state for {}: {e}", feed.name)),
        }
        return;
    }
    let mention = feeds::mention_prefix(feed);
    for entry in parsed.entries.iter().rev() {
        if bot.feed_state.is_seen(&bot.space, &feed.name, &entry.id) {
            continue;
        }
        let text = feeds::format_entry(entry, mention.as_deref());
        match colibri::post_message(&bot.client, &bot.session, &feed.channel, &text).await {
            Ok(Write::Applied) => match bot
                .feed_state
                .mark_seen(&bot.space, &feed.name, &entry.id, true)
            {
                Ok(_) => log(&format!(
                    "posted feed item {} from {} in {}",
                    entry.id, feed.name, feed.channel
                )),
                Err(e) => log(&format!(
                    "posted feed item {} from {} but could not save feed state: {e}",
                    entry.id, feed.name
                )),
            },
            Ok(Write::DryRun) => {
                if let Err(e) = bot
                    .feed_state
                    .mark_seen(&bot.space, &feed.name, &entry.id, false)
                {
                    log(&format!(
                        "could not update feed state for {}: {e}",
                        feed.name
                    ));
                }
                log(&format!(
                    "[dry run] would post feed item {} from {} in {}",
                    entry.id, feed.name, feed.channel
                ));
            }
            Err(e) => log(&format!(
                "could not post feed item {} from {}: {e}",
                entry.id, feed.name
            )),
        }
    }
}

/// Applies an add-role or remove-role task while preserving the member's other roles.
async fn apply_scheduled_role(
    bot: &mut Bot,
    task: &schedule::Task,
    role_key: &str,
    grant_role: bool,
) -> Result<()> {
    let members = colibri::list_members(&bot.client, &bot.session, &bot.space).await?;
    let Some(member) = members.into_iter().find(|m| m.did == task.subject) else {
        log(&format!(
            "{} is no longer in the space; dropping scheduled task {}",
            task.subject, task.id
        ));
        return Ok(());
    };
    let next = if grant_role {
        grant::roles_after_join(&member.roles, &[role_key.to_string()])
    } else if member.roles.iter().any(|r| r == role_key) {
        Some(
            member
                .roles
                .iter()
                .filter(|r| r.as_str() != role_key)
                .cloned()
                .collect(),
        )
    } else {
        None
    };
    if let Some(next) = next {
        match colibri::set_member_roles(&bot.client, &bot.session, &bot.space, &task.subject, &next)
            .await?
        {
            Write::Applied => {
                bot.member_roles.insert(task.subject.clone(), next);
            }
            Write::DryRun => log(&format!(
                "[dry run] would apply scheduled task {} for {}",
                task.id, task.subject
            )),
        }
    }
    Ok(())
}

/// Everything the shared chat-command dispatcher needs from either listener.
struct CommandState<'a> {
    client: &'a reqwest::Client,
    session: &'a Session,
    space: &'a str,
    channel_names: &'a HashMap<String, String>,
    welcome_message: Option<&'a str>,
    lookup: welcome::Lookup<'a>,
    commands: &'a [settings::Command],
    triggers: &'a [settings::Trigger],
    levels_enabled: bool,
    levels_store: &'a levels::Store,
}

async fn post_command_reply(
    state: &CommandState<'_>,
    channel: &str,
    author: &str,
    what: &str,
    reply: &str,
    facets: &[serde_json::Value],
) {
    let result = if facets.is_empty() {
        colibri::post_message(state.client, state.session, channel, reply).await
    } else {
        colibri::post_message_with_facets(state.client, state.session, channel, reply, facets).await
    };
    match result {
        Ok(Write::Applied) => log(&format!("answered {what} from {author}")),
        Ok(Write::DryRun) => log(&format!("[dry run] would answer {what} from {author}")),
        Err(e) => log(&format!("could not answer {what} from {author}: {e}")),
    }
}

async fn post_rendered_reply(
    state: &CommandState<'_>,
    channel: &str,
    author: &str,
    what: &str,
    rendered: &str,
    rich: bool,
) {
    if rich {
        let parsed = richtext::parse(rendered);
        let facets = parsed.facets_json();
        post_command_reply(state, channel, author, what, &parsed.text, &facets).await;
    } else {
        post_command_reply(state, channel, author, what, rendered, &[]).await;
    }
}

/// Fetches the extra data a reply template needs and renders it.
async fn render_command_reply(
    state: &CommandState<'_>,
    channel: &str,
    author: &str,
    template: &str,
) -> String {
    let needs = commands::reply_needs(template);
    let mut data = commands::ReplyData::default();
    let mut members: Option<Vec<colibri::Member>> = None;
    let mut roles: Option<Vec<colibri::Role>> = None;
    if needs.members {
        match colibri::list_members(state.client, state.session, state.space).await {
            Ok(list) => members = Some(list),
            Err(e) => log(&format!("could not read members for a reply: {e}")),
        }
    }
    if needs.roles {
        match colibri::list_roles(state.client, state.session, state.space).await {
            Ok(list) => roles = Some(list),
            Err(e) => log(&format!("could not read roles for a reply: {e}")),
        }
    }
    if needs.author_roles {
        if let (Some(members), Some(roles)) = (&members, &roles) {
            let keys = members
                .iter()
                .find(|m| m.did == author)
                .map(|m| m.roles.as_slice())
                .unwrap_or(&[]);
            data.author_roles = Some(commands::role_names_for(keys, roles));
        }
    }
    if let Some(list) = &members {
        data.member_count = Some(list.len());
    }
    if let Some(list) = &roles {
        data.role_count = Some(list.len());
    }
    if needs.channels {
        match colibri::text_channels(state.client, state.session, state.space).await {
            Ok(list) => data.channel_count = Some(list.len()),
            Err(e) => log(&format!("could not read channels for a reply: {e}")),
        }
    }
    let author_name =
        welcome::member_name(state.client, state.lookup, Some(template), author).await;
    let ctx = commands::ReplyContext {
        author,
        author_name: &author_name,
        space: state.space,
        channel,
        channel_name: state.channel_names.get(channel).map(String::as_str),
        author_roles: data.author_roles.as_deref(),
        member_count: data.member_count,
        role_count: data.role_count,
        channel_count: data.channel_count,
    };
    commands::render_reply(template, &ctx)
}

/// Handles custom `!name` replies, built-in utility commands and keyword
/// triggers. Shared by `clyde run` and `clyde automod`.
async fn dispatch_command(state: &CommandState<'_>, channel: &str, author: &str, text: &str) {
    if let Some(command) = commands::find_command(state.commands, text) {
        let rendered = render_command_reply(state, channel, author, &command.reply).await;
        post_rendered_reply(state, channel, author, "a command", &rendered, command.rich).await;
        return;
    }
    if let Some(command) = utility::parse(text) {
        match run_utility_command(state, author, command).await {
            Ok(reply) => {
                post_command_reply(state, channel, author, "a utility command", &reply, &[]).await
            }
            Err(e) => {
                log(&format!("utility command from {author} failed: {e}"));
                post_command_reply(
                    state,
                    channel,
                    author,
                    "a utility command",
                    &format!("Command failed: {}", clyde::atp::for_chat(&e)),
                    &[],
                )
                .await;
            }
        }
        return;
    }
    let candidates = commands::matching_triggers(state.triggers, text, channel);
    let mut selected: Option<&settings::Trigger> = None;
    let mut role_info: Option<(Vec<String>, Vec<colibri::Role>)> = None;
    let mut role_fetch_failed = false;
    for trigger in candidates {
        if trigger.roles.is_empty() {
            selected = Some(trigger);
            break;
        }
        if role_info.is_none() && !role_fetch_failed {
            let members = colibri::list_members(state.client, state.session, state.space).await;
            let roles = colibri::list_roles(state.client, state.session, state.space).await;
            match (members, roles) {
                (Ok(members), Ok(roles)) => {
                    let author_roles = members
                        .iter()
                        .find(|m| m.did == author)
                        .map(|m| m.roles.clone())
                        .unwrap_or_default();
                    role_info = Some((author_roles, roles));
                }
                (Err(e), _) | (_, Err(e)) => {
                    log(&format!("could not read roles for a trigger: {e}"));
                    role_fetch_failed = true;
                }
            }
        }
        if let Some((author_roles, all_roles)) = &role_info {
            if commands::trigger_allows_roles(trigger, author_roles, all_roles) {
                selected = Some(trigger);
                break;
            }
        }
    }
    if let Some(trigger) = selected {
        let rendered = render_command_reply(state, channel, author, &trigger.reply).await;
        post_rendered_reply(state, channel, author, "a trigger", &rendered, trigger.rich).await;
    }
}

/// The DID of a member named in a chat command by handle or DID.
async fn named_member(state: &CommandState<'_>, member: &str) -> Result<String> {
    let lookup = bluesky::member_did(state.client, state.lookup.bsky_api, member);
    tokio::time::timeout(welcome::HANDLE_LOOKUP_TIMEOUT, lookup)
        .await
        .map_err(|_| anyhow!("looking up {member} took too long"))?
}

async fn run_utility_command(
    state: &CommandState<'_>,
    author: &str,
    command: utility::UtilityCommand,
) -> Result<String> {
    use utility::UtilityCommand as Cmd;
    match command {
        Cmd::Ping => Ok("Pong!".into()),
        Cmd::Help => Ok(utility::help_text(state.commands)),
        Cmd::Source => Ok(utility::source_text(
            env!("CARGO_PKG_VERSION"),
            option_env!("CLYDE_COMMIT"),
        )),
        Cmd::TestGreet { target } => {
            if target.as_deref().is_some_and(|t| !utility::is_member(t)) {
                return Ok("Usage: !testgreet [MEMBER]".into());
            }
            let did = &named_member(state, target.as_deref().unwrap_or(author)).await?;
            let name =
                welcome::member_name(state.client, state.lookup, state.welcome_message, did).await;
            Ok(format!(
                "Test welcome: {}",
                welcome::preview(state.space, state.welcome_message, did, &name)
            ))
        }
        Cmd::Roles => {
            let roles = colibri::list_roles(state.client, state.session, state.space).await?;
            Ok(utility::format_roles(&roles))
        }
        Cmd::MemberInfo { target } => {
            if target.as_deref().is_some_and(|t| !utility::is_member(t)) {
                return Ok("Usage: !userinfo [MEMBER]".into());
            }
            let shown = target.as_deref().unwrap_or(author);
            let did = &named_member(state, shown).await?;
            let roles = colibri::list_roles(state.client, state.session, state.space).await?;
            let members = colibri::list_members(state.client, state.session, state.space).await?;
            Ok(match members.iter().find(|m| m.did == *did) {
                Some(member) => utility::format_member_info(shown, &member.roles, &roles),
                None => format!("{shown} is not a member of this space."),
            })
        }
        Cmd::SpaceInfo => {
            let roles = colibri::list_roles(state.client, state.session, state.space).await?;
            let members = colibri::list_members(state.client, state.session, state.space).await?;
            let channels = colibri::text_channels(state.client, state.session, state.space).await?;
            Ok(utility::format_space_info(
                state.space,
                members.len(),
                roles.len(),
                channels.len(),
            ))
        }
        Cmd::RoleList { target } => {
            let roles = colibri::list_roles(state.client, state.session, state.space).await?;
            match target {
                None => Ok(utility::format_roles(&roles)),
                Some(shown) if !utility::is_member(&shown) => Ok(utility::ROLE_USAGE.into()),
                Some(shown) => {
                    let did = named_member(state, &shown).await?;
                    let members =
                        colibri::list_members(state.client, state.session, state.space).await?;
                    Ok(match members.iter().find(|m| m.did == did) {
                        Some(member) => utility::format_member_info(&shown, &member.roles, &roles),
                        None => format!("{shown} is not a member of this space."),
                    })
                }
            }
        }
        Cmd::RoleChange {
            action,
            target,
            roles,
        } => {
            let shown = target;
            let all_roles = colibri::list_roles(state.client, state.session, state.space).await?;
            let members = colibri::list_members(state.client, state.session, state.space).await?;
            let Some(caller) = members.iter().find(|m| m.did == author) else {
                return Ok("You are not a member of this space.".into());
            };
            let target = named_member(state, &shown).await?;
            let Some(target_member) = members.iter().find(|m| m.did == target) else {
                return Ok(format!("{shown} is not a member of this space."));
            };
            let resolved = match utility::resolve_roles(&all_roles, &roles) {
                Ok(resolved) => resolved,
                Err(e) => return Ok(e),
            };
            let (add, remove) = match action {
                utility::RoleAction::Add => (resolved, Vec::new()),
                utility::RoleAction::Remove => (Vec::new(), resolved),
            };
            let context = utility::RoleChangeContext {
                caller_did: author,
                caller_roles: &caller.roles,
                target_did: &target,
                target_roles: &target_member.roles,
                all_roles: &all_roles,
            };
            let plan = match utility::apply_role_plan(&target_member.roles, &add, &remove, &context)
            {
                Ok(plan) => plan,
                Err(e) => return Ok(e),
            };
            if plan.added.is_empty() && plan.removed.is_empty() {
                return Ok(format!("No role changes needed for {shown}."));
            }
            let summary = utility::format_role_change(&plan);
            match colibri::set_member_roles(
                state.client,
                state.session,
                state.space,
                &target,
                &plan.next,
            )
            .await
            {
                Ok(Write::Applied) => Ok(format!("Updated roles for {shown}: {summary}")),
                Ok(Write::DryRun) => Ok(format!(
                    "[dry run] Would update roles for {shown}: {summary}"
                )),
                Err(e) => Ok(format!(
                    "Could not update roles for {shown}: {}",
                    clyde::atp::for_chat(&e)
                )),
            }
        }
        Cmd::RoleUsage => Ok(utility::ROLE_USAGE.into()),
        Cmd::Rank { target } => {
            if !state.levels_enabled {
                return Ok("Levels are disabled in this space.".into());
            }
            let member = target.as_deref().unwrap_or(author);
            if !utility::is_member(member) {
                return Ok("Rank usage: !rank [MEMBER]".into());
            }
            let did = named_member(state, member).await?;
            Ok(levels::rank_reply(
                state.levels_store,
                state.space,
                &did,
                member,
            ))
        }
        Cmd::Leaderboard => {
            if !state.levels_enabled {
                return Ok("Levels are disabled in this space.".into());
            }
            Ok(levels::leaderboard_reply(
                state.levels_store,
                state.space,
                levels::LEADERBOARD_LIMIT,
            ))
        }
    }
}

/// Runs every configured space. One space runs as before. With several, each space runs in
/// its own task and restarts on its own after a failure, so one space cannot stop the others.
async fn run() -> Result<()> {
    let cfg = config::from_env_all()?;
    // One session per process, shared by every space: refresh tokens are
    // single use, so per-space sessions would rotate each other out.
    let client = http(cfg.ca_file.as_deref())?;
    let session = login_cfg(&client, &cfg).await?;
    if cfg.space_dids.len() == 1 {
        return run_space(cfg, session).await;
    }
    let mut tasks = tokio::task::JoinSet::new();
    for did in cfg.space_dids.clone() {
        tasks.spawn(supervise_space(cfg.for_space(&did), session.clone()));
    }
    while tasks.join_next().await.is_some() {}
    Ok(())
}

/// Runs one space and restarts it with a growing backoff (5 seconds up to 5 minutes) when it stops.
/// The backoff resets after a run that lasted ten minutes.
async fn supervise_space(cfg: Config, session: Session) {
    let mut delay = 5u64;
    loop {
        let started = std::time::Instant::now();
        match run_space(cfg.clone(), session.clone()).await {
            Ok(()) => log(&format!("space {} stopped", cfg.space_did)),
            Err(e) if clyde::oauth::is_fatal(&e) => {
                log(&format!("fatal OAuth session error: {e:#}"));
                std::process::exit(1);
            }
            Err(e) => log(&format!("space {} failed: {e:#}", cfg.space_did)),
        }
        if started.elapsed() >= Duration::from_secs(600) {
            delay = 5;
        }
        log(&format!(
            "restarting space {} in {delay} seconds",
            cfg.space_did
        ));
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(300);
    }
}

/// Runs one space: login, the event socket, the schedule and the rest.
async fn run_space(cfg: Config, session: Session) -> Result<()> {
    let client = http(cfg.ca_file.as_deref())?;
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
            Err(e) if clyde::atp::has_code(&e, "AlreadyMember") => {
                log("already a member of the space")
            }
            Err(e) => return Err(e),
        }
    }

    // A stored per-space settings record overrides the environment's role and list.
    let stored = settings::get(&client, &session, &space).await?;
    if cfg.auth.is_oauth() {
        if !cfg.auth.allows(clyde::oauth::Module::Roles) {
            log("OAuth modules do not include roles; role grants are skipped");
        }
        if let Some(stored) = &stored {
            for (module, used) in [
                (
                    clyde::oauth::Module::Greetings,
                    stored.welcome_channel.is_some() || stored.farewell_channel.is_some(),
                ),
                (
                    clyde::oauth::Module::Suggestions,
                    stored.suggestions_channel.is_some(),
                ),
                (
                    clyde::oauth::Module::Starboard,
                    stored.starboard_channel.is_some(),
                ),
                (
                    clyde::oauth::Module::Post,
                    stored.announce_channel.is_some()
                        || stored.log_channel.is_some()
                        || !stored.commands.is_empty()
                        || !stored.triggers.is_empty(),
                ),
            ] {
                // Moderation can read messages for the starboard too.
                let covered = module == clyde::oauth::Module::Starboard
                    && cfg.auth.allows(clyde::oauth::Module::Moderation);
                if used && !covered && !cfg.auth.allows(module) {
                    log(&format!(
                        "settings use the {} module, which is not in COLIBRI_BOT_OAUTH_MODULES",
                        module.name()
                    ));
                }
            }
        }
    }
    let reaction_binding_settings = stored
        .as_ref()
        .map(|s| s.reaction_roles.clone())
        .unwrap_or_default();
    let timed_role_settings = stored
        .as_ref()
        .map(|s| s.timed_roles.clone())
        .unwrap_or_default();
    let repeater_settings = stored
        .as_ref()
        .map(|s| s.repeaters.clone())
        .unwrap_or_default();
    let feed_settings = stored.as_ref().map(|s| s.feeds.clone()).unwrap_or_default();
    let levels_enabled = stored.as_ref().is_some_and(|s| s.levels_enabled);
    let levels_rules = stored
        .as_ref()
        .map(|s| s.levels_rules())
        .unwrap_or_default();
    let levels_controls = stored
        .as_ref()
        .map(|s| s.levels_controls())
        .unwrap_or_default();
    let levels_reward_settings = stored
        .as_ref()
        .map(|s| s.levels_rewards.clone())
        .unwrap_or_default();
    let suggestions_channel = stored.as_ref().and_then(|s| s.suggestions_channel.clone());
    let suggestions_log_channel = stored
        .as_ref()
        .and_then(|s| s.suggestions_log_channel.clone());
    let suggestions_anonymous = stored.as_ref().is_some_and(|s| s.suggestions_anonymous);
    let reports_channel = stored.as_ref().and_then(|s| s.reports_channel.clone());
    let starboard_channel = stored.as_ref().and_then(|s| s.starboard_channel.clone());
    let starboard_emoji = stored
        .as_ref()
        .map(|s| s.starboard_emoji().to_string())
        .unwrap_or_else(|| starboard::DEFAULT_EMOJI.to_string());
    let starboard_threshold = stored
        .as_ref()
        .map(|s| s.starboard_threshold())
        .unwrap_or(starboard::DEFAULT_THRESHOLD);
    let commands = stored
        .as_ref()
        .map(|s| s.commands.clone())
        .unwrap_or_default();
    let triggers = stored
        .as_ref()
        .map(|s| s.triggers.clone())
        .unwrap_or_default();
    let welcome_message = stored.as_ref().and_then(|s| s.welcome_message.clone());
    let birthday_channel = stored.as_ref().and_then(|s| s.birthday_channel.clone());
    let birthday_message = stored.as_ref().and_then(|s| s.birthday_message.clone());
    let join_role_names = stored
        .as_ref()
        .map(|s| s.join_roles.clone())
        .unwrap_or_default();
    let log_config = stored
        .as_ref()
        .map(logging::LogConfig::from_settings)
        .unwrap_or_default();
    let sticky_enabled = stored.as_ref().is_some_and(|s| s.sticky_roles);
    let sticky_blacklist_names = stored
        .as_ref()
        .map(|s| s.sticky_role_blacklist.clone())
        .unwrap_or_default();
    let (role_name, list) = match stored {
        Some(stored) => {
            log(&format!(
                "using stored settings for this space (role \"{}\")",
                stored.role_name
            ));
            (stored.role_name, stored.list)
        }
        None => (cfg.role_name.clone(), cfg.list.clone()),
    };
    let (channels, channel_names) =
        colibri::text_channels_with_names(&client, &session, &space).await?;
    let roles = colibri::list_roles(&client, &session, &space).await?;
    let role_names: HashMap<String, String> = roles
        .iter()
        .map(|r| (r.rkey.clone(), r.name.clone()))
        .collect();
    let role_key = grant::find_role_key(&roles, &role_name)?;
    let join_role_keys = join_role_names
        .iter()
        .map(|n| grant::find_role_key(&roles, n))
        .collect::<Result<Vec<_>>>()?;
    let role_keys: HashSet<String> = roles.iter().map(|r| r.rkey.clone()).collect();
    let mut sticky_blacklist = HashSet::new();
    for name in &sticky_blacklist_names {
        match grant::find_role_key(&roles, name) {
            Ok(key) => {
                sticky_blacklist.insert(key);
            }
            Err(e) => log(&format!("sticky role blacklist entry ignored: {e}")),
        }
    }
    let mut reaction_bindings = Vec::new();
    for rr in &reaction_binding_settings {
        match grant::find_role_key(&roles, &rr.role) {
            Ok(role_key) => reaction_bindings.push(reaction_roles::Binding {
                channel: rr.channel.clone(),
                message: rr.message.clone(),
                emoji: rr.emoji.clone(),
                role_key,
                mode: rr.mode,
            }),
            Err(e) => log(&format!("reaction role on {} ignored: {e}", rr.message)),
        }
    }
    let mut timed_roles = Vec::new();
    for tr in &timed_role_settings {
        match grant::find_role_key(&roles, &tr.role) {
            Ok(role_key) => timed_roles.push(TimedRoleBinding {
                role_key,
                delay_seconds: tr.delay_seconds,
            }),
            Err(e) => log(&format!("timed role {} ignored: {e}", tr.role)),
        }
    }
    let mut level_rewards = Vec::new();
    for reward in &levels_reward_settings {
        match grant::find_role_key(&roles, &reward.role) {
            Ok(role_key) => level_rewards.push(LevelRewardBinding {
                level: reward.level,
                role_key,
                role_name: reward.role.clone(),
            }),
            Err(e) => log(&format!(
                "level {} reward role {} ignored: {e}",
                reward.level, reward.role
            )),
        }
    }
    level_rewards.sort_by_key(|reward| reward.level);
    let list_uri = bluesky::resolve_list_uri(&client, &cfg.bsky_api, &list).await?;
    if !reaction_bindings.is_empty() {
        log(&format!(
            "{} reaction role binding(s) loaded; restart clyde to pick up changes",
            reaction_bindings.len()
        ));
    }
    if !timed_roles.is_empty() {
        log(&format!(
            "{} timed join role(s) loaded; restart clyde to pick up changes",
            timed_roles.len()
        ));
    }
    if !repeater_settings.is_empty() {
        log(&format!(
            "{} repeater(s) loaded; restart clyde to pick up changes",
            repeater_settings.len()
        ));
    }
    if !feed_settings.is_empty() {
        log(&format!(
            "{} feed subscription(s) loaded; restart clyde to pick up changes",
            feed_settings.len()
        ));
    }
    if levels_enabled {
        log(&format!(
            "levels enabled: {}..={} XP every {}s, {} reward(s); restart clyde to pick up changes",
            levels_rules.xp_min,
            levels_rules.xp_max,
            levels_rules.cooldown_seconds,
            level_rewards.len()
        ));
    }
    if let Some(channel) = &starboard_channel {
        log(&format!(
            "starboard enabled at {channel} ({starboard_emoji} x{starboard_threshold})"
        ));
    }
    if !commands.is_empty() {
        log(&format!(
            "{} custom command(s) loaded; restart clyde to pick up changes",
            commands.len()
        ));
    }
    if !triggers.is_empty() {
        log(&format!(
            "{} keyword trigger(s) loaded; restart clyde to pick up changes",
            triggers.len()
        ));
    }
    let sticky_path = space_file(
        &cfg,
        std::path::PathBuf::from(
            std::env::var("COLIBRI_BOT_STICKY_ROLES_FILE")
                .unwrap_or_else(|_| ".clyde-sticky-roles.json".into()),
        ),
    );
    let sticky = sticky::StickyRoles::load(&sticky_path)
        .with_context(|| format!("could not load sticky roles from {}", sticky_path.display()))?;
    let schedule_file = schedule_path(&cfg);
    let schedule = schedule::Schedule::load(&schedule_file)
        .with_context(|| format!("could not load schedule from {}", schedule_file.display()))?;
    let birthdays_file = birthdays_path(&cfg);
    let birthdays = birthdays::Birthdays::load(&birthdays_file)
        .with_context(|| format!("could not load birthdays from {}", birthdays_file.display()))?;
    let starboard_file = starboard_path(&cfg);
    let starboard_store = starboard::Store::load(&starboard_file).with_context(|| {
        format!(
            "could not load starboard mappings from {}",
            starboard_file.display()
        )
    })?;
    let repeater_file = repeaters_path(&cfg);
    let mut repeater_state = repeaters::Store::load(&repeater_file).with_context(|| {
        format!(
            "could not load repeater state from {}",
            repeater_file.display()
        )
    })?;
    repeater_state
        .sync(
            &space,
            &repeater_settings,
            schedule::now_secs(),
            !session.dry_run,
        )
        .with_context(|| {
            format!(
                "could not save repeater state to {}",
                repeater_file.display()
            )
        })?;
    let feeds_file = feeds_path(&cfg);
    let mut feed_state = feeds::Store::load(&feeds_file)
        .with_context(|| format!("could not load feed state from {}", feeds_file.display()))?;
    feed_state
        .sync(&space, &feed_settings, !session.dry_run)
        .with_context(|| format!("could not save feed state to {}", feeds_file.display()))?;
    let levels_file = levels_path(&cfg);
    let levels_store = levels::Store::load(&levels_file)
        .with_context(|| format!("could not load levels from {}", levels_file.display()))?;
    let mut bot = Bot {
        client,
        session,
        space,
        role_key,
        join_role_keys,
        role_keys,
        role_names,
        list_uri,
        bsky_api: cfg.bsky_api.clone(),
        plc_url: cfg.plc_url.clone(),
        commands,
        triggers,
        channels,
        channel_names,
        logging: log_config,
        sticky_enabled,
        sticky_blacklist,
        sticky,
        member_roles: std::collections::HashMap::new(),
        banned_recently: std::collections::HashMap::new(),
        messages: message_cache::MessageCache::load(&messages_path(&cfg)).with_context(|| {
            format!(
                "could not load recent messages from {}",
                messages_path(&cfg).display()
            )
        })?,
        reaction_bindings,
        timed_roles,
        repeaters: repeater_settings,
        repeater_state,
        feeds: feed_settings,
        feed_state,
        levels_enabled,
        levels_rules,
        levels_controls,
        role_cache: RoleCache::default(),
        level_rewards,
        levels_store,
        suggestions_channel,
        suggestions_log_channel,
        suggestions_anonymous,
        reports_channel,
        welcome_message,
        schedule,
        birthday_channel,
        birthday_message,
        birthdays,
        starboard_channel,
        starboard_emoji,
        starboard_threshold,
        starboard: starboard_store,
    };

    log(&format!(
        "running; reconciling every {} minute(s)",
        cfg.reconcile_minutes
    ));
    let mut backoff = Duration::from_secs(5);
    loop {
        match serve(&mut bot, &cfg).await {
            Ok(()) => return Ok(()), // stopped with Ctrl-C
            Err(e) if clyde::oauth::is_fatal(&e) => return Err(e),
            Err(e) => log(&format!(
                "events connection lost: {e}; retrying in {}s",
                backoff.as_secs()
            )),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(300));
    }
}

/// One events connection: subscribe, reconcile, then act on member and message
/// events until the socket drops (an error) or Ctrl-C is pressed (`Ok`).
async fn serve(bot: &mut Bot, cfg: &Config) -> Result<()> {
    let token = colibri::events_token(&bot.client, &bot.session).await?;
    let socket = events::connect(&cfg.events_host, &token, cfg.ca_file.as_deref()).await?;
    let (mut writer, mut reader) = socket.split();
    events::subscribe(&mut writer, &bot.space).await?;
    log("subscribed to member events");
    if !bot.channels.is_empty() {
        events::subscribe_channels(&mut writer, &bot.channels).await?;
    }

    // Joins are not replayed after a reconnect, so catch up first.
    if let Err(e) = bot.reconcile().await {
        log(&format!("reconcile failed: {e}"));
    }

    run_due_tasks(bot).await;
    run_due_repeaters(bot).await;
    poll_feeds(bot).await;
    let mut next_schedule_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(15),
        Duration::from_secs(15),
    );
    let mut next_repeater_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let mut next_feed_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(300),
        Duration::from_secs(300),
    );
    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
    let mut reconcile = tokio::time::interval(Duration::from_secs(cfg.reconcile_minutes * 60));
    reconcile.tick().await; // the catch-up above already ran

    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                events::heartbeat(&mut writer).await.map_err(|e| anyhow!("heartbeat failed: {e}"))?;
                if let Err(e) = bot.messages.save_if_dirty() {
                    log(&format!("could not save recent messages: {e}"));
                }
            }
            _ = next_schedule_tick.tick() => {
                run_due_tasks(bot).await;
                run_due_birthdays(bot).await;
            }
            _ = next_repeater_tick.tick() => run_due_repeaters(bot).await,
            _ = next_feed_tick.tick() => poll_feeds(bot).await,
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
                    welcome_member(bot, &did).await;
                    let line = logging::join_line(&did);
                    bot.log_event(logging::LogEntry {
                        category: logging::Category::Join,
                        channel: None,
                        member: Some(&did),
                        text: None,
                        line: &line,
                    }).await;
                }
                Some(Ok(Frame::MemberLeave { community, did })) if community == bot.space => {
                    log(&format!("member left: {did}"));
                    if !bot.session.dry_run {
                        match bot.schedule.cancel_role_tasks(&bot.space, &did) {
                            Ok(n) if n > 0 => log(&format!("cancelled {n} scheduled role task(s) for {did}")),
                            Ok(_) => {}
                            Err(e) => log(&format!("could not cancel scheduled role tasks for {did}: {e}")),
                        }
                    }
                    let roles = bot.member_roles.remove(&did).unwrap_or_default();
                    if bot.sticky_enabled {
                        if let Err(e) = bot.sticky.remember(&bot.space, &did, &roles, sticky::now_secs(), &bot.sticky_blacklist) {
                            log(&format!("could not remember roles for {did}: {e}"));
                        }
                    }
                    // A ban writes its log entry before the leave event, so the log tells us whether this leave was a ban.
                    let since = sticky::now_secs() as i64 - BAN_GOODBYE_WINDOW.as_secs() as i64;
                    let banned = if !allows(bot, clyde::oauth::Module::Greetings)
                        && !allows(bot, clyde::oauth::Module::Moderation)
                    {
                        false
                    } else {
                        match colibri::recent_ban(&bot.client, &bot.session, &bot.space, &did, since)
                            .await
                        {
                            Ok(banned) => banned,
                            Err(e) => {
                                log(&format!(
                                    "could not check the moderation log for {did}: {e}"
                                ));
                                false
                            }
                        }
                    };
                    let already = bot.banned_recently.get(&did).is_some_and(|t| t.elapsed() < BAN_GOODBYE_WINDOW);
                    if banned || already {
                        log(&format!("{did} was banned, so no goodbye"));
                        if banned && !already {
                            announce_ban(bot, &did).await;
                        }
                    } else {
                        farewell_member(bot, &did).await;
                    }
                    let line = logging::leave_line(&did);
                    bot.log_event(logging::LogEntry {
                        category: logging::Category::Join,
                        channel: None,
                        member: Some(&did),
                        text: None,
                        line: &line,
                    }).await;
                }
                Some(Ok(Frame::MemberUpdate { community, did, roles })) if community == bot.space => {
                    log(&format!("member updated: {did}"));
                    let before = bot.member_roles.insert(did.clone(), roles.clone());
                    let line = match before {
                        Some(before) => {
                            let added: Vec<String> = roles
                                .iter()
                                .filter(|r| !before.iter().any(|b| b == *r))
                                .map(|r| bot.role_label(r))
                                .collect();
                            let removed: Vec<String> = before
                                .iter()
                                .filter(|r| !roles.iter().any(|n| n == *r))
                                .map(|r| bot.role_label(r))
                                .collect();
                            if added.is_empty() && removed.is_empty() {
                                logging::member_update_line(&did)
                            } else {
                                logging::role_change_line(&did, &added, &removed)
                            }
                        }
                        None => logging::member_update_line(&did),
                    };
                    bot.log_event(logging::LogEntry {
                        category: logging::Category::Member,
                        channel: None,
                        member: Some(&did),
                        text: None,
                        line: &line,
                    }).await;
                }
                Some(Ok(Frame::MessageCreate { channel, did, text, uri, .. })) if did != bot.session.did && bot.channels.contains(&channel) => {
                    bot.messages.insert(uri, did.clone(), text.clone());
                    if bot.logging.log_messages {
                        let line = logging::message_line(&did, &channel, &text);
                        bot.log_event(logging::LogEntry {
                            category: logging::Category::Message,
                            channel: Some(&channel),
                            member: Some(&did),
                            text: Some(&text),
                            line: &line,
                        }).await;
                    }
                    if bot.levels_enabled {
                        award_message_xp(bot, &channel, &did, &text).await;
                    }
                    if let Some(idea) = suggestions::suggestion_text(&text) {
                        handle_suggestion(bot, &did, idea).await;
                    } else if let Some(report) = reports::parse_command(&text) {
                        handle_report(bot, &did, &report).await;
                    } else if let Some(command) = birthdays::parse(&text) {
                        handle_birthday(bot, &channel, &did, command).await;
                    } else if let Some(timed) = timed_command(bot, &text) {
                        match timed {
                            TimedCommand::Remind(command) => handle_reminder(bot, &channel, &did, command).await,
                            TimedCommand::Poll(poll) => handle_poll(bot, &channel, &did, poll).await,
                        }
                    } else {
                        let state = CommandState {
                            client: &bot.client,
                            session: &bot.session,
                            space: &bot.space,
                            lookup: bot.lookup(),
                            channel_names: &bot.channel_names,
                            welcome_message: bot.welcome_message.as_deref(),
                            commands: &bot.commands,
                            triggers: &bot.triggers,
                            levels_enabled: bot.levels_enabled,
                            levels_store: &bot.levels_store,
                        };
                        dispatch_command(&state, &channel, &did, &text).await;
                    }
                }
                Some(Ok(Frame::MessageUpdate { channel, did, text, uri, .. })) if did != bot.session.did && bot.channels.contains(&channel) => {
                    let old = bot.messages.insert(uri, did.clone(), text.clone()).map(|m| m.text);
                    if old.as_deref() != Some(text.as_str()) {
                        let ignored_old = old.as_deref().is_some_and(|old| bot.logging.is_ignored_prefix(old));
                        if !ignored_old {
                            let line = logging::edit_line(&did, &channel, old.as_deref().unwrap_or("(unknown)"), &text);
                            bot.log_event(logging::LogEntry {
                                category: logging::Category::Message,
                                channel: Some(&channel),
                                member: Some(&did),
                                text: Some(&text),
                                line: &line,
                            }).await;
                        }
                    }
                }
                Some(Ok(Frame::MessageDelete { channel, uri, author })) if bot.channels.contains(&channel) => {
                    let old = bot.messages.remove(&uri);
                    let (did, text) = match old {
                        Some(old) => (old.did, Some(old.text)),
                        None => {
                            let did = if author.is_empty() {
                                colibri::parse_message_uri(&uri).map(|target| target.author).unwrap_or_default()
                            } else {
                                author
                            };
                            (did, None)
                        }
                    };
                    if !did.is_empty() {
                        let line = logging::delete_line(&did, &channel, text.as_deref());
                        bot.log_event(logging::LogEntry {
                            category: logging::Category::Message,
                            channel: Some(&channel),
                            member: Some(&did),
                            text: text.as_deref(),
                            line: &line,
                        }).await;
                    }
                    if let Some(entry) = bot.starboard.get(&bot.space, &uri).cloned() {
                        remove_starboard_entry(bot, entry, "source message deleted").await;
                    }
                }
                Some(Ok(Frame::ChannelEvent { community, channel, name, change, is_text })) if community == bot.space => {
                    match change {
                        events::Change::Create if is_text && !bot.channels.contains(&channel) => bot.channels.push(channel.clone()),
                        events::Change::Delete => bot.channels.retain(|c| c != &channel),
                        _ => {}
                    }
                    let old_name = bot.channel_names.get(&channel).cloned();
                    let resolved = if change == events::Change::Delete {
                        old_name
                    } else if !name.is_empty() {
                        bot.channel_names.insert(channel.clone(), name.clone());
                        Some(name)
                    } else {
                        let channel_result = colibri::get_channel(&bot.client, &bot.session, &channel).await;
                        match channel_result {
                            Ok(info) if !info.name.is_empty() => {
                                bot.channel_names.insert(channel.clone(), info.name.clone());
                                Some(info.name)
                            }
                            Ok(_) => old_name,
                            Err(e) => {
                                log(&format!("could not read channel name for logging: {e}"));
                                old_name
                            }
                        }
                    };
                    let line = logging::channel_event_line(change, &channel, resolved.as_deref());
                    bot.log_event(logging::LogEntry {
                        category: logging::Category::Server,
                        channel: Some(&channel),
                        member: None,
                        text: None,
                        line: &line,
                    }).await;
                }
                Some(Ok(Frame::RoleEvent { community, rkey, name, change })) if community == bot.space => {
                    let old_name = bot.role_names.get(&rkey).cloned();
                    let resolved = if change == events::Change::Delete {
                        old_name
                    } else if !name.is_empty() {
                        bot.role_names.insert(rkey.clone(), name.clone());
                        Some(name)
                    } else {
                        let roles_result = colibri::list_roles(&bot.client, &bot.session, &bot.space).await;
                        match roles_result {
                            Ok(roles) => {
                                let refreshed: HashMap<String, String> = roles.into_iter().map(|r| (r.rkey, r.name)).collect();
                                let found = refreshed.get(&rkey).cloned();
                                bot.role_names = refreshed;
                                found.or(old_name)
                            }
                            Err(e) => {
                                log(&format!("could not refresh role names for logging: {e}"));
                                old_name
                            }
                        }
                    };
                    let line = logging::role_event_line(change, &rkey, resolved.as_deref());
                    bot.log_event(logging::LogEntry {
                        category: logging::Category::Server,
                        channel: None,
                        member: None,
                        text: None,
                        line: &line,
                    }).await;
                }
                Some(Ok(Frame::ModerationAction { community, action, subject, moderator, reason })) if community == bot.space => {
                    log(&format!("moderation event: {action} {subject}"));
                    if action == "ban" && !bot.banned_recently.get(&subject).is_some_and(|t| t.elapsed() < BAN_GOODBYE_WINDOW) {
                        announce_ban(bot, &subject).await;
                    }
                    let line = logging::moderation_line(&action, &subject, &moderator, reason.as_deref());
                    bot.log_event(logging::LogEntry {
                        category: logging::Category::Member,
                        channel: None,
                        member: Some(&subject),
                        text: None,
                        line: &line,
                    }).await;
                }
                Some(Ok(Frame::Reaction { channel, actor, emoji, target_did, target_rkey, added })) if actor != bot.session.did => {
                    handle_reaction(bot, &channel, &actor, &emoji, &target_did, &target_rkey, added).await;
                }
                Some(Ok(Frame::Error(e))) => log(&format!("events error frame: {e}")),
                Some(Ok(_)) => {}
            },
            _ = tokio::signal::ctrl_c() => {
                let _ = bot.messages.save_if_dirty();
                log("stopped");
                return Ok(());
            }
        }
    }
}
