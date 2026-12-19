//! clyde command line.
//!
//!   clyde              run the role bot until stopped
//!   clyde avatar FILE  write the bot's avatar to FILE (changes nothing)
//!   clyde set-avatar   set the bot's profile picture to its avatar
//!   clyde jetstream    log new livestream records (changes nothing on Colibri)
//!   clyde mod ACTION DID [REASON] warn, kick, ban, unban or softban a member and log a case
//!   clyde mod warns [DID] | removewarn RKEY | clearwarns DID
//!   clyde automod      watch text channels and log or act on automod hits
//!   clyde command list|add|remove custom !name replies
//!   clyde trigger list|add|remove keyword triggers
//!   clyde settings show          print the settings stored for COLIBRI_BOT_SPACE_DID
//!   clyde settings set ROLE LIST store the settings (honours COLIBRI_BOT_DRY_RUN)

use anyhow::{anyhow, bail, Context, Result};
use clyde::cases;
use clyde::automod;
use clyde::commands;
use clyde::colibri::{Session, Write};
use clyde::config::Config;
use clyde::events::{self, Frame};
use clyde::grant::{self, Outcome};
use clyde::{announce, jetstream, logging, sticky, welcome};
use clyde::settings;
use clyde::{bluesky, colibri, config, profile};
use futures_util::StreamExt;
use std::collections::HashSet;
use std::time::Duration;

fn log(message: &str) {
    println!("[clyde {}] {message}", clyde::time::now_iso());
}

fn http(ca_file: Option<&str>) -> Result<reqwest::Client> {
    Ok(clyde::tls::http_builder(reqwest::Client::builder().user_agent("clyde"), ca_file)?.build()?)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("avatar") => {
            let out = args.get(1).map(String::as_str).unwrap_or("avatar.png");
            let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE to the bot account")?;
            let (account, png) = profile::avatar_png(&http(None)?, &identifier).await?;
            std::fs::write(out, png)?;
            log(&format!("wrote avatar for {} to {out} (not uploaded)", account.handle));
            Ok(())
        }
        Some("set-avatar") => {
            let identifier = std::env::var("COLIBRI_BOT_HANDLE").context("Set COLIBRI_BOT_HANDLE")?;
            let password = std::env::var("COLIBRI_BOT_PASSWORD").context("Set COLIBRI_BOT_PASSWORD")?;
            let dry_run = config::parse_dry_run(std::env::var("COLIBRI_BOT_DRY_RUN").ok())?;
            let (account, cid) = profile::set_avatar(&http(None)?, &identifier, &password, dry_run).await?;
            match cid {
                Some(cid) => log(&format!("set avatar for {} (blob {cid})", account.handle)),
                None => log(&format!("[dry run] would set avatar for {}; nothing uploaded", account.handle)),
            }
            Ok(())
        }
        Some("jetstream") => jetstream_listen().await,
        Some("settings") => settings_command(&args[1..]).await,
        Some("command") => command_command(&args[1..]).await,
        Some("trigger") => trigger_command(&args[1..]).await,
        Some("mod") => mod_command(&args[1..]).await,
        Some("automod") => automod_listen().await,
        None | Some("run") => run().await,
        Some(other) => bail!("unknown command \"{other}\"; use avatar, set-avatar, jetstream, automod, mod, command, trigger, settings or run"),
    }
}

