# Carl-bot feature parity

Research notes from Carl-bot's documentation (docs.carl.gg, 2026-12-19) and
Colibri's developer documentation (colibri.social/docs), mapping Carl-bot's
modules onto what a Colibri space bot can do.

## Carl-bot modules

| Carl module | What it covers | Clyde status |
| --- | --- | --- |
| Greetings | Welcome, leave, ban messages, join DMs, birthdays, variables | Welcome/farewell templates with variables and leave events added. Ban messages and join DMs are not implemented (Colibri has no DM endpoint; leave events cover kicks/bans). |
| Roles | Autoroles, sticky roles, delayed/timed roles, reaction roles, temproles, bulk role management | List-driven role sync, per-space `joinRoles`, sticky roles (30-day rejoin window, blacklist), reaction roles (normal/reversed/verify/unique/binding, with panels), delayed join roles and temproles implemented. |
| Moderation | Warn/kick/ban/unban/softban, tempban, mute/timeout, warns management, notes, reports, purge, lockdown | Warn/kick/ban/unban/softban/tempban with case records, `mod warns`, `mod removewarn`, `mod clearwarns` implemented. Tempban lifts automatically from the persisted schedule; Colibri has no timeout/mute equivalent. Notes, reports, purge and lockdown are open issues. |
| Automod | Word filter, spam/slowmode, linkspam, attachments, caps, mentions, punishments (delete/warn/mute/kick/ban/defer) | Word list (env + per-space) and message-rate spam with configurable action: `log` (default), `hide`, `warn`, `kick`, `ban`. `hide` uses Colibri's message moderation label. More rules and thresholds are planned. |
| Logging | Message edits/deletes, joins/leaves, roles, bans, channels, roles, voices, split channels, ignore lists | Join/leave and moderation logs to a log channel; optional every-message log; edits and deletes logged using a small in-memory cache. Split channels and richer event filters are an open issue. |
| Custom commands / Tags & Triggers | `!name` replies, TagScript, keyword triggers, embeds | `!name` replies with `{user}`/`{space}`/`{random: ...}` variables, keyword triggers, and built-in `!help`. Richer scripting is an open issue. |
| Feeds / Notifications | RSS, YouTube, Twitch, announcements, repeaters | Streamplace livestream announcements via Jetstream and `announceChannel`. General feeds and repeaters are open issues. |
| Suggestions | Suggest, vote, approve/deny/consider/implemented, anonymous | Implemented: `!suggest`, vote reactions, suggestion records, `clyde suggest list|show|decide`, optional anonymous posting and decision log channel. |
| Starboard | Star reactions pin/echo messages into a channel | Not implemented (issue #47). |
| Levels | XP, leaderboard, rank rewards | Not implemented (issue #50). |
| Utilities / Misc / Embeds / Fun / Games | Info commands, role management, tags, embeds, etc. | Only `!help` exists. Utility commands and built-in help are an open issue (issue #55). |

## Implemented in this change

- Custom welcome and farewell templates, rendered with `{user}`, `{mention}`,
  `{did}`, `{space}`, `{server}` and `{random: a ~ b ~ c}`.
- Farewell channel and farewell messages on member leave events.
- Sticky roles: roles held on leave are remembered for 30 days (JSON file,
  blacklist by role name) and restored on rejoin, merged with join/list roles.
- Automod action setting (`log`, `hide`, `warn`, `kick`, `ban`) and per-space
  automod words; enforcement writes cases and logs where applicable, and honours
  dry run.
- Keyword triggers (`clyde trigger list|add|remove`) and variable substitution
  in custom command/trigger replies, plus a built-in `!help`.
- Moderation: `softban`, `warns [DID]`, `removewarn RKEY`, `clearwarns DID`.
- Logging: leave events, message edit/delete logging with text from a bounded
  in-memory cache.
- Lexicon and validation updates for all new settings and the `softban` case
  action.

## Second parity batch (issues #45, #46, #48)

- Reaction roles: bindings in `reactionRoles` (channel, panel message rkey,
  emoji, role, mode), five modes (`normal`, `reversed`, `verify`, `unique`,
  `binding`), reaction events handled while preserving the full role set, and
  `clyde rr list|add|panel|remove` (panels post a message and add the reactions).
- Timed roles and temporary moderation: duration parser (`2h30m`, `7d`),
  persisted task schedule (`.clyde-schedule.json` or
  `COLIBRI_BOT_SCHEDULE_FILE`), delayed join roles (`timedRoles`,
  `clyde timedrole list|add|remove`), temporary roles (`clyde temprole
  add|list|cancel`), and `clyde mod tempban DID DURATION [REASON...]` with an
  automatic unban. Role tasks are cancelled when a member leaves; unban tasks
  stay queued. The bot processes due tasks every 15 seconds and on start-up.
- Suggestions: settings `suggestionsChannel`, `suggestionsLogChannel` and
  `suggestionsAnonymous`; built-in `!suggest TEXT` posts to the suggestions
  channel with 👍/👎 reactions and stores a `uk.ewancroft.clyde.suggestion`
  record in the bot's repo; `clyde suggest list|show|decide`.
- Lexicons updated (`spaceSettings.json` new fields, `case.json` `tempban`,
  new `suggestion.json`) and tests added.

## Open issues

The remaining Carl-style modules were filed as GitHub issues (issues #45, #46
and #48 are now implemented in the second parity batch above):

| Issue | Feature |
| --- | --- |
| #47 | Starboard |
| #49 | Moderation notes, reports, message purge and lockdown |
| #50 | Levels, XP and leaderboard |
| #51 | Repeating announcements and scheduled messages |
| #52 | External feeds and notifications |
| #53 | Richer custom commands and triggers (TagScript-like) |
| #54 | Richer logging with split channels and event filters |
| #55 | Utility commands and built-in help |

## Colibri capability notes

- Messages live in their author's repository; only the author can delete them.
  Moderation hides messages through labels (`community.blockMessage`), not
  deletion.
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
