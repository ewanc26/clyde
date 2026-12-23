# Carl-bot feature parity

Research notes from Carl-bot's documentation (docs.carl.gg, 2026-12-19) and
Colibri's developer documentation (colibri.social/docs), mapping Carl-bot's
modules onto what a Colibri space bot can do.

## Carl-bot modules

| Carl module | What it covers | Clyde status |
| --- | --- | --- |
| Greetings | Welcome, leave, ban messages, join DMs, birthdays, variables | Welcome/farewell templates with variables and leave events added. Birthdays added: members set their own day and month with `!birthday set MM-DD` (stored locally, no year), and a per-space `birthdayChannel` and `birthdayMessage` post on the day (UTC). Ban messages and join DMs are not implemented (Colibri has no DM endpoint; leave events cover kicks/bans). |
| Roles | Autoroles, sticky roles, delayed/timed roles, reaction roles, temproles, bulk role management | List-driven role sync, per-space `joinRoles`, sticky roles (30-day rejoin window, blacklist), reaction roles (normal/reversed/verify/unique/binding, with panels), delayed join roles and temproles implemented. |
| Moderation | Warn/kick/ban/unban/softban, tempban, mute/timeout, warns management, notes, reports, purge, lockdown | Warn/kick/ban/unban/softban/tempban with case records, `mod warns`, `mod removewarn`, `mod clearwarns`, member notes (`mod notes|addnote|removenote`), `!report` to a reports channel, `mod purge` and `mod lockdown|unlockdown` implemented. Tempban lifts automatically from the persisted schedule while clyde is running; Colibri has no timeout/mute equivalent. |
| Automod | Word filter, spam/slowmode, linkspam, attachments, caps, mentions, punishments (delete/warn/mute/kick/ban/defer) | Word list (env + per-space) and message-rate spam with configurable action: `log` (default), `hide`, `warn`, `kick`, `ban`. `hide` uses Colibri's message moderation label. More rules and thresholds are planned. |
| Logging | Message edits/deletes, joins/leaves, roles, bans, channels, roles, voices, split channels, ignore lists | Join/leave, member updates, role changes, kick/ban/unban, channel and role events, and message edits/deletes logged with category channels (messages, members, joins/leaves, server) falling back to one log channel, plus channel/member ignore lists and ignored prefixes. |
| Custom commands / Tags & Triggers | `!name` replies, TagScript, keyword triggers, embeds | `!name` replies and keyword triggers with variables (`{user.roles}`, `{channel.name}`, counts), `{random: ...}`, `{if: condition ? then : else}` conditionals and `{math: ...}`, optional Markdown-like rich output via Colibri facets (`--rich`), trigger modes (`contains`, `exact`, `prefix`) and per-trigger channel/role restrictions, plus built-in `!help`. |
| Feeds / Notifications | RSS, YouTube, Twitch, announcements, repeaters | Streamplace livestream announcements via Jetstream and `announceChannel`; per-space repeaters (`clyde repeater list|add|edit|enable|disable|remove`) with interval scheduling, template variables, rich output and persisted next-run state; and per-space RSS/Atom and Bluesky account feed subscriptions (`clyde feed list|add|remove`) with optional mention/role, persisted dedupe state and dry-run support. |
| Suggestions | Suggest, vote, approve/deny/consider/implemented, anonymous | Implemented: `!suggest`, 👍/👎 reactions, suggestion records, and `clyde suggest list|show|decide` for manual decisions (`open`, `approved`, `denied`, `considered`, `implemented`). Optional anonymous posting and decision log channel. Reactions are not tallied automatically. |
| Starboard | Star reactions pin/echo messages into a channel | Implemented: per-space channel, emoji (default ⭐) and threshold (default 3); tracks reaction add/remove events, posts/updates/removes the starboard message, ignores the starboard channel itself, and stores mappings persistently. Source-message deletion removes the entry. |
| Levels | XP, leaderboard, rank rewards | Implemented: opt-in per-message XP with configurable range and per-member cooldown, quadratic level curve (`100 × level²`), role rewards at configured levels, `!rank [MEMBER]` and `!leaderboard`/`!lb` commands, persisted bounded state (`.clyde-levels.json`), and dry-run handling for role writes. |
| Utilities / Misc / Embeds / Fun / Games | Info commands, role management, tags, embeds, etc. | Built-in `!ping`, `!help`, `!userinfo`/`!memberinfo`, `!roles`, `!spaceinfo`, `!testgreet` and `!role add|remove|list` implemented with `role.manage` permission checks and a dispatcher shared by `clyde run` and `clyde automod`. |

