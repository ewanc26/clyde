# clyde

A general-purpose bot for Colibri Social: auto-roles, moderation, automod, logging, custom commands/triggers, greetings and Atmosphere announcements. It aims to cover the same ground as Carl-bot for Colibri spaces; see [docs/carl-parity.md](docs/carl-parity.md) for the feature map and open issues.

- When someone joins the space and is on the list, the bot grants the role straight away.
- Every `COLIBRI_BOT_RECONCILE_MINUTES` (default 15) it walks the whole space and grants the role to any listed member who lacks it. Colibri does not replay membership events, so this catches joins that happened while the bot was offline.
- It only grants. Removing someone from the list does not remove the role.
- Per-space `joinRoles` grant roles to every joiner; `stickyRoles` restores a member's roles if they rejoin within 30 days (with an optional role-name blacklist).
- Greetings: custom welcome and farewell templates with `{user}`, `{space}` and `{random: a ~ b}` variables, posted on join/leave.
- Moderation: `warn`, `kick`, `ban`, `unban`, `softban`, case records, and `mod warns` / `mod removewarn` / `mod clearwarns`.
- Automod: word-list and message-rate spam checks; `automodAction` selects `log` (default), `hide`, `warn`, `kick` or `ban`.
- Logging: joins, leaves, moderation actions, optional every-message logging, and message edits/deletes to a log channel.
- Custom `!name` replies and keyword triggers, with variables and a built-in `!help`.
- Streamplace livestream announcements via Jetstream in the space's announcement channel.

## Requirements

- A bot account that a space admin has invited to the space.
- The bot's role in the space must include `role.manage`, and it must sit above the role it grants.
- The role must already exist in the space. The bot does not create it.
- The list must be public, so it can be read without signing in.

## Setup

Rust 1.80 or later.

```sh
cp .env.example .env   # then fill it in; keep .env out of git
```

Settings are read from environment variables. See `.env.example` for each one. The bot signs in fresh on each start and writes no session file.

## Running

```sh
set -a; . ./.env; set +a
cargo run --release           # run the bot until stopped
cargo run --release -- automod              # run automod enforcement (default log-only)
cargo run --release -- mod warns            # list warnings in this space
cargo run --release -- trigger list         # list keyword triggers
cargo run --release -- settings show        # print stored per-space settings
cargo run --release -- avatar avatar.png   # write its avatar (changes nothing)
cargo run --release -- set-avatar         # set the profile picture
```

`clyde settings set ROLE LIST` accepts extra flags for the new modules:
`--welcome-message TEXT`, `--farewell CHANNEL`, `--farewell-message TEXT`,
`--sticky-roles true|false`, `--sticky-blacklist ROLE`, `--automod-action
log|hide|warn|kick|ban`, `--automod-word WORD`, `--join-role NAME`,
`--log CHANNEL` and `--log-messages true|false`. Commands and triggers are
managed with `clyde command list|add|remove` and `clyde trigger
list|add|remove`.

The bot logs what it grants. It runs until stopped, and it closes the connection cleanly on `SIGINT` or `SIGTERM`.

## How it works

- `setMemberRoles` replaces a member's whole role set. The bot reads each member's current roles and writes the list back with the granted role added, so existing roles are kept.
- If a member already holds the role, nothing is written.
- A failure on one member is logged, and the run carries on.

## Avatar

The bot can render a deterministic avatar from its own account details: the DID and the lower-cased handle. The same account always gets the same image, and the image changes only if the handle changes.

```sh
COLIBRI_BOT_HANDLE=did:plc:... cargo run --release -- avatar avatar.png
```

This writes a PNG and changes nothing on the account. Setting it as the profile picture is a separate step: `cargo run --release -- set-avatar`.

## Testing

```sh
cargo test
```

The tests cover list URL parsing, role lookup, grant/sticky-role decisions, greetings and command templates, triggers, automod and case records, event parsing, and the avatar encoder. They do not contact Colibri or Bluesky.

Live joins and role writes need a Colibri AppView. Test them against a sandbox you control, not against a space that matters. Atmosphere in a Box provides a PDS and PLC directory, but not a Colibri AppView.

## Licence

MIT. See [LICENSE](LICENSE).
