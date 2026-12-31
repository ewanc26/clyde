<p align="center"><img src="site/public/assets/logo.svg" width="96" height="96" alt="The Clyde logo: a river winding through an indigo square and widening towards the sea"></p>

# clyde

Website: https://clyde.croft.click

A general-purpose bot for Colibri Social: auto-roles, reaction roles, moderation, automod, logging, greetings, suggestions, starboard, custom commands and triggers, and Atmosphere announcements. It aims to cover the same ground as Carl-bot for Colibri spaces. See [docs/carl-parity.md](docs/carl-parity.md) for the feature map and open issues.

## Features

- **List role on join:** when a listed member joins the space, the bot grants the role straight away.
- **Reconciliation:** every `COLIBRI_BOT_RECONCILE_MINUTES` (default 15), it walks the whole space and grants the role to any listed member who lacks it. Colibri does not replay membership events, so this catches joins that happened while the bot was offline.
- It only grants; removing someone from the list does not remove the role.
- **Join and sticky roles:** per-space `joinRoles` apply to every joiner; `stickyRoles` restores a member's roles if they rejoin within 30 days (with an optional role-name blacklist).
- **Greetings:** welcome and farewell templates with `{user}`, `{space}` and `{random: a ~ b}` variables, posted on join and leave.
- **Reaction roles:** bindings on panel messages with five modes (`normal`, `reversed`, `verify`, `unique`, `binding`); `clyde rr list|add|panel|remove` creates panels and bindings.
- **Timed roles and temporary moderation:** delayed join roles (`timedRoles`), temporary roles (`clyde temprole add|list|cancel`) and `clyde mod tempban MEMBER DURATION`, driven by a persisted schedule file that clyde processes while running.
- **Repeaters:** per-space scheduled messages posted to a channel on an interval (`clyde repeater list|add|edit|enable|disable|remove`), with template variables, optional rich-text facets, and persisted next-run state so restarts continue the cadence without duplicate posts.
- **Feeds and notifications:** per-space RSS/Atom and Bluesky account feed subscriptions (`clyde feed list|add|edit|enable|disable|remove`) with optional mention/role, persisted dedupe state, RSS polling in `clyde run` and Bluesky post announcements through `clyde jetstream`.
- **Levels and XP:** opt-in per-message XP with configurable range and cooldown, role rewards at configured levels (`clyde levels`), `!rank [MEMBER]` and `!leaderboard` chat commands, and bounded persisted state.
- **Reminders and polls:** `!remind DURATION TEXT` (up to 30 days, 10 pending per member) mentions you in the channel when it is due; `!reminders` lists yours and `!remind cancel ID` cancels one. `!poll [DURATION] QUESTION | option | ...` posts 2 to 9 numbered reactions as public votes and, with a duration, posts the result when it ends.
- **Birthdays:** `!birthday set MM-DD` saves your birthday (month and day only, no year) and `!birthday clear` removes it. On the day, Clyde posts in the space's `birthdayChannel` (set with `--birthday-channel`), in UTC. Birthdays are kept in a local file, `.clyde-birthdays.json`, and never in the bot's public repository. A 29 February birthday is wished on 28 February in years without one.
- **Suggestions:** `!suggest TEXT` posts to the suggestions channel with 👍/👎 reactions, records a suggestion in the bot repo, and `clyde suggest list|show|decide` lets moderators set its status (`open`, `approved`, `denied`, `considered` or `implemented`).
- **Starboard:** when a message receives enough star reactions it is echoed into the starboard channel and updated or removed as stars change (and removed when the source message is deleted); channel, emoji and threshold are per-space settings and mappings persist across restarts. With OAuth, add the `starboard` module so starred messages the bot has not cached can be read.
- **Moderation:** `warn`, `kick`, `ban`, `unban`, `softban` and `tempban`, with case records and `mod warns`, `mod removewarn`, `mod clearwarns`. Member notes (`mod notes`, `mod addnote`, `mod removenote`), `!report` to an optional reports channel, `mod purge` (hide messages by author and/or links) and `mod lockdown`/`mod unlockdown`.
- **Automod:** word-list and message-rate spam checks. `automodAction` selects `log` (default), `hide`, `warn`, `kick` or `ban`.
- **Logging:** split channels for messages, members (role changes, member updates, kicks/bans/unbans), joins/leaves and server changes (channels and roles) with the single log channel as fallback; optional every-message logging, message edits/deletes, ignore lists for channels/members and ignored prefixes.
- **Utility commands and role management:** built-in `!ping`, `!help`, `!userinfo`/`!memberinfo`, `!roles`, `!spaceinfo`, `!testgreet` and `!role add|remove|list`, with `role.manage` permission checks and bulk role updates.
- **Custom commands and triggers:** `!name` replies and keyword triggers with variables (`{user.roles}`, `{channel.name}`, counts), `{random: ...}`, `{if: condition ? then : else}` conditionals and `{math: ...}`, optional Markdown-like rich output via Colibri facets (`--rich`), trigger match modes (`contains`, `exact`, `prefix`) and per-trigger channel or role restrictions.
- **Streamplace announcements:** livestream announcements via Jetstream in the space's announcement channel (`clyde jetstream`).