## First parity batch (greetings, sticky roles, automod actions, triggers)

- Custom welcome and farewell templates, rendered with `{user}`, `{mention}`,
  `{did}`, `{space}`, `{server}` and `{random: a ~ b ~ c}`.
- Farewell channel and farewell messages on member leave events.
- Sticky roles: roles held on leave are remembered for 30 days (JSON file,
  blacklist by role name) and restored on rejoin, merged with join/list roles.
- Automod action setting (`log`, `hide`, `warn`, `kick`, `ban`) and per-space
  automod words; enforcement writes cases and logs where applicable, and honours
  dry run.
- Warning thresholds: `warnThreshold`, `warnAction` (`kick`, `ban` or `tempban`),
  `warnTempbanSecs` and `warnWindowSecs`. After a warning is recorded (manual or
  automod), every Nth warning in the window triggers the action and its own
  case; a tempban also schedules the unban. Counting is pure (`src/warns.rs`).
- Automod exemptions: `automodIgnoreChannels`, `automodIgnoreMembers`,
  `automodIgnoreRoles` (role names) and `automodIgnoreModerators` (holders of a
  role with `role.manage`). An exempt message trips no rule and is not counted
  by the spam rule, but chat commands still work. Role lookups are cached for a
  minute.
- Keyword triggers (`clyde trigger list|add|remove`) and variable substitution
  in custom command/trigger replies, plus a built-in `!help`.
- Moderation: `softban`, `warns [MEMBER]`, `removewarn RKEY`, `clearwarns MEMBER`.
- Logging: leave events, message edit/delete logging with text from a bounded
  in-memory cache.
- Lexicon and validation updates for all new settings and the `softban` case
  action.

## Second parity batch (issues #45, #46, #48)

- Reaction roles: bindings live in `reactionRoles` (`channel`, panel message
  record key, `emoji`, `role`, `mode`). Reaction events read the member's full
  role set and write it back with the role change, so other roles are kept.
  The five modes are:
  - `normal`: adding the reaction grants the role; removing it takes the role
    away.
  - `reversed`: adding the reaction removes the role; removing it grants it.
  - `verify`: adding grants the role; removing it leaves the role in place.
  - `unique`: adding removes every other role bound to the same panel before
    granting; removing takes the matching role away.
  - `binding`: the first reaction on the panel sets the member's panel role;
    later reactions are ignored, and removing a reaction does nothing.

  Managed with `clyde rr list`, `rr add MESSAGE_URI EMOJI ROLE [--mode ...]`,
  `rr panel CHANNEL EMOJI ROLE [EMOJI ROLE ...] [--mode ...]` (posts a panel
  message and adds the reactions) and `rr remove MESSAGE_RKEY_OR_URI EMOJI
  [ROLE]`. `rr` needs stored settings and the bot reads bindings at startup.
