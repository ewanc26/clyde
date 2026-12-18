# clyde

A general-purpose bot for Colibri Social: auto-roles, moderation and Atmosphere announcements. Today it keeps a role on a space in step with the members of a Bluesky list; the rest of the plan is in the issues.

- When someone joins the space and is on the list, the bot grants the role straight away.
- Every `COLIBRI_BOT_RECONCILE_MINUTES` (default 15) it walks the whole space and grants the role to any listed member who lacks it. Colibri does not replay membership events, so this catches joins that happened while the bot was offline.
- It only grants. Removing someone from the list does not remove the role.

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
cargo run --release           # run the role bot until stopped
cargo run --release -- avatar avatar.png   # write its avatar (changes nothing)
cargo run --release -- set-avatar         # set the profile picture
```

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

This writes a PNG and changes nothing on the account. Setting it as the profile picture is a separate step, not yet included.

## Testing

```sh
cargo test
```

The tests cover list URL parsing, role lookup, the grant decision, invite parsing, and the avatar encoder. They do not contact Colibri or Bluesky.

Live joins and role writes need a Colibri AppView. Test them against a sandbox you control, not against a space that matters. Atmosphere in a Box provides a PDS and PLC directory, but not a Colibri AppView.

## Licence

MIT. See [LICENSE](LICENSE).