## Why Rust, and why "Clyde"?

The bot started as a TypeScript `colibri-bot` and was rewritten in Rust (issue #1). Rust suits a bot meant to run unattended:

- It builds to a single native binary: no Node runtime, `node_modules` or lockfile to carry on the server. Deploying is the binary plus an `.env` file.
- Compile-time ownership and data-race checks keep the long-lived event socket, its heartbeats and its reconnect loop predictable. `tokio` runs the socket, the scheduled reconciliation and the CLI without a single-threaded JS event loop.
- `serde` turns every Colibri lexicon record and socket frame into an explicit type, and `reqwest`/`tokio-tungstenite` with `rustls` give a modern TLS and WebSocket stack without the JavaScript dependency tree.
- It matches the author's other self-hosted tools, which are also written in Rust.

The name is a deliberate sibling to Carl-bot, the Discord bot this project aims to match for Colibri spaces: a short, friendly human name starting with C, and an easy command name to type (`clyde mod warn`, `clyde settings set …`). The package and binary were renamed from `colibri-bot` to `clyde` in #12; the `COLIBRI_BOT_*` environment variables and the avatar seed prefix were kept so existing `.env` files and profile avatars continue to work.

## Requirements

- Rust 1.80 or later.
- A bot account that a space admin has invited to the space.
- A bot role in the space that includes `role.manage` and sits above the role it grants.
- The role must already exist in the space; the bot does not create it.
- The list must be public, so it can be read without signing in.

## Setup

```sh
cp .env.example .env   # then fill it in; keep .env out of git
```

Configuration is read from environment variables; see `.env.example` for each one. Per-space settings are stored in the bot's repo and managed with the `clyde settings`, `rr`, `timedrole`, `command`, `trigger`, `repeater` and `feed` commands (see Running). In password mode the bot signs in fresh on each start and writes no session file. OAuth mode keeps a session file; see below.

Check the setup before the first run, and again whenever something stops working:

```sh
set -a; . ./.env; set +a
cargo run --release -- doctor
```

`doctor` changes nothing. It reports whether the bot can sign in, is a member of the space, holds `role.manage`, has valid stored settings whose roles exist below the bot's highest role and whose channels are text channels of the space, and can reach the events socket and Jetstream. It exits non-zero when a check fails.

## OAuth sign-in

Password sign-in is the default. OAuth is preferred where the PDS supports it:
granular scopes, no app password, and it never falls back to the password.
Moving over, with Docker adding `-v clyde-data:/data` to each command so the
key and session survive the container:

1. Set the `COLIBRI_BOT_OAUTH_*` variables and modules in `.env`, leaving
   `COLIBRI_BOT_AUTH` unset. Modules: `core` is always on; add `post`,
   `roles`, `greetings`, `moderation`, `lockdown`, `suggestions`, `avatar`,
   `starboard`
   for the features the space uses.
2. `clyde oauth-keygen`
3. `clyde oauth-metadata`, and host its output at
   `COLIBRI_BOT_OAUTH_CLIENT_ID` with `assets/callback.html` at
   `COLIBRI_BOT_OAUTH_REDIRECT_URI`, both https on the same host.
4. Stop the bot, set `COLIBRI_BOT_AUTH=oauth`, run `clyde authorize` and
   paste the redirect URL back.
5. `clyde doctor`, then start the bot.
6. Remove `COLIBRI_BOT_PASSWORD` and delete that app password on the PDS.

Changing modules means republishing the metadata and running `authorize`
again. `clyde logout` revokes the session and deletes its file. Going back
is setting `COLIBRI_BOT_AUTH=password`. Back the session file up like a
password, or not at all.

## Running

```sh
set -a; . ./.env; set +a

# Long-running processes
cargo run --release                    # run the bot until stopped
cargo run --release -- automod         # run automod enforcement (default log-only)
cargo run --release -- jetstream       # watch Jetstream and announce livestreams and Bluesky feed posts

# Settings
cargo run --release -- settings show
cargo run --release -- settings set ROLE LIST [flags]

# Custom commands and triggers
cargo run --release -- command list
cargo run --release -- command add NAME REPLY... [--rich]
cargo run --release -- command remove NAME
cargo run --release -- trigger list
cargo run --release -- trigger add PHRASE REPLY... [--mode contains|exact|prefix] [--channel CHANNEL]... [--role ROLE]... [--rich]
cargo run --release -- trigger remove PHRASE

# Reaction roles, timed and temporary roles
cargo run --release -- rr list
cargo run --release -- rr add MESSAGE_URI EMOJI ROLE [--mode normal|reversed|verify|unique|binding]
cargo run --release -- rr panel CHANNEL EMOJI ROLE [EMOJI ROLE ...] [--mode ...]
cargo run --release -- rr remove MESSAGE_RKEY_OR_URI EMOJI [ROLE]
cargo run --release -- timedrole list
cargo run --release -- timedrole add DELAY ROLE...
cargo run --release -- timedrole remove ROLE...
cargo run --release -- temprole add MEMBER DURATION ROLE...
cargo run --release -- temprole list
cargo run --release -- temprole cancel ID
cargo run --release -- role bulk add ROLE [--has ROLE] [--limit N] [--yes]
cargo run --release -- role bulk remove ROLE [--has ROLE] [--limit N] [--yes]

# Repeaters
cargo run --release -- repeater list
cargo run --release -- repeater add NAME CHANNEL INTERVAL TEXT... [--rich] [--disabled]
cargo run --release -- repeater edit NAME [--channel CHANNEL] [--interval INTERVAL] [--text TEXT...] [--rich|--plain] [--enable|--disable]
cargo run --release -- repeater enable NAME
cargo run --release -- repeater disable NAME
cargo run --release -- repeater remove NAME

# Feeds
cargo run --release -- feed list
cargo run --release -- feed add NAME CHANNEL SOURCE [--kind rss|bluesky] [--mention TEXT] [--role ROLE] [--disabled]
cargo run --release -- feed edit NAME [--channel CHANNEL] [--kind rss|bluesky] [--source SOURCE] [--mention TEXT|--clear-mention] [--role ROLE|--clear-role] [--enable|--disable]
cargo run --release -- feed enable NAME
cargo run --release -- feed disable NAME
cargo run --release -- feed remove NAME

# Levels
cargo run --release -- levels list
cargo run --release -- levels reward add LEVEL ROLE...
cargo run --release -- levels reward remove LEVEL
cargo run --release -- levels reset [MEMBER] --yes   # clears saved XP for one member or the whole space

# Suggestions
cargo run --release -- suggest list
cargo run --release -- suggest show ID
cargo run --release -- suggest decide ID STATUS [REASON...]

# Moderation
cargo run --release -- mod warn|kick|ban|unban|softban MEMBER [REASON...] [--hide-messages]
cargo run --release -- mod tempban MEMBER DURATION [REASON...] [--hide-messages]
cargo run --release -- mod warns [MEMBER]
cargo run --release -- mod removewarn RKEY
cargo run --release -- mod clearwarns MEMBER
cargo run --release -- mod notes [MEMBER]
cargo run --release -- mod addnote MEMBER NOTE...
cargo run --release -- mod removenote RKEY
cargo run --release -- mod purge CHANNEL [--author MEMBER] [--links] [--limit N]
cargo run --release -- mod lockdown CHANNEL
cargo run --release -- mod unlockdown CHANNEL

# Setup check
cargo run --release -- doctor            # reads only; exits non-zero when a check fails

# Avatar
cargo run --release -- avatar [FILE]   # writes FILE (default avatar.png); changes nothing
cargo run --release -- set-avatar      # set the profile picture to the Clyde logo
```

`clyde settings set ROLE LIST` requires `ROLE` and `LIST`; `LIST` can be a `bsky.app` list URL or an `at://` list URI. It accepts these flags:

```text
--announce CHANNEL                       channel for livestream announcements
--welcome CHANNEL                        channel for welcome messages
--welcome-message TEXT                   welcome template
--farewell CHANNEL                       channel for farewell messages
--farewell-message TEXT                  farewell template
--ban-message TEXT                       message posted to the farewell channel when a member is banned
--birthday-channel CHANNEL                channel where birthday messages are posted on the day (UTC)
--birthday-message TEXT                 birthday template; {mention} mentions the member
--log CHANNEL                            default channel for all logs
--log-message-channel CHANNEL            channel for message logs (falls back to --log)
--log-member-channel CHANNEL             channel for role/member/moderation logs (falls back to --log)
--log-join-channel CHANNEL               channel for join and leave logs (falls back to --log)
--log-server-channel CHANNEL             channel for channel and role server logs (falls back to --log)
--log-ignore-channel CHANNEL             channel whose events are not logged (repeatable)
--log-ignore-member MEMBER               member whose events are not logged (repeatable)
--log-ignore-prefix PREFIX               message prefix that is not logged (repeatable)
--log-messages true|false                also log every message to the message log channel
--join-role NAME                         role granted to every joiner (repeatable)
--sticky-roles true|false                restore roles on rejoin within 30 days
--sticky-blacklist NAME                  role never restored by sticky roles (repeatable)
--automod-action log|hide|warn|kick|ban  action on an automod hit (default log)
--automod-word WORD                      extra automod word (repeatable)
--warn-threshold N                       act on every Nth warning (0 turns it off)
--warn-action kick|ban|tempban           what to do at the threshold
--warn-tempban DURATION                  how long a threshold tempban lasts (with --warn-action tempban)
--warn-window DURATION                   count only warnings newer than this (0 counts them all)
--automod-caps true|false                turn the capitals rule on or off
--automod-links true|false               turn the links rule on or off
--automod-duplicates N                   flag more than N identical messages from one member in the spam window (0 turns it off)
--automod-mentions N                     flag a message that mentions more than N distinct members and roles (0 turns it off)
--spam-max N                             messages allowed in the spam window (1 to 100, default 5)
--spam-window-secs N                     length of the spam window in seconds (1 to 3600, default 10)
--automod-ignore-channel CHANNEL         channel automod skips (repeatable)
--automod-ignore-member MEMBER           member automod skips (repeatable)
--automod-ignore-role NAME               role whose holders automod skips (repeatable)
--automod-ignore-moderators true|false   skip members whose roles grant role.manage
--suggestions CHANNEL                    channel where !suggest posts suggestions
--suggestions-log CHANNEL                channel where suggestion decisions are logged
--suggestions-anonymous true|false       hide suggestion authors
--reports CHANNEL                        channel where !report posts reports
--starboard CHANNEL                      channel for echoed starred messages
--starboard-emoji EMOJI                  emoji that counts as a star (default ⭐)
--starboard-threshold N                  stars needed to echo a message (default 3, min 1)
--levels true|false                      enable message XP and !rank/!leaderboard
--levels-xp-min N                        minimum XP per message (default 15)
--levels-xp-max N                        maximum XP per message (default 25)
--levels-cooldown SECONDS                seconds between XP awards per member (default 60)
--levels-ignore-channel CHANNEL          no XP in this channel (repeatable)
--levels-ignore-role NAME                no XP for holders of this role (repeatable)
--levels-multiplier-channel CHANNEL=PERCENT   scale XP in a channel, 10 to 500 (100 is normal)
--levels-multiplier-role NAME=PERCENT    scale XP for holders of a role, 10 to 500
```

Each flag updates one setting; omitted flags keep their stored values. Repeatable flags (`--join-role`, `--sticky-blacklist`, `--automod-word`, `--automod-ignore-channel`, `--automod-ignore-member`, `--automod-ignore-role`, `--log-ignore-channel`, `--log-ignore-member` and `--log-ignore-prefix`) add entries and ignore duplicates, rather than replacing the list.

`command`, `trigger`, `rr` and `timedrole` need stored settings for the space first. Command names are lowercased and a leading `!` is optional. The bot reads stored settings and bindings when it starts, so restart it after changing commands, triggers, reaction roles, timed roles or any per-space setting.

`command add` and `trigger add` replace any existing entry with the same name or phrase. `trigger add` accepts `--mode contains|exact|prefix` (default `contains`), repeatable `--channel CHANNEL` (channel space-ref) and `--role ROLE` (role name or key) restrictions, and `--rich`; adding a trigger without flags resets it to `contains` in every channel for everyone. Matching is case-insensitive: `contains` anywhere in the message, `exact` against the trimmed whole message, and `prefix` at the start. A trigger with channels only fires in those channels; a trigger with roles only fires for members holding at least one listed role.

Custom command and trigger replies support these variables: `{user}` / `{mention}` / `{did}` / `{user.did}`, `{user.roles}`, `{user.role_count}`, `{space}` / `{server}`, `{channel}`, `{channel.id}`, `{channel.name}`, `{member_count}`, `{role_count}` and `{channel_count}`. They also support `{random: a ~ b}` (or comma-separated choices), `{if: condition ? then : else}` (else is optional; conditions accept `==`, `!=`, `>`, `<`, `>=`, `<=`, `&&`, `||`, `!`, parentheses and truthy values) and `{math: expression}` (integer `+ - * / %`, parentheses and variables). Branches, choices and math are expanded recursively; unknown or malformed tokens are posted unchanged. Welcome, farewell, ban and birthday templates use the same engine with their own variable set. In all of these, custom replies included, `{user}` and `{mention}` are the member's handle (in birthday messages `{mention}` has a leading `@`), or "a member" when it cannot be looked up, and `{did}` is their DID.

With `--rich`, the rendered reply is parsed as simple Markdown-like markup and posted with Colibri rich-text facets: `# `, `## `, `### ` headings, `> ` quotes, `- ` / `* ` bullet lists, `1. ` ordered items, triple-backtick fenced code blocks, plus `**bold**`, `*italic*`, `` `code` ``, `~~strikethrough~~`, `||spoiler||` and `[label](https://...)` links. Markup markers are removed from the posted text; unrecognised or unclosed markers stay literal. Multi-line replies can be stored by passing a quoted argument containing newlines. Without `--rich`, replies are posted as plain text.

`mod warns` lists warnings for the space, or for one member when given a `MEMBER`. `--hide-messages` hides the member's messages when used with `ban` or `tempban`. `mod`, `temprole add`, `levels reset`, the `--*-ignore-member` flags and the member chat commands take a `MEMBER` as a handle (with or without `@`) or a DID; records store the DID. `mod` actions take the target first, followed by an optional reason; `tempban` takes a duration (`30s`, `2h30m`, `7d`, `1w`) before the reason.

Logging channels are split by category: messages (creates when `--log-messages true`, plus edits and deletes), members (role changes, member updates and kick/ban/unban events), joins/leaves, and server changes (channel and role create/update/delete events). Any category without its own channel falls back to `--log`. Ignore lists suppress matching events: `--log-ignore-channel` drops events from that channel, `--log-ignore-member` drops events about that DID, and `--log-ignore-prefix` drops message logs whose text starts with the prefix. Message logs are never echoed into their own source channel. Log lines are posted as `📝 ...` and honour `COLIBRI_BOT_DRY_RUN`.

Warning thresholds: with `--warn-threshold N` and `--warn-action kick|ban|tempban` (plus `--warn-tempban DURATION` for `tempban`), every Nth warning a member has inside the optional `--warn-window` (manual `mod warn` or the automod `warn` action) is followed by that action and its own case. It acts on the 3rd, 6th, 9th warning and so on, not on every warning after the 3rd, so a member who is kicked, rejoins and is warned once more is not punished again for the same warnings. Removing or clearing warnings lowers the count. Dry runs log what would happen.

`mod notes [MEMBER]` lists member notes for the space (optionally filtered to one member); `mod addnote MEMBER NOTE...` saves a note and `mod removenote RKEY` deletes one by record key. `!report [MESSAGE_URI] REASON...` posts a report to the channel set with `--reports`. `mod purge CHANNEL` hides the channel's newest matching messages (`--author MEMBER`, `--links`, `--limit 1..100`, default 50) using Colibri's `hidden` label. `mod lockdown CHANNEL` and `mod unlockdown CHANNEL` deny or restore `message.send` for the default role on that channel. Requires a bot role with moderation/label and channel management permissions.

Durations are used by `tempban`, `timedrole add`, `temprole add` and `repeater add`, with `s`, `m`, `h`, `d` and `w` units alone or combined (`30s`, `2h30m`, `7d`). Pending scheduled tasks (delayed join roles, temporary-role removals and tempban unbans) live in `.clyde-schedule.json` (override with `COLIBRI_BOT_SCHEDULE_FILE`) and are processed by `clyde run` every 15 seconds and on start-up. `!suggest` requires `suggestionsChannel` to be set and stores suggestions in the bot repo; `clyde suggest decide` updates them. Starboard mappings live in `.clyde-starboard.json` (override with `COLIBRI_BOT_STARBOARD_FILE`); the starboard is active when `starboardChannel` is set. After the channel changes, an earlier echo moves (or is removed) the next time its message's stars change, unless that message is itself in the new starboard channel.

Repeaters are stored in the space's settings (`repeaters`); `repeater add` replaces any existing repeater with the same name. Each repeater posts `TEXT` to `CHANNEL` every `INTERVAL` (`30s`, `15m`, `1d`, …). A new repeater first posts one full interval after clyde loads it, and `--disabled` creates it paused. `repeater edit` changes any combination of channel, interval, text, rich output (`--rich`/`--plain`) and enabled state (`--enable`/`--disable`); `repeater enable NAME` and `repeater disable NAME` toggle it directly. `repeater list` marks paused repeaters `[disabled]` and rich ones `[rich]`. Disabled repeaters never post; while paused, due occurrences are skipped and its next run moves to a future slot so re-enabling does not post a backlog. Next-run state lives in `.clyde-repeaters.json` (override with `COLIBRI_BOT_REPEATERS_FILE`); `clyde run` checks due repeaters every 5 seconds and on start-up. If the bot was offline through several intervals, it posts once and resumes a future slot on the original cadence, so a restart does not duplicate an occurrence or burst a backlog. Repeater templates support `{space}` / `{server}`, `{channel}`, `{channel.id}` and `{channel.name}`, plus the `{random: ...}`, `{if: ...}` and `{math: ...}` syntax. With rich output enabled, the rendered text is parsed as the same Markdown-like markup as rich custom commands and posted with Colibri facets. `COLIBRI_BOT_DRY_RUN` logs due repeaters without posting and without writing the state file.

Feeds are stored in the space's settings (`feeds`); `feed add` replaces any existing feed with the same name, and `feed list` shows each feed's kind, channel, source and optional mention/role, marking paused feeds `[disabled]`. `SOURCE` is an `http(s)` URL for `rss` (RSS or Atom) or an account handle or DID for `bluesky`; `--kind` defaults to `rss` for URLs and `bluesky` otherwise. Optional `--mention TEXT` and `--role NAME` are prefixed to each announcement (`--role` as `@NAME`). `--disabled` creates a paused subscription. `feed edit` changes any combination of channel, kind, source, mention, role (`--clear-mention`/`--clear-role` remove one) and enabled state (`--enable`/`--disable`); `feed enable NAME` and `feed disable NAME` toggle it directly. Disabled feeds never post: RSS subscriptions are not polled and Bluesky accounts are not watched, while their dedupe state is kept. Unseen RSS items that arrived while a feed was disabled can be posted when it is re-enabled. `clyde run` polls RSS/Atom subscriptions on start-up and every 5 minutes: the first fetch records existing items as seen without posting, and later new items are posted oldest-first with their title, link and cleaned summary (truncated to 280 characters). `clyde jetstream` also listens for new Bluesky posts by subscribed accounts (skipping replies and empty posts) and posts them with a `bsky.app` link. Seen item IDs persist in `.clyde-feeds.json` (override with `COLIBRI_BOT_FEEDS_FILE`), capped at the newest 500 per feed, so restarts and reconnects do not duplicate posts; the Bluesky post listener keeps its cursor in `.clyde-jetstream-posts-cursor` (override with `COLIBRI_BOT_POSTS_CURSOR_FILE`). `COLIBRI_BOT_DRY_RUN` logs intended feed posts without posting and does not write the feed state file. Restart `clyde run` or `clyde jetstream` after changing feed subscriptions.

Levels are opt-in with `--levels true`. When enabled, `clyde run` awards each non-bot message 15..25 XP by default (configurable with `--levels-xp-min` and `--levels-xp-max`) with a 60-second per-member cooldown (`--levels-cooldown`). Level `n` needs `100 × n²` cumulative XP (level 1 at 100 XP, level 2 at 400, and so on). `levels reward add LEVEL ROLE...` stores a role reward, checking that the role exists in the space, and `levels reward remove LEVEL` deletes it; `levels list` shows enablement, rates and rewards. When a member levels up through a configured reward level, any missing reward role is granted in one role write while keeping their other roles; `COLIBRI_BOT_DRY_RUN` logs the intended grant without sending it and keeps XP state in memory only. XP and cooldown timestamps persist in `.clyde-levels.json` (override `COLIBRI_BOT_LEVELS_FILE`), bounded to the 10,000 most recently active member entries (the least recently active are dropped first). The `!rank [MEMBER]` and `!leaderboard` (aliases `!lb`, `!levels`) chat commands show progress and the top 10, and answer that levels are disabled when the setting is off. Restart the bot after changing levels settings or rewards.

XP controls: an ignored channel or role earns nothing. A multiplier scales the XP rolled for a message (a whole-number percent, because records have no floats: 150 is one and a half times). Every multiplier that applies is multiplied together and the result is kept between 10% and 500%; a scaled grant is never below 1 XP. Setting the same channel or role again replaces its multiplier. `levels reset` deletes saved XP only; it needs `--yes`, and with a `MEMBER` (handle or DID) it clears that one member. Restart Clyde after changing settings.

`rr --mode` takes `normal`, `reversed`, `verify`, `unique` or `binding`. `suggest decide` takes `open`, `approved`, `denied`, `considered` or `implemented` as `STATUS`; `suggest show` and `suggest decide` take a suggestion record key as `ID`.

The bot logs what it does and runs until stopped. The long-running commands (`run`, `automod` and `jetstream`) stop on `SIGINT` (Ctrl-C).

### Docker and release binaries

The `Dockerfile` builds a slim image that runs as a non-root user, with the working directory `/data` as a volume, so the state files (`.clyde-*.json` and the Jetstream cursors) survive a restart. The image holds no `.env` or credentials; pass them at run time:

```sh
docker build --build-arg CLYDE_COMMIT=$(git rev-parse --short=12 HEAD) -t clyde .
docker run -d --name clyde --restart unless-stopped --env-file .env -v clyde-data:/data clyde
docker run --rm --env-file .env -v clyde-data:/data clyde settings show
docker run --rm --env-file .env -v clyde-data:/data clyde doctor
```

The entry point is `clyde`, so the arguments are the same subcommands as above (`automod`, `jetstream`, `settings`, and so on). `CLYDE_COMMIT` is what `!source` reports; leave it out and `!source` shows only the version.

Pushing a tag such as `v0.2.0` runs the release workflow, which builds Linux (x86_64 and aarch64) and macOS (Apple silicon and Intel) binaries and attaches them, with SHA-256 checksums, to a GitHub Release. Each archive holds the binary, the licence, this README and `.env.example`.

## Not portable from Discord

Some Carl-bot features have no Colibri equivalent, so clyde does not offer them:

- **Join DMs:** Colibri has no endpoint for direct messages from the bot. Greetings are posted in the welcome channel instead.
- **Timeouts and mutes:** Colibri has no timeout endpoint. Use `clyde mod tempban` or a temporary role instead.
- **Embeds:** Colibri has no embeds. Rich text (facets) is the closest analogue.
- **Voice, games and fun modules:** Discord-specific, not planned.

See `docs/carl-parity.md` for the full comparison.

## Chat commands

Both `clyde run` and `clyde automod` answer chat commands through the same dispatcher, so built-ins and custom commands work whichever listener is running:

- `!ping` — replies `Pong!`.
- `!help` — lists built-in commands and the space's custom commands.
- `!userinfo [MEMBER]` (also `!memberinfo`) — shows a member's roles; defaults to the author.
- `!roles` — lists the space's roles by hierarchy.
- `!spaceinfo` — shows member, role and text-channel counts.
- `!testgreet [MEMBER]` — previews the welcome message in the current channel.
- `!role add|remove MEMBER ROLE...` — adds or removes one or more roles (quoted or comma-separated names supported) in one `setMemberRoles` write.
- `!role list [MEMBER]` — lists the space's roles, or one member's roles.
- `!rank [MEMBER]` (alias `!level`) — shows a member's level, XP, rank and progress to the next level; defaults to the author.
- `!leaderboard` (aliases `!lb`, `!levels`) — shows the top 10 members by XP.
- `!source` (aliases `!license`, `!licence`) — replies with the licence and a link to the source of the running version, as the AGPL asks of a network service.

Role changes require the caller to hold `role.manage` (or `community.admin` or the protected owner role), outrank the target member, and outrank each changed role. Default roles cannot be removed and protected roles cannot be changed. `COLIBRI_BOT_DRY_RUN` logs role-command writes without sending them.

## How it works

- `setMemberRoles` replaces a member's whole role set, so the bot reads each member's current roles and writes them back with the granted role added. Existing roles are kept.
- If a member already holds the role, nothing is written.
- A failure on one member is logged, and the run carries on.

## Avatar

`set-avatar` sets the bot's profile picture to the Clyde logo, a river winding to the sea. The picture is checked in as `assets/avatar.png` (400 x 400) and compiled into the binary, so it needs no network access beyond signing in. Re-render it from the site's logo with `rsvg-convert -w 400 -h 400 site/public/assets/logo.svg -o assets/avatar.png`.

```sh
cargo run --release -- set-avatar
```

It keeps the rest of the profile record as it is. With `COLIBRI_BOT_DRY_RUN=true` it signs in and uploads nothing.

The bot can also render a deterministic avatar from its account details (the DID and the lower-cased handle). This writes a PNG and changes nothing on the account:

```sh
COLIBRI_BOT_HANDLE=bot.example.test cargo run --release -- avatar avatar.png
```

## Testing

```sh
cargo test
```

The tests cover list URL parsing, role lookup, grant and sticky-role decisions, greetings and reply templates (conditionals, math, random choices and unknown-token preservation), trigger modes and channel/role restrictions, Markdown-to-facet rich text and byte offsets, built-in utility command parsing/formatting and role-management permission helpers, automod and case records, event parsing, logging channel routing and formatting, reaction-role, duration/schedule, repeater next-run and restart state, level curve/XP rolls/cooldowns/bounded storage and rank/leaderboard formatting, RSS/Atom feed parsing, announcement formatting and feed dedupe state, suggestion, note, report, purge, lockdown and starboard decision logic, and the avatar encoder. They do not contact Colibri or Bluesky.

Live joins and role writes need a Colibri AppView. Test them against a sandbox you control, not against a space that matters. Atmosphere in a Box provides a PDS and PLC directory, but not a Colibri AppView.

## Licence

GNU Affero General Public License, version 3 (AGPL-3.0-only). See [LICENSE](LICENSE). If you run a modified Clyde as a service, the AGPL asks you to offer its users the modified source.