- Timed roles and temporary moderation: durations are combinations of `s`,
  `m`, `h`, `d` and `w` units (`30s`, `2h30m`, `7d`). Pending tasks are kept in
  `.clyde-schedule.json` (override with `COLIBRI_BOT_SCHEDULE_FILE`) and are
  processed by `clyde run` on start-up and every 15 seconds while it runs.
  - Delayed join roles: `timedRoles` (managed with `clyde timedrole
    list|add DELAY ROLE...|remove ROLE...`) schedule the role for a new member
    after the delay, unless they already have it.
  - Bulk roles: `clyde role bulk add|remove ROLE [--has ROLE] [--limit N] [--yes]`
    plans the change for every member (or those holding `--has`), prints it, and
    applies it only with `--yes`. Each member goes through the same role-position
    checks as `!role`; a failure on one member is logged and the run continues.
  - Reminders (`!remind`, `!reminders`, `!remind cancel`): due reminders are
    posted in the channel where they were set and mention the member. Caps: 30
    days, 10 pending per member, 300 characters. Reminder text is stored only in
    the schedule file, never in the public repo.
  - Polls (`!poll`): numbered reactions, votes are public reactions. With a
    duration, the result is posted when it ends, excluding the bot's own starting
    reactions. Ties are listed together.
  - Temporary roles: `clyde temprole add MEMBER DURATION ROLE...` grants the role
    immediately and schedules its removal. `temprole list` shows pending role
    tasks in the space (delayed join roles and temporary-role removals);
    `temprole cancel ID` removes a pending task in the space by ID, leaving
    any role already granted in place.
  - Tempban: `clyde mod tempban MEMBER DURATION [REASON...] [--hide-messages]`
    bans the member, records a `tempban` case and schedules an unban.
  - Pending role tasks for a member are cancelled when they leave; unban tasks
    stay queued. Dry runs log the intended action without writing the schedule.
- Suggestions: settings `suggestionsChannel`, `suggestionsLogChannel` and
  `suggestionsAnonymous` (CLI flags `--suggestions`, `--suggestions-log` and
  `--suggestions-anonymous`). With `suggestionsChannel` set, `!suggest TEXT`
  (1 to 1000 characters) posts the idea with 👍/👎 reactions and stores a
  `uk.ewancroft.clyde.suggestion` record in the bot's repo with status `open`.
  Anonymous posting hides the author in the posted message, but the record
  keeps the author DID. Votes are tallied on demand by `suggest list` and `suggest show`, leaving out the bot's own starting reaction. Votes do not change the status automatically;
  `clyde suggest list` shows suggestions for the configured space, `suggest
  show ID` prints one record and `suggest decide ID STATUS [REASON...]` sets
  the status (`open`, `approved`, `denied`, `considered` or `implemented`).
  Decisions are posted to `suggestionsLogChannel` when it is set.
- Lexicons updated (`spaceSettings.json` new fields, `case.json` `tempban`,
  new `suggestion.json`) and tests added for reaction-role planning, duration
  parsing, schedule persistence, suggestion parsing/validation and the new
  records.

## Starboard (issue #47)

- Per-space settings: `starboardChannel` (enables the starboard),
  `starboardEmoji` (default `⭐`) and `starboardThreshold` (default `3`), set
  with `clyde settings set ... --starboard CHANNEL --starboard-emoji EMOJI
  --starboard-threshold N`.
- Reaction add/remove events refresh the star count from Colibri's aggregated
  `listReactions` endpoint and post, update or delete clyde's echo in the
  starboard channel. Messages already in the starboard channel are ignored.
- Mappings from source message to starboard message and count are persisted in
  `.clyde-starboard.json` (override with `COLIBRI_BOT_STARBOARD_FILE`) so
  restarts update the same starboard message. Deleting a source message removes
  its entry.
- All writes honour `COLIBRI_BOT_DRY_RUN`; threshold and update decisions are
  unit-tested without network access.

## Moderation notes, reports, purge and lockdown (issue #49)

- Member notes are stored as `uk.ewancroft.clyde.note` records in the bot's
  repo, scoped to a space and member DID (1 to 1000 characters) with the
  moderator DID and timestamp. `clyde mod notes [MEMBER]` lists notes in the
  space (optionally for one member), `mod addnote MEMBER NOTE...` adds one and
  `mod removenote RKEY` deletes one.