/// Logs each new livestream record from Jetstream, announces it when the space
/// has an announcement channel and follows the streamer, and keeps listening,
/// reconnecting with backoff and resuming from the saved cursor.
async fn jetstream_listen() -> Result<()> {
    let cfg: Config = config::from_env()?;
    let cursor_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_JETSTREAM_CURSOR_FILE").unwrap_or_else(|_| ".clyde-jetstream-cursor".into()),
    );
    let announced_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_ANNOUNCED_FILE").unwrap_or_else(|_| ".clyde-announced".into()),
    );
    let host = std::env::var("COLIBRI_BOT_JETSTREAM_HOST").unwrap_or_else(|_| jetstream::JETSTREAM_HOST.into());
    let client = http(cfg.ca_file.as_deref())?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
    session.dry_run = cfg.dry_run;
    let mut announced = clyde::announced::Announced::load(&announced_path)?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    log(&format!("listening for {} on Jetstream at {host}; cursor in {}", jetstream::LIVESTREAM_COLLECTION, cursor_path.display()));
    // The socket runs in its own task. Handling events in the same select would
    // cancel the socket read on every event and reconnect each time.
    let ca_file = cfg.ca_file.clone();
    let listener = tokio::spawn(async move {
        let mut seen = jetstream::Seen::new(10_000);
        let mut backoff = Duration::from_secs(5);
        loop {
            if let Err(e) = jetstream::listen(&host, &cursor_path, &mut seen, &tx, ca_file.as_deref()).await {
                log(&format!("jetstream connection lost: {e}; retrying in {}s", backoff.as_secs()));
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(300));
            }
        }
    });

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
                }
            }
            _ = tokio::signal::ctrl_c() => {
                listener.abort();
                log("stopped");
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Posts a line to the space's log channel, if it has one. Failures are logged, not fatal.
async fn log_to_channel(client: &reqwest::Client, session: &Session, space: &str, text: &str) {
    match settings::get(client, session, space).await {
        Ok(Some(stored)) => match logging::log_line(client, session, &stored, text).await {
            Ok(Some(Write::Applied)) => {}
            Ok(Some(Write::DryRun)) => log(&format!("[dry run] would log to the log channel: {text}")),
            Ok(None) => {}
            Err(e) => log(&format!("could not write to the log channel: {e}")),
        },
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for logging: {e}")),
    }
}

/// Posts a welcome message if the space has a welcome channel set.
async fn welcome_member(bot: &Bot, did: &str) {
    match settings::get(&bot.client, &bot.session, &bot.space).await {
        Ok(Some(stored)) => match welcome::welcome(&bot.client, &bot.session, &stored, did).await {
            Ok(Some(Write::Applied)) => log(&format!("welcomed {did}")),
            Ok(Some(Write::DryRun)) => log(&format!("[dry run] would welcome {did}")),
            Ok(None) => {}
            Err(e) => log(&format!("could not welcome {did}: {e}")),
        },
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for the welcome: {e}")),
    }
}

/// Posts a farewell message if the space has a farewell channel set.
async fn farewell_member(bot: &Bot, did: &str) {
    match settings::get(&bot.client, &bot.session, &bot.space).await {
        Ok(Some(stored)) => match welcome::farewell(&bot.client, &bot.session, &stored, did).await {
            Ok(Some(Write::Applied)) => log(&format!("said goodbye to {did}")),
            Ok(Some(Write::DryRun)) => log(&format!("[dry run] would say goodbye to {did}")),
            Ok(None) => {}
            Err(e) => log(&format!("could not say goodbye to {did}: {e}")),
        },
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
        Ok(Some(stored)) => match announce::announce(client, session, &stored, &cfg.bsky_api, livestream).await {
            Ok(Some(Write::Applied)) => {
                log(&format!("announced {}", livestream.uri));
                if let Err(e) = announced.record(&livestream.uri) {
                    log(&format!("could not save announced record: {e}"));
                }
            }
            Ok(Some(Write::DryRun)) => log(&format!("[dry run] would announce {}", livestream.uri)),
            Ok(None) => {}
            Err(e) => log(&format!("could not announce {}: {e}", livestream.uri)),
        },
        Ok(None) => {}
        Err(e) => log(&format!("could not read settings for announcements: {e}")),
    }
}

/// `clyde mod warn|kick|ban|unban|softban DID [REASON...] [--hide-messages]`.
/// `clyde mod warns [DID]`, `clyde mod removewarn RKEY` and `clyde mod clearwarns DID`.
/// Performs the action (kick, ban, unban, softban; warn is case-only), then writes a case
/// record to the bot's repo. Every step honours COLIBRI_BOT_DRY_RUN.
async fn mod_command(args: &[String]) -> Result<()> {
    let hide_messages = args.iter().any(|a| a == "--hide-messages");
    let rest: Vec<&String> = args.iter().filter(|a| *a != "--hide-messages").collect();
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
    session.dry_run = cfg.dry_run;
    let space = cfg.space_did.clone();

    // Warning management works on existing case records.
    match rest.first().map(|s| s.as_str()) {
        Some("warns") => {
            let subject = rest.get(1).map(|s| s.as_str());
            if let Some(did) = subject {
                if !did.starts_with("did:") {
                    bail!("the member must be given as a DID");
                }
            }
            let all = cases::list(&client, &session).await?;
            let mut found = false;
            for stored in all.iter().filter(|c| c.case.space == space && c.case.action == cases::CaseAction::Warn) {
                if subject.is_some_and(|did| did != stored.case.subject) {
                    continue;
                }
                found = true;
                println!("{}  {}  {}  {}", stored.rkey, stored.case.subject, stored.case.created_at, stored.case.reason.as_deref().unwrap_or(""));
            }
            if !found {
                log("no warnings found");
            }
            return Ok(());
        }
        Some("removewarn") => {
            let Some(rkey) = rest.get(1).map(|s| s.as_str()) else { bail!("usage: clyde mod removewarn RKEY") };
            let all = cases::list(&client, &session).await?;
            let Some(stored) = all.into_iter().find(|c| c.rkey == rkey && c.case.space == space && c.case.action == cases::CaseAction::Warn) else {
                bail!("no warning with record key {rkey} in this space");
            };
            match cases::delete(&client, &session, &stored.rkey).await? {
                Write::Applied => log(&format!("removed warning {rkey} for {}", stored.case.subject)),
                Write::DryRun => log(&format!("[dry run] would remove warning {rkey} for {}", stored.case.subject)),
            }
            return Ok(());
        }
        Some("clearwarns") => {
            let Some(did) = rest.get(1).map(|s| s.as_str()) else { bail!("usage: clyde mod clearwarns DID") };
            if !did.starts_with("did:") {
                bail!("the member must be given as a DID");
            }
            let all = cases::list(&client, &session).await?;
            let targets: Vec<cases::StoredCase> = all
                .into_iter()
                .filter(|c| c.case.space == space && c.case.action == cases::CaseAction::Warn && c.case.subject == did)
                .collect();
            if targets.is_empty() {
                log(&format!("no warnings for {did}"));
                return Ok(());
            }
            let mut removed = 0usize;
            for stored in &targets {
                match cases::delete(&client, &session, &stored.rkey).await? {
                    Write::Applied => removed += 1,
                    Write::DryRun => log(&format!("[dry run] would remove warning {}", stored.rkey)),
                }
            }
            if session.dry_run {
                log(&format!("[dry run] would clear {} warning(s) for {did}", targets.len()));
            } else {
                log(&format!("cleared {removed} warning(s) for {did}"));
            }
            return Ok(());
        }
        _ => {}
    }

    let (action, subject) = match (rest.first().map(|s| s.as_str()), rest.get(1)) {
        (Some("warn"), Some(d)) => (cases::CaseAction::Warn, d.to_string()),
        (Some("kick"), Some(d)) => (cases::CaseAction::Kick, d.to_string()),
        (Some("ban"), Some(d)) => (cases::CaseAction::Ban, d.to_string()),
        (Some("unban"), Some(d)) => (cases::CaseAction::Unban, d.to_string()),
        (Some("softban"), Some(d)) => (cases::CaseAction::Softban, d.to_string()),
        _ => bail!("usage: clyde mod warn|kick|ban|unban|softban DID [REASON...] [--hide-messages] | warns [DID] | removewarn RKEY | clearwarns DID"),
    };
    if !subject.starts_with("did:") {
        bail!("the member must be given as a DID");
    }
    let reason = Some(rest[2..].iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")).filter(|r| !r.is_empty());
    let reason_ref = reason.as_deref();

    let performed = match action {
        cases::CaseAction::Warn => Write::Applied,
        cases::CaseAction::Kick => colibri::kick(&client, &session, &space, &subject, reason_ref).await?,
        cases::CaseAction::Ban => colibri::ban(&client, &session, &space, &subject, reason_ref, hide_messages).await?,
        cases::CaseAction::Unban => colibri::unban(&client, &session, &space, &subject, reason_ref).await?,
        cases::CaseAction::Softban => {
            let banned = colibri::ban(&client, &session, &space, &subject, reason_ref, true).await?;
            let unbanned = colibri::unban(&client, &session, &space, &subject, reason_ref).await?;
            if banned == Write::DryRun || unbanned == Write::DryRun { Write::DryRun } else { Write::Applied }
        }
    };
    let verb = format!("{action:?}").to_lowercase();
    match (action, performed) {
        (cases::CaseAction::Warn, _) => log(&format!("warning recorded for {subject} (no Colibri action)")),
        (_, Write::Applied) => log(&format!("{verb} applied to {subject}")),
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
            log_to_channel(&client, &session, &cfg.space_did, &format!("{verb} {subject} by {who}{suffix}")).await;
        }
        Write::DryRun => log(&format!("[dry run] would log a case for {verb} on {subject}")),
    }
    Ok(())
}

/// `clyde automod`: subscribes to the space's text channels, logs automod hits,
/// and applies the space's configured automodAction (default log-only).
async fn automod_listen() -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
    session.dry_run = cfg.dry_run;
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
    let action = stored.as_ref().and_then(|s| s.automod_action).unwrap_or(settings::AutomodAction::Log);
    let rules = automod::Rules { words, max_messages: 5, window_ms: 10_000 };
    let channels = colibri::text_channels(&client, &session, &cfg.space_did).await?;
    log(&format!("automod ({}) watching {} text channel(s), {} word(s)", action.as_str(), channels.len(), rules.words.len()));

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
                Some(Ok(Frame::MessageCreate { channel, did, text, uri, .. })) if did != session.did => {
                    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64;
                    let hits = automod::check(&rules, &mut history, &did, &text, now_ms);
                    if hits.is_empty() { continue; }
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
    let AutomodMessage { did, channel, uri, hits } = *message;
    let reason = format!("automod: {}", automod::describe_hits(hits));
    let result: Result<(String, Write)> = match action {
        settings::AutomodAction::Log => return,
        settings::AutomodAction::Hide => colibri::block_message(client, session, &cfg.space_did, uri).await.map(|w| ("hide message".to_string(), w)),
        settings::AutomodAction::Kick => colibri::kick(client, session, &cfg.space_did, did, Some(&reason)).await.map(|w| ("kick".to_string(), w)),
        settings::AutomodAction::Ban => colibri::ban(client, session, &cfg.space_did, did, Some(&reason), false).await.map(|w| ("ban".to_string(), w)),
        settings::AutomodAction::Warn => Ok(("warn".to_string(), if session.dry_run { Write::DryRun } else { Write::Applied })),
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
                    Ok(Write::DryRun) => log(&format!("[dry run] would log an automod case for {did}")),
                    Err(e) => log(&format!("could not log automod case for {did}: {e}")),
                }
            }
            let where_ = channel.rsplit('/').next().unwrap_or(channel);
            log_to_channel(client, session, &cfg.space_did, &format!("automod {what}: {did} in {where_} ({reason})")).await;
        }
        Err(e) => log(&format!("automod {} failed for {did}: {e}", action.as_str())),
    }
}