- Reports use the optional `reportsChannel` setting (CLI `--reports CHANNEL`).
  When set, `!report [MESSAGE_URI] REASON...` posts the reporter, optional
  reported message URI and reason (1 to 1000 characters) to that channel.
  There is no automatic action on a report.
- `clyde mod purge CHANNEL [--author MEMBER] [--links] [--limit N]` reads the
  channel's newest messages (limit 1 to 100, default 50), filters by author
  and/or link presence, and hides matching messages with the AppView's
  `hidden` label (`community.applyLabel`).
- `clyde mod lockdown CHANNEL` / `clyde mod unlockdown CHANNEL` add or remove
  a `message.send` deny override for the space's default role on that
  channel's `permissionOverrides`; other overrides are preserved. Existing
  lockdowns are recognised so repeating the command is a no-op.
- Automod `hide` now uses `community.applyLabel` with `val: "hidden"` on the
  message's channel space-ref, because `community.blockMessage` is not present
  on current Colibri AppViews. All writes honour `COLIBRI_BOT_DRY_RUN`.

## Richer logging (issue #54)

- Split log channels: `logMessageChannel`, `logMemberChannel`, `logJoinChannel`
  and `logServerChannel` (CLI `--log-message-channel`, `--log-member-channel`,
  `--log-join-channel`, `--log-server-channel`). Any category without its own
  channel falls back to `logChannel` (`--log`).
- Event routing: message creates (when `logMessages` is on), edits and deletes
  go to messages; member updates, role changes on members and AppView moderation
  events (kick, ban, unban) go to members; joins and leaves go to join/leave;
  channel create/update/delete and role create/update/delete events go to
  server. Role changes show readable role names when known.
- Ignore filters: `logIgnoreChannels` (`--log-ignore-channel`),
  `logIgnoreMembers` (`--log-ignore-member`) and `logIgnorePrefixes`
  (`--log-ignore-prefix`, repeatable) suppress matching logs. Prefixes are
  matched against trimmed message text; edits whose old or new text starts with
  an ignored prefix are skipped. Message logs are not echoed into the channel
  the message came from.
- Event parsing now covers `memberEvent` updates, `moderationEvent`,
  `channelEvent`, `roleEvent`, and the AppView's real delete frame (`subject` /
  `subjectUri`). Non-cached deletes are still logged with the author from the
  frame.
- All writes honour `COLIBRI_BOT_DRY_RUN`; unit tests cover frame parsing,
  channel routing/fallback, ignore filtering, formatting and dry-run logging.

## Utility commands and built-in help (issue #55)

- Built-in chat commands: `!ping`, `!help`, `!userinfo [MEMBER]` (alias
  `!memberinfo`), `!roles`, `!spaceinfo`, `!testgreet [MEMBER]` and `!role
  list [MEMBER]`. Member lookups show readable role names; `!help` lists both
  built-ins and the space's custom commands; `!testgreet` renders the welcome
  template without posting to the welcome channel.
- Role management: `!role add MEMBER ROLE...` and `!role remove MEMBER ROLE...`
  accept multiple roles (whitespace or comma separated, quoted names allowed)
  and apply them in one `community.setMemberRoles` write. Callers must hold
  `role.manage` (or `community.admin` or the protected owner role), outrank the
  target member and each role they change; default roles cannot be removed and
  protected roles cannot be changed. Replies summarise `+Added, -Removed` names.
- One command dispatcher is shared by `clyde run` and `clyde automod`, handling
  custom `!name` replies, built-in utility commands and keyword triggers; the
  automod listener answers commands for messages that do not trip automod.
- `COLIBRI_BOT_DRY_RUN` is honoured for command replies and role writes; unit
  tests cover command parsing, formatting, role resolution, permission
  helpers and role-change planning.

## Richer custom commands and triggers (issue #53)

- Template engine: `{if: condition ? then : else}` conditionals (else
  optional) support `==`, `!=`, `>`, `<`, `>=`, `<=`, `&&`, `||`, `!`,
  parentheses and truthiness checks; `{math: expression}` evaluates integer
  `+ - * / %` with parentheses and variables; `{random: a ~ b}` choices
  recursively expand tokens. Unknown or malformed tokens are left unchanged.
- Richer variables for custom command and trigger replies: `{user.roles}`
  (readable role names), `{user.role_count}`, `{user.did}`, `{channel}`,
  `{channel.id}`, `{channel.name}`, `{member_count}`, `{role_count}` and
  `{channel_count}`. Member, role and channel data is fetched only when a
  template uses the corresponding variable.
- Optional rich output: `command add ... --rich` and `trigger add ... --rich`
  store `rich: true`; the rendered reply is parsed as simple Markdown-like
  markup (`#`/`##`/`###` headings, `>` quotes, `-`/`*` and `1.` lists,
  fenced code blocks, `**bold**`, `*italic*`, `` `code` ``,
  `~~strikethrough~~`, `||spoiler||` and `[label](https://...)` links) and
  posted with `social.colibri.beta.richtext.facet` facets and byte-offset
  indices. Markers are stripped from the posted text; plain replies are
  unchanged.
- Trigger extensions: optional `mode` (`contains` default, `exact` or
  `prefix`), `channels` (space-ref restrictions) and `roles` (member must hold
  at least one listed role name or key), managed with `clyde trigger add
  PHRASE REPLY... --mode ... --channel ... --role ... [--rich]` and shown by
  `trigger list`.
- Lexicon and validation updated for `command.rich`, `trigger.mode`,
  `trigger.channels`, `trigger.roles` and `trigger.rich`; old stored commands
  and triggers deserialize with the previous behaviour. Unit tests cover
  conditionals, math, recursive random choices, trigger modes and
  restrictions, rich-text markup and byte offsets.

## Repeating announcements and scheduled messages (issue #51)

- Repeaters are stored in the space settings as `repeaters` entries with a
  unique lowercase `name`, a `channel` space-ref, a message template `text`,
  `intervalSeconds`, optional `rich` (default false) and `enabled` (default
  true) flags. `clyde repeater list` lists them (marking `[disabled]` and
  `[rich]`), `repeater add NAME CHANNEL INTERVAL TEXT... [--rich]
  [--disabled]` adds or replaces one (durations such as `30m`, `2h` or `1d`),
  `repeater edit NAME [--channel CHANNEL] [--interval INTERVAL] [--text
  TEXT...] [--rich|--plain] [--enable|--disable]` changes it in place,
  `repeater enable|disable NAME` toggles it, and `repeater remove NAME`
  deletes it.
- `clyde run` checks due repeaters on start-up and every 5 seconds. A new
  repeater first posts one full interval after it is loaded. The rendered
  text supports `{space}` / `{server}`, `{channel}`, `{channel.id}` and
  `{channel.name}`, plus the template engine's `{random: ...}`, `{if: ...}`
  and `{math: ...}` expressions. With `--rich` (or `edit --rich`), the
  rendered message is parsed as Markdown-like markup into Colibri facets just
  like rich custom commands. Disabled repeaters are skipped; due occurrences
  are advanced to the next future slot without posting, so re-enabling does
  not publish a backlog.
- Next-run state is persisted in `.clyde-repeaters.json` (override with
  `COLIBRI_BOT_REPEATERS_FILE`). The next due time is saved after each
  successful post, so restarts keep the cadence and do not post the same
  occurrence again. If several intervals were missed, clyde posts once and
  resumes on a future slot of the original cadence rather than bursting a
  backlog. Removed repeaters are dropped from the state file on start-up and
  interval changes restart that repeater's countdown.