/// `clyde command list`, `clyde command add NAME REPLY...` and `clyde command remove NAME`.
/// Commands live in the space's settings record, so the space needs settings first.
async fn command_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
    session.dry_run = cfg.dry_run;
    let usage = "usage: clyde command list | add NAME REPLY... | remove NAME";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let saved = match args {
        [sub] if sub == "list" => {
            for c in &stored.commands {
                println!("!{}  {}", c.name, c.reply);
            }
            return Ok(());
        }
        [sub, name, reply @ ..] if sub == "add" && !reply.is_empty() => {
            let name = name.trim_start_matches('!').to_lowercase();
            stored.commands.retain(|c| c.name != name);
            stored.commands.push(settings::Command { name: name.clone(), reply: reply.join(" ") });
            stored.commands.sort_by(|a, b| a.name.cmp(&b.name));
            settings::put(&client, &session, &stored).await?;
            format!("command !{name}")
        }
        [sub, name] if sub == "remove" => {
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
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
    session.dry_run = cfg.dry_run;
    let usage = "usage: clyde trigger list | add PHRASE REPLY... | remove PHRASE";
    let Some(mut stored) = settings::get(&client, &session, &cfg.space_did).await? else {
        bail!("no settings stored for this space; run `clyde settings set` first");
    };
    let saved = match args {
        [sub] if sub == "list" => {
            for t in &stored.triggers {
                println!("{}  ->  {}", t.contains, t.reply);
            }
            return Ok(());
        }
        [sub, phrase, reply @ ..] if sub == "add" && !reply.is_empty() => {
            let phrase = phrase.trim().to_string();
            stored.triggers.retain(|t| !t.contains.eq_ignore_ascii_case(&phrase));
            stored.triggers.push(settings::Trigger { contains: phrase.clone(), reply: reply.join(" ") });
            stored.triggers.sort_by_key(|t| t.contains.to_lowercase());
            settings::put(&client, &session, &stored).await?;
            format!("trigger {phrase}")
        }
        [sub, phrase] if sub == "remove" => {
            let before = stored.triggers.len();
            stored.triggers.retain(|t| !t.contains.eq_ignore_ascii_case(phrase.trim()));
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

/// `clyde settings show` and `clyde settings set ROLE LIST`, for the bot's own repo.
async fn settings_command(args: &[String]) -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
    session.dry_run = cfg.dry_run;
    match args.first().map(String::as_str) {
        Some("show") => match settings::get(&client, &session, &cfg.space_did).await? {
            Some(s) => println!("{}", serde_json::to_string_pretty(&s.to_record())?),
            None => log("no settings stored for this space"),
        },
        Some("set") => {
            let usage = "usage: clyde settings set ROLE LIST_AT_URI [--announce CHANNEL] [--welcome CHANNEL] [--welcome-message TEXT] [--farewell CHANNEL] [--farewell-message TEXT] [--log CHANNEL] [--log-messages true|false] [--join-role NAME]... [--sticky-roles true|false] [--sticky-blacklist NAME]... [--automod-action log|hide|warn|kick|ban] [--automod-word WORD]...";
            let [_, role, list, flags @ ..] = args else { bail!("{usage}") };
            // Flags replace one field each. Anything not given keeps its stored value.
            let mut stored = settings::get(&client, &session, &cfg.space_did).await?.unwrap_or_else(|| settings::SpaceSettings {
                space: cfg.space_did.clone(),
                role_name: String::new(),
                list: String::new(),
                dids: vec![],
                announce_channel: None,
                welcome_channel: None,
                farewell_channel: None,
                log_channel: None,
                join_roles: vec![],
                log_messages: false,
                commands: vec![],
                welcome_message: None,
                farewell_message: None,
                sticky_roles: false,
                sticky_role_blacklist: vec![],
                automod_words: vec![],
                automod_action: None,
                triggers: vec![],
            });
            let mut rest = flags.iter();
            while let Some(flag) = rest.next() {
                let value = rest.next().cloned();
                match (flag.as_str(), value) {
                    ("--announce", Some(channel)) => stored.announce_channel = Some(channel),
                    ("--welcome", Some(channel)) => stored.welcome_channel = Some(channel),
                    ("--welcome-message", Some(message)) => stored.welcome_message = Some(message),
                    ("--farewell", Some(channel)) => stored.farewell_channel = Some(channel),
                    ("--farewell-message", Some(message)) => stored.farewell_message = Some(message),
                    ("--log", Some(channel)) => stored.log_channel = Some(channel),
                    ("--log-messages", Some(value)) => stored.log_messages = value.parse::<bool>().map_err(|_| anyhow!("--log-messages takes true or false"))?,
                    ("--join-role", Some(name)) => {
                        if !stored.join_roles.contains(&name) {
                            stored.join_roles.push(name);
                        }
                    }
                    ("--sticky-roles", Some(value)) => stored.sticky_roles = value.parse::<bool>().map_err(|_| anyhow!("--sticky-roles takes true or false"))?,
                    ("--sticky-blacklist", Some(name)) => {
                        if !stored.sticky_role_blacklist.contains(&name) {
                            stored.sticky_role_blacklist.push(name);
                        }
                    }
                    ("--automod-action", Some(value)) => {
                        stored.automod_action = Some(settings::AutomodAction::parse(&value).ok_or_else(|| anyhow!("--automod-action takes log, hide, warn, kick or ban"))?);
                    }
                    ("--automod-word", Some(word)) => {
                        let word = word.trim().to_lowercase();
                        if !word.is_empty() && !stored.automod_words.contains(&word) {
                            stored.automod_words.push(word);
                        }
                    }
                    _ => bail!("{usage}"),
                }
            }
            let list = if list.starts_with("at://") { list.clone() } else { bluesky::resolve_list_uri(&client, &cfg.bsky_api, list).await? };
            let record = settings::SpaceSettings { role_name: role.clone(), list, ..stored };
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
    list_uri: String,
    bsky_api: String,
    /// Custom `!name` replies, read when clyde starts.
    commands: Vec<settings::Command>,
    /// Keyword triggers, read when clyde starts.
    triggers: Vec<settings::Trigger>,
    /// Text channels (space-refs) where commands are answered and messages are logged.
    channels: Vec<String>,
    /// Whether each message in a text channel is logged, read when clyde starts.
    log_messages: bool,
    /// Where logged messages go, if a log channel is set.
    log_channel: Option<String>,
    /// Whether roles are remembered and restored when members rejoin.
    sticky_enabled: bool,
    /// Role keys sticky roles never restores.
    sticky_blacklist: HashSet<String>,
    sticky: sticky::StickyRoles,
    /// Latest known role set per member, used to remember roles when they leave.
    member_roles: std::collections::HashMap<String, Vec<String>>,
    /// Recent message text by at-uri, for edit and delete logging.
    messages: std::collections::HashMap<String, CachedMessage>,
}

struct CachedMessage {
    did: String,
    channel: String,
    text: String,
}

impl Bot {
    /// Reads the list afresh and grants the role to every listed member who lacks it.
    async fn reconcile(&mut self) -> Result<Outcome> {
        let listed: HashSet<String> = bluesky::fetch_list_members(&self.client, &self.bsky_api, &self.list_uri).await?.into_iter().collect();
        log(&format!("listed {} member(s)", listed.len()));
        let (outcome, members) = grant::reconcile_members(&self.client, &self.session, &self.space, &listed, &self.role_key, &log).await?;
        for member in members {
            self.member_roles.insert(member.did, member.roles);
        }
        self.sticky.prune(sticky::now_secs());
        Ok(outcome)
    }

    /// Grants join roles, the list role and remembered sticky roles to a member who has just joined.
    async fn on_join(&mut self, did: &str, roles: &[String]) -> Result<()> {
        let listed: HashSet<String> = bluesky::fetch_list_members(&self.client, &self.bsky_api, &self.list_uri).await?.into_iter().collect();
        let mut grants = self.join_role_keys.clone();
        if listed.contains(did) {
            grants.push(self.role_key.clone());
        }
        if self.sticky_enabled {
            let saved = self.sticky.roles_for(&self.space, did, sticky::now_secs(), &self.sticky_blacklist);
            for key in saved {
                if self.role_keys.contains(&key) && !grants.contains(&key) {
                    grants.push(key);
                }
            }
        }
        match grant::roles_after_join(roles, &grants) {
            Some(next) => match colibri::set_member_roles(&self.client, &self.session, &self.space, did, &next).await? {
                colibri::Write::Applied => {
                    log(&format!("role applied on join for {did}"));
                    self.member_roles.insert(did.to_string(), next);
                    if self.sticky_enabled && !self.session.dry_run {
                        if let Err(e) = self.sticky.forget(&self.space, did) {
                            log(&format!("could not clear sticky roles for {did}: {e}"));
                        }
                    }
                }
                colibri::Write::DryRun => log(&format!("[dry run] would apply role on join for {did}")),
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
        Ok(())
    }
}

async fn run() -> Result<()> {
    let cfg: Config = config::from_env()?;
    let client = http(cfg.ca_file.as_deref())?;
    let mut session = colibri::login(&client, &cfg.bot_identifier, &cfg.bot_password, &cfg.plc_url, &cfg.bsky_api).await?;
    session.appview_did = cfg.appview_did.clone();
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
    let stored = settings::get(&client, &session, &space).await?;
    let commands = stored.as_ref().map(|s| s.commands.clone()).unwrap_or_default();
    let triggers = stored.as_ref().map(|s| s.triggers.clone()).unwrap_or_default();
    let join_role_names = stored.as_ref().map(|s| s.join_roles.clone()).unwrap_or_default();
    let log_messages = stored.as_ref().is_some_and(|s| s.log_messages);
    let log_channel = stored.as_ref().and_then(|s| s.log_channel.clone());
    let sticky_enabled = stored.as_ref().is_some_and(|s| s.sticky_roles);
    let sticky_blacklist_names = stored.as_ref().map(|s| s.sticky_role_blacklist.clone()).unwrap_or_default();
    let (role_name, list) = match stored {
        Some(stored) => {
            log(&format!("using stored settings for this space (role \"{}\")", stored.role_name));
            (stored.role_name, stored.list)
        }
        None => (cfg.role_name.clone(), cfg.list.clone()),
    };
    let channels = colibri::text_channels(&client, &session, &space).await?;
    let roles = colibri::list_roles(&client, &session, &space).await?;
    let role_key = grant::find_role_key(&roles, &role_name)?;
    let join_role_keys = join_role_names.iter().map(|n| grant::find_role_key(&roles, n)).collect::<Result<Vec<_>>>()?;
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
    let list_uri = bluesky::resolve_list_uri(&client, &cfg.bsky_api, &list).await?;
    if !commands.is_empty() {
        log(&format!("{} custom command(s) loaded; restart clyde to pick up changes", commands.len()));
    }
    if !triggers.is_empty() {
        log(&format!("{} keyword trigger(s) loaded; restart clyde to pick up changes", triggers.len()));
    }
    let sticky_path = std::path::PathBuf::from(
        std::env::var("COLIBRI_BOT_STICKY_ROLES_FILE").unwrap_or_else(|_| ".clyde-sticky-roles.json".into()),
    );
    let sticky = sticky::StickyRoles::load(&sticky_path)
        .with_context(|| format!("could not load sticky roles from {}", sticky_path.display()))?;
    let mut bot = Bot {
        client,
        session,
        space,
        role_key,
        join_role_keys,
        role_keys,
        list_uri,
        bsky_api: cfg.bsky_api.clone(),
        commands,
        triggers,
        channels,
        log_messages,
        log_channel,
        sticky_enabled,
        sticky_blacklist,
        sticky,
        member_roles: std::collections::HashMap::new(),
        messages: std::collections::HashMap::new(),
    };

    log(&format!("running; reconciling every {} minute(s)", cfg.reconcile_minutes));
    let mut backoff = Duration::from_secs(5);
    loop {
        match serve(&mut bot, &cfg).await {
            Ok(()) => return Ok(()), // stopped with Ctrl-C
            Err(e) => log(&format!("events connection lost: {e}; retrying in {}s", backoff.as_secs())),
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
    if (!bot.commands.is_empty() || !bot.triggers.is_empty() || bot.log_messages || bot.log_channel.is_some())
        && !bot.channels.is_empty()
    {
        events::subscribe_channels(&mut writer, &bot.channels).await?;
    }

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
                    welcome_member(bot, &did).await;
                    log_to_channel(&bot.client, &bot.session, &bot.space, &format!("joined: {did}")).await;
                }
                Some(Ok(Frame::MemberLeave { community, did })) if community == bot.space => {
                    log(&format!("member left: {did}"));
                    let roles = bot.member_roles.remove(&did).unwrap_or_default();
                    if bot.sticky_enabled {
                        if let Err(e) = bot.sticky.remember(&bot.space, &did, &roles, sticky::now_secs(), &bot.sticky_blacklist) {
                            log(&format!("could not remember roles for {did}: {e}"));
                        }
                    }
                    farewell_member(bot, &did).await;
                    log_to_channel(&bot.client, &bot.session, &bot.space, &format!("left: {did}")).await;
                }
                Some(Ok(Frame::MessageCreate { channel, did, text, uri, .. })) if did != bot.session.did && bot.channels.contains(&channel) => {
                    if bot.messages.len() > 10_000 {
                        bot.messages.clear();
                    }
                    bot.messages.insert(uri, CachedMessage { did: did.clone(), channel: channel.clone(), text: text.clone() });
                    if bot.log_messages {
                        if let Some(log_channel) = bot.log_channel.as_ref().filter(|c| **c != channel) {
                            let line = logging::message_line(&did, &channel, &text);
                            if let Err(e) = colibri::post_message(&bot.client, &bot.session, log_channel, &line).await {
                                log(&format!("could not log a message from {did}: {e}"));
                            }
                        }
                    }
                    if let Some(reply) = commands::reply(&bot.commands, &text) {
                        let rendered = commands::render_reply(reply, &did, &bot.space);
                        match colibri::post_message(&bot.client, &bot.session, &channel, &rendered).await {
                            Ok(colibri::Write::Applied) => log(&format!("answered a command from {did}")),
                            Ok(colibri::Write::DryRun) => log(&format!("[dry run] would answer a command from {did}")),
                            Err(e) => log(&format!("could not answer a command from {did}: {e}")),
                        }
                    } else if let Some(reply) = commands::trigger_reply(&bot.triggers, &text) {
                        let rendered = commands::render_reply(reply, &did, &bot.space);
                        match colibri::post_message(&bot.client, &bot.session, &channel, &rendered).await {
                            Ok(colibri::Write::Applied) => log(&format!("answered a trigger from {did}")),
                            Ok(colibri::Write::DryRun) => log(&format!("[dry run] would answer a trigger from {did}")),
                            Err(e) => log(&format!("could not answer a trigger from {did}: {e}")),
                        }
                    } else if commands::parse(&text).as_deref() == Some("help") {
                        let help = commands::help_text(&bot.commands);
                        match colibri::post_message(&bot.client, &bot.session, &channel, &help).await {
                            Ok(colibri::Write::Applied) => log(&format!("answered !help from {did}")),
                            Ok(colibri::Write::DryRun) => log(&format!("[dry run] would answer !help from {did}")),
                            Err(e) => log(&format!("could not answer !help from {did}: {e}")),
                        }
                    }
                }
                Some(Ok(Frame::MessageUpdate { channel, did, text, uri, .. })) if did != bot.session.did && bot.channels.contains(&channel) => {
                    let old = bot.messages.get(&uri).map(|m| m.text.clone());
                    bot.messages.insert(uri, CachedMessage { did: did.clone(), channel: channel.clone(), text: text.clone() });
                    if let Some(old) = old.filter(|old| *old != text) {
                        let line = logging::edit_line(&did, &channel, &old, &text);
                        log_to_channel(&bot.client, &bot.session, &bot.space, &line).await;
                    }
                }
                Some(Ok(Frame::MessageDelete { channel, uri })) if bot.channels.contains(&channel) => {
                    if let Some(old) = bot.messages.remove(&uri) {
                        let line = logging::delete_line(&old.did, &old.channel, Some(&old.text));
                        log_to_channel(&bot.client, &bot.session, &bot.space, &line).await;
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