- Dry runs (`COLIBRI_BOT_DRY_RUN`) log due repeaters without posting and
  without writing the state file; failed posts leave the repeater due for the
  next tick. Unit tests cover template rendering, next-run advancement, state
  persistence across restarts, cadence alignment after missed slots, removed
  repeaters and dry-run state handling.

## Levels, XP and leaderboard (issue #50)

- Levels are opt-in with settings `levelsEnabled` (`--levels true|false`),
  `levelsXpMin` (`--levels-xp-min`, default 15), `levelsXpMax`
  (`--levels-xp-max`, default 25), `levelsCooldownSeconds`
  (`--levels-cooldown`, default 60) and `levelsRewards`. `clyde levels list`
  shows the current configuration, `levels reward add LEVEL ROLE...` stores a
  role reward (validating that the role exists in the space) and `levels
  reward remove LEVEL` deletes one.
- XP controls (issue #89): `levelsIgnoreChannels` and `levelsIgnoreRoles` earn
  no XP; `levelsMultipliers` scales XP for a channel or a role with a whole
  percent from 10 to 500 (records have no floats, so 150 means 1.5x). Matching
  multipliers multiply and the total is clamped to 10..500; a scaled grant is
  at least 1 XP. `clyde levels reset [MEMBER] --yes` clears saved XP for a member
  or the space.
- `clyde run` awards XP for each non-bot text message when enabled. Messages
  in a channel are eligible, and each member has an independent cooldown so
  rapid messages do not farm XP. The XP gained per eligible message is chosen
  deterministically from the configured range using a seed of space, member
  and timestamp.
- The level curve is quadratic: level `n` needs `100 × n²` cumulative XP
  (level 1 at 100 XP, level 2 at 400, level 3 at 900). When a member levels up
  through configured reward levels, clyde grants any missing reward roles in a
  single `community.setMemberRoles` write, preserving existing roles. Role
  grants respect `COLIBRI_BOT_DRY_RUN` (logged as would-grant, never sent).
- Chat commands `!rank [MEMBER]` (alias `!level`) and `!leaderboard` (aliases
  `!lb`, `!levels`) show a member's level, XP, rank and next-level progress and
  the top 10 members. Both answer that levels are disabled when the space has
  not enabled them. They work through the shared dispatcher in both `clyde
  run` and `clyde automod`.
- XP, cooldown timestamps and leaderboard ordering persist in
  `.clyde-levels.json` (override `COLIBRI_BOT_LEVELS_FILE`). Storage is bounded
  to the 10,000 most recently active member entries across spaces; the least
  recently active entries are dropped first. Dry runs update XP in memory only
  and do not write the state file. Unit tests cover the level curve, XP roll
  range/determinism, cooldown gating, level transitions, bounded storage,
  persistence, dry-run behaviour and rank/leaderboard formatting.

## External feeds and notifications (issue #52)

- Per-space feed subscriptions live in the settings `feeds` array. Each feed
  has a unique lowercase `name`, a `kind` (`rss` for RSS or Atom, `bluesky` for
  account posts), a `source` (`http(s)` feed URL or a Bluesky handle/DID), a
  `channel` space-ref, optional `mention` text or `role` name prefixed to each
  announcement and an optional `enabled` flag (default true). `clyde feed list`
  shows them, `feed add NAME CHANNEL SOURCE [--kind rss|bluesky] [--mention
  TEXT] [--role ROLE] [--disabled]` adds or replaces one (kind is inferred from
  the source when omitted), and `feed edit`, `feed enable|disable` and `feed
  remove NAME` manage existing subscriptions.
- RSS/Atom parsing covers RSS 2.0 `<item>` entries (`title`, `link`, `guid`,
  `pubDate`, `description`) and Atom `<entry>` entries (`id`, `title`,
  alternate `link`, `published`/`updated`, `summary`/`content`), decoding XML
  entities and CDATA, and stripping embedded HTML to plain text. Announcements
  show the title, link and summary (up to 280 characters).
- `clyde run` polls RSS/Atom subscriptions on start-up and every 5 minutes. A
  subscription's first successful fetch seeds its seen item IDs without
  posting, so existing items are not announced in a burst; later new items are
  posted oldest-first to the feed's channel. Failed fetches or posts leave the
  item unseen for the next tick.
- Bluesky account posts reuse the existing Jetstream listener in `clyde
  jetstream` rather than adding a new long-running command. Subscribed handles
  are resolved to DIDs and a second filtered Jetstream connection watches
  `app.bsky.feed.post` creates for those DIDs (with its own cursor in
  `.clyde-jetstream-posts-cursor`, override `COLIBRI_BOT_POSTS_CURSOR_FILE`).
  Replies and empty posts are skipped; new posts are posted with a `bsky.app`
  profile link.
- Dedupe state is persisted in `.clyde-feeds.json` (override
  `COLIBRI_BOT_FEEDS_FILE`), capped at the newest 500 seen IDs per feed, and
  entries for removed feeds are dropped on start-up. `COLIBRI_BOT_DRY_RUN`
  logs intended feed posts and keeps dedupe state in memory only without
  writing the state file. Unit tests cover RSS/Atom parsing, formatting,
  persisted dedupe state, Jetstream post parsing and subscription URLs, and
  settings/lexicon validation.

## Feed subscription controls

- Feed subscriptions support optional `enabled` (default true, omitted from the
  stored record when true so older records stay unchanged). `clyde feed list`
  marks paused feeds `[disabled]`, `feed add ... [--disabled]` creates a paused
  subscription, `feed edit NAME [--channel CHANNEL] [--kind rss|bluesky]
  [--source SOURCE] [--mention TEXT|--clear-mention] [--role ROLE|--clear-role]
  [--enable|--disable]` edits any combination of fields, and `feed enable NAME`
  / `feed disable NAME` toggle it directly.
- Disabled feeds are skipped by `clyde run` RSS polling and by the `clyde
  jetstream` Bluesky post listener. Their dedupe state is retained, so
  re-enabling resumes without duplicating already-seen items; unseen RSS items
  that arrived while disabled can be posted after re-enabling.
- The settings lexicon and validation/round-trip tests cover the `enabled`
  default and disabled serialization for feeds.

## Open issues

All Carl-style modules filed as GitHub issues (#45–#55) are now implemented in
the parity batches above. No open parity issues remain from this review.

## Colibri capability notes

- Messages live in their author's repository; only the author can delete them.
  Moderation hides messages through labels (`community.applyLabel` with
  `val: "hidden"`, retracted with `community.negateLabel`), not deletion.
- Roles are managed with `community.setMemberRoles`, which replaces the whole
  role set, so all role changes read the current set first.
- The events socket supplies member join/leave, message create/update/delete,
  reaction, channel, and moderation events. No DM endpoint is documented, so
  join DMs are not portable from Discord.
- Colibri has no timeout/mute endpoint, so Discord-style timeouts are not
  portable; temporary roles plus hides and bans cover the closest cases.
- Colibri has no Discord embeds; link previews/facets are the closest analogue.
- Carl-bot's voice, game and fun modules are Discord-specific and are not
  planned for parity.

## Automod duplicates and mass mentions (issue #80)

- `automodDuplicates` (`--automod-duplicates N`, 1 to 20) flags an author who
  sends more than N identical messages inside the spam window
  (`automodSpamWindowSecs`). Text is compared ignoring case and spacing; empty
  text never counts.
- `automodMentions` (`--automod-mentions N`, 1 to 100) flags a message that
  mentions more than N distinct members and roles. Both are off when absent
  (`0` clears them) and use the existing `automodAction`.
- Mentions are read from the message's facets: a `social.colibri.beta.richtext.facet#mention`
  feature (a `did`) or a `#role` feature (a role key). This was checked against a
  real message event on the sandbox; the `@name` in the text is not authoritative,
  so a hand-typed "@name" does not count. A repeated mention counts once.
