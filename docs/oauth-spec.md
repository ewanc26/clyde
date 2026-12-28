# OAuth login for the bot account

Implementation spec for [#103](https://github.com/ewanc26/clyde/issues/103).
gxjansen is writing the implementation; this says what it needs to do.

Nothing here has been tried with a granted token. Each claim that matters rests
on one of these:

- **spec**: the [OAuth](https://atproto.com/specs/oauth) and
  [permission](https://atproto.com/specs/permission) specs;
- **source**: `atrium-oauth` 0.3.0, the reference PDS
  (`bluesky-social/atproto` at `6470e09f69`) or Clyde itself;
- **unverified**: needs the [probe](#probe) or a test.

Clyde names below are from [#104](https://github.com/ewanc26/clyde/pull/104),
which is still open.

## Summary

- A second sign-in mode, `COLIBRI_BOT_AUTH=oauth`. Password stays the default,
  so existing `.env` files keep working.
- A confidential client (`private_key_jwt`, ES256) with DPoP and PAR, using
  `atrium-oauth`. The operator hosts the client metadata.
- `clyde authorize`, run once. The redirect URL is pasted back into the
  terminal, so it works headless and in Docker.
- Granular `rpc:`, `repo:` and `blob:` scopes, built from the modules the
  operator lists. No `transition:generic`.

## The crate

`atrium-oauth = { version = "=0.3.0", default-features = false }`. Its
`atrium-api`, `-xrpc`, `-common` and `-identity` requirements match #104's pins
(source). Leaving out the default features avoids its native TLS client.

It covers the confidential-client path: PAR, PKCE, `private_key_jwt` with ES256,
DPoP with nonce retry, and any scope string through `Scope::Unknown` (source).
These are the gaps Clyde has to fill:

| Gap in 0.3.0 | Where | What Clyde does |
| --- | --- | --- |
| The refresh lock only works within one process | `store/session_registry.rs:54-81` | [Cross-process lock](#session-file) |
| A token rejected before its local expiry is not refreshed: `get_refreshed` returns the stored session while `expires_at` is in the future, and the call is retried with the same token | `store/session_registry.rs:65-70` | [Force the refresh](#using-the-session) |
| A failed refresh is swallowed; the caller only sees `invalid_token` | `oauth_session/inner.rs`, `refresh_token` | Clyde's HTTP client logs the token endpoint's result and keeps the last one where the retry code can read it, to tell `invalid_grant` from a timeout or `5xx` |
| Revocation expects `204`; the reference PDS answers `200`, so `revoke` reports failure and keeps the session | `server_agent.rs:96-97`, `oauth_client.rs:323-330` | [Sign-out](#sign-out) |
| Does not check that `scope` is present or contains `atproto` | `server_agent.rs`, `exchange_code`, `refresh` | [Check it](#granted-scopes) |
| Its client metadata type has no `response_types`, `application_type` or `client_name` | `types/client_metadata.rs` | Build the hosted JSON in Clyde, not by serialising that type |
| Does not check `sub` against the account the operator named (it does check the issuer) | `oauth_client.rs`, `callback` | Compare after the callback |

## Settings

| Variable | Meaning |
| --- | --- |
| `COLIBRI_BOT_AUTH` | `password` (default) or `oauth` |
| `COLIBRI_BOT_OAUTH_CLIENT_ID` | `https` URL the client metadata is served from |
| `COLIBRI_BOT_OAUTH_REDIRECT_URI` | `https` page on the same host |
| `COLIBRI_BOT_OAUTH_KEY_FILE` | Private key, default `.clyde-oauth-key.json` |
| `COLIBRI_BOT_OAUTH_SESSION_FILE` | Default `.clyde-oauth-session.json` |
| `COLIBRI_BOT_OAUTH_MODULES` | Comma-separated [modules](#scopes); `core` is always on |

`COLIBRI_BOT_HANDLE` is used in both modes. `.gitignore` lists `.clyde-*` files
one by one, so add `.clyde-oauth-*` to it: the key, session, lock and temporary
files must not be committable.

- With `oauth`, `COLIBRI_BOT_PASSWORD` is not required. If it is set, ignore it
  and say it can be removed.
- With `oauth`, **never fall back to the password**. A missing or dead session is
  an error that says to run `clyde authorize`.
- With `oauth`, refuse `COLIBRI_BOT_PDS_URL`. The DPoP proof is signed over the
  request URL, so rewriting the host afterwards, as `Pinned` does, breaks it.
  The PDS comes from the DID document.
- `set-avatar` reads the handle and password itself rather than through
  `Config`, so it needs the same mode switch.

## Client metadata and keys

A web redirect must be `https`. The specs allow a `127.0.0.1` redirect only for
the `http://localhost` development client, which is public (spec). So a hosted
confidential client cannot use a loopback listener.

```json
{
  "client_id": "https://bot.example.org/clyde/client-metadata.json",
  "client_name": "Clyde",
  "application_type": "web",
  "grant_types": ["authorization_code", "refresh_token"],
  "response_types": ["code"],
  "redirect_uris": ["https://bot.example.org/clyde/callback.html"],
  "scope": "atproto rpc:… repo:…",
  "token_endpoint_auth_method": "private_key_jwt",
  "token_endpoint_auth_signing_alg": "ES256",
  "dpop_bound_access_tokens": true,
  "jwks": { "keys": [{ "kty": "EC", "crv": "P-256", "kid": "…", "x": "…", "y": "…" }] }
}
```

It must be served with status `200` and `application/json`, without a redirect
(spec).

- `clyde oauth-keygen` writes a P-256 private JWK with a `kid`, mode `0600`, and
  refuses to overwrite one.
- `clyde oauth-metadata` prints the file above from the settings, so the hosted
  scope cannot drift from the requested one.
- `callback.html` is static. It tells the operator to copy the address bar back
  into the terminal, and loads nothing from elsewhere.

**Rotation.** The server ties a session to its client key and revokes it if the
key leaves the metadata (spec). Clyde has one session, so rotation needs no
overlap of keys:

1. stop the bot;
2. run `clyde logout`, while the old key is still published;
3. move the old key file away and run `clyde oauth-keygen`;
4. publish `clyde oauth-metadata`;
5. run `clyde authorize`, then start the bot.

## `clyde authorize`

1. Resolve `COLIBRI_BOT_HANDLE` to a DID with the lookup Clyde already uses, which
   covers DNS-only handles. Read the DID document with `atp::did_document` and
   check that `alsoKnownAs` names the handle. A DID is still accepted.
2. Pass the **DID** to `OAuthClient::authorize`. Atrium's handle resolver is then
   unused, so no DNS resolver is needed (the config still wants a type; make it
   one that returns an error).
3. Print the URL. The operator approves in any browser and pastes the whole
   redirect URL back. The state store is in memory, so this is one process:
   `docker run --rm -it --env-file .env -v clyde-data:/data clyde authorize`.
4. Call `callback` with `code`, `state` and `iss`.
5. Require `sub` to equal the DID from step 1, and check the granted scopes. If
   either fails, sign the new session out and exit non-zero.

`callback` stores the session before it returns, so give the `authorize` client a
memory session store, and write the session file only after step 5 passes. A
wrong account or a partial grant must leave the existing session as it was. Once
the new session is saved, revoke the one it replaced, so an older and broader
grant does not stay valid. Revoke it through its own memory store holding only
the old session: both sessions share a DID, and `revoke` finds the session by DID
and deletes it, so through the session file or the new client's store it could
hit the new grant. As in `logout`, make one authenticated call with it first, so
`revoke` does not send an expired access token. If either step fails, or the old
session's key `kid` is not the current one, tell the operator to remove it from
their PDS account page.

Both `did:plc` and `did:web` must work. Keep #104's rules for DID documents (size
cap, no redirects, `https` PDS for `did:web`). `atrium-oauth` resolves the DID
again at code exchange and at every refresh with the resolver it is given, not
`atp::did_document`, so that resolver needs the same rules.

## Scopes

`AUD` is the whole of `COLIBRI_BOT_APPVIEW`, fragment included, with `#` written
`%23`: `did:web:api.colibri.social%23colibri_appview`. The reference PDS compares
it exactly (source), so a bare DID would be refused. `atproto` is always
requested. Below, `social.colibri.beta.` is omitted from `rpc:` names, and each
stands for `rpc:<nsid>?aud=AUD`.

| Module | Scopes |
| --- | --- |
| `core` (always) | `community.listMembers`, `.listRoles`, `.listChannels`; `channel.getChannel`, `.listReactions`; `sync.subscribeEvents`; `repo:uk.ewancroft.clyde.spaceSettings?action=create&action=update`; `community.join` only when `COLIBRI_BOT_INVITE` is set |
| `post` (messages and reactions, including editing and deleting the bot's own) | `polyfill.applyWrites` |
| `roles` | `community.setMemberRoles` |
| `greetings` (implies `post`) | `community.listModerationLog` (tells a ban from a leave) |
| `moderation` (implies `post`) | `channel.listMessages` (purge); `community.listModerationLog`, `.kick`, `.ban`, `.unban`, `.applyLabel`; `repo:uk.ewancroft.clyde.case`; `repo:uk.ewancroft.clyde.note` |
| `lockdown` | `channel.update` |
| `suggestions` (implies `post`) | `repo:uk.ewancroft.clyde.suggestion?action=create&action=update` |
| `avatar` | `repo:social.colibri.beta.actor.profile?action=create&action=update`; `blob:image/png` |

- **All module gating applies only with `COLIBRI_BOT_AUTH=oauth`.** Password
  mode ignores modules and behaves as it does now. `oauth-metadata` is the
  exception: it always builds the scopes from `COLIBRI_BOT_OAUTH_MODULES`.
- Anything that posts or reacts needs `post`, including feeds, commands, polls,
  reminders and logging. PR 1 should record which module each feature needs.
- `clyde run` always grants the list role (`COLIBRI_BOT_LIST` is required), on
  join and on a timer. Without `roles`, skip every grant and say so once at
  start-up.
- `recent_ban` runs on every leave, and a failed check counts as "not banned".
  Farewells and ban messages therefore need `greetings`. Without it, send
  neither, and skip the check. If only `moderation` is listed, the check is
  allowed but there is still no farewell.
- `clyde doctor` fails a bot without `role.manage`. Run that check only when
  `roles` is listed.
- The operator lists modules rather than Clyde reading them from stored settings.
  Settings change while the bot runs, but a grant cannot. Warn at start-up when a
  space's settings use a module that is not listed.
- Changing modules means republishing the metadata and running `authorize` again.
- With several spaces, list the union.
- Each collection is named: `repo:` has no partial wildcard.
- No `com.atproto.sync.getRecord` scope. Clyde's proxied call to it does not work
  in either mode ([#105](https://github.com/ewanc26/clyde/issues/105)) and should
  be fixed separately.
- Colibri publishes permission sets, but the ones covering these calls grant much
  more (`permissionAccount`, the only set with `applyWrites`, includes account
  deletion), so this asks for single methods.
- No `space:` scopes yet: Clyde makes no `com.atproto.space.*` calls.

### Granted scopes

The token response must include `scope`, and it may be less than was asked for
(spec). Check after `authorize`, at start-up, and after each refresh:

- reject a missing `scope` or one without `atproto`;
- compare parsed permissions, not strings (`rpc:x?aud=y` and `rpc?lxm=x&aud=y`
  mean the same, and values may be percent-encoded);
- if a listed module lacks a scope, stop and name the scope.

The refresh happens inside Atrium, so the place to see its result is the session
store's `set`. **Save first, then check, then stop the bot.** A `set` that fails
on a bad scope would throw away the new single-use refresh token.

Skip the module check on a session used only to revoke it (`logout`, and the one
`authorize` replaces). It may well lack a newly listed module's scope, and
stopping there would leave it valid.

"Stop" means the whole process exits. `supervise_space` restarts a failed
`run_space` for ever, so a scope or dead-session error must not be handled as an
ordinary space error.

## Using the session

`PdsSession` currently holds a `CredentialSession`. Make its transport an enum of
that and `atrium_oauth::OAuthSession`. Both implement `XrpcClient` and
`CloneWithProxy`, so `query`, `procedure`, `upload_blob`, `colibri.rs` and the
events token (`getServiceAuth`) stay as they are. Every command signs in through
`colibri::login`, apart from the `set-avatar` settings above.

- Do **not** put `Pinned` under the OAuth session. It removes `WWW-Authenticate`,
  which Atrium needs to spot an expired token and to retry with a new DPoP nonce.
- The OAuth HTTP client wraps `atp::http_client` (CA file, timeouts, redirect
  rules) and passes all response headers through, `DPoP-Nonce` included.
- `atrium-xrpc` turns any error reply carrying `WWW-Authenticate` into
  `Error::Authentication` and drops the body, so `describe` must print the header.
- If a call still fails with `invalid_token`, force one refresh: have the session
  store report that token as expired (in memory only, and only if the file still
  holds the same token), then resend once. A rejected call was not carried out.
- `sign_in_again` is for passwords only. In OAuth mode, back off in the same way
  after a failed refresh. Ask for `clyde authorize` only on `invalid_grant` or
  another final answer; a timeout or `5xx` leaves the token usable.
- Keep the `Unanswered` handling for timed-out writes.

## Session file

It holds the DPoP private key and both tokens.

- Mode `0600` from creation. Write to a new temporary file, `sync`, rename over
  the old one, then sync the directory.
- Record the DID, `client_id` and key `kid` with the session, and refuse to use it
  if any no longer matches the settings.
- Refresh tokens are single use (spec), and `clyde run`, `clyde jetstream` and
  one-off commands may share the file. Take an exclusive lock on
  `<session file>.lock` around **each XRPC call**, which is where Atrium
  refreshes. The next process then finds the new token in the file instead of
  refreshing again. Request timeouts bound how long it is held.
- **Never block a runtime thread on that lock.** `run` starts a task per space,
  and each signs in for itself today. Share one session per process, queue its
  requests on an async mutex, and take the file lock with `try_lock` in an async
  retry loop (or in `spawn_blocking`). `std::fs::File::try_lock` needs Rust 1.89.
- `authorize` and `logout` take the same lock to write or delete the file.
- Atrium only reads the store after `invalid_token`, so a running bot would keep
  its old token and key. Each time Clyde takes the lock, check that the file
  exists and the DPoP key matches. If not, exit, and never recreate the file.
- If the process dies after the server rotates the token but before the save, the
  session is lost. The error should say to run `authorize` again.

Back the file up like a password, or not at all.

## Sign-out

`clyde logout` holds the session lock across all four steps (without taking it
again inside step 1), so nothing can rotate the tokens in between:

1. make one authenticated call, so the access token is current;
2. call `OAuthClient::revoke`;
3. treat `HttpStatus(200)` as success (see the crate gaps);
4. delete the session file.

A failure in step 1 or 2, such as `invalid_grant` from a dead session, still goes
on to step 4. Say that revocation failed and tell the operator to remove the app
from their PDS account page.

## Moving from a password

With Docker, run each `clyde` command below with `-v clyde-data:/data`, or the
key and session are lost with the container.

1. Set the `OAUTH_` variables and modules, leaving `COLIBRI_BOT_AUTH` unset.
2. `clyde oauth-keygen`.
3. `clyde oauth-metadata`, and host its output with `callback.html`.
4. Stop the bot, set `COLIBRI_BOT_AUTH=oauth`, run `clyde authorize`.
5. `clyde doctor`, then start the bot.
6. Remove `COLIBRI_BOT_PASSWORD` and delete that app password on the PDS.

Records and state files do not change. Going back is setting
`COLIBRI_BOT_AUTH=password`.

`clyde doctor` should report the mode, the PDS, missing scopes and the file
modes.

## Stages and tests

Tests use local fake servers, as #104 does. None touches a real space.

| PR | Base | Contents | Tests |
| --- | --- | --- | --- |
| 1 | `main`, can start now | Settings, module table, `oauth-keygen`, `oauth-metadata` | Password stays default; `oauth` needs no password and cannot sign in yet; bad combinations fail; each module's scope string, with `%23`; the metadata has every field shown above; a feeds-only set has no moderation scope; **every call that needs a scope and every written collection is in the table**, with a named exemption list (`com.atproto.sync.getRecord`); also adds `.clyde-oauth-*` to `.gitignore`. Until PR 4, `oauth` is an error at sign-in, so it cannot fall back to the password |
| 2 | PR 1 and #104 | Session store, lock, HTTP client | `0600`; an interrupted write leaves the old file; several tasks on one thread do not deadlock; `logout` during a refresh stays signed out; two processes with an expired token send one refresh; headers survive; a refresh with a reduced `scope` is saved, then reported; a rejected, unexpired token is refreshed once |
| 3 | PR 2 | `authorize`, `logout` | PAR carries DPoP and a client assertion; nonce retry; wrong `sub`, `state` or `iss` fails; missing or partial `scope` fails; a failed `authorize` leaves the old session; revoke answering `200`, `204` and an error |
| 4 | PR 3 | Use in every command, `doctor`, README (including `-v clyde-data:/data` on the Docker `doctor` command) and `.env.example` | Proxied query and procedure, blob upload and events token through the OAuth session; refresh and resend; a dead session never reaches `createSession`; password mode behaves as before without modules; a fatal session error exits a multi-space process |

## Probe

To run with a real grant on a **throwaway space**, before PR 1's scope table is
relied on. Request:

- `atproto`;
- `rpc:…?aud=AUD` for `social.colibri.beta.community.listMembers`,
  `.polyfill.applyWrites` and `.sync.subscribeEvents`;
- `repo:uk.ewancroft.clyde.spaceSettings?action=create&action=update`.

First, the client's hosted metadata `scope` must already list all of these, and
the account must already be a member of the space (`community.join` is not
requested).

| # | Try | Expected | If not |
| --- | --- | --- | --- |
| 1 | Read `scope` in the token response | everything requested | change the comparison |
| 2 | `listMembers` through the proxy | succeeds | check the `aud` form |
| 3 | `listRoles`, not granted | refused; note status and headers | scopes are not enforced on this PDS; report it |
| 4 | Post with `applyWrites` | succeeds | find what else it needs |
| 5 | `getServiceAuth` (`aud` = `COLIBRI_BOT_APPVIEW`, `lxm` = `subscribeEvents`), then open the events socket | both succeed | events need another route |
| 6 | `putRecord` to `uk.ewancroft.clyde.spaceSettings`, with the space DID as `rkey` and a throwaway record | succeeds | check the `repo:` form |
| 7 | `putRecord` to `uk.ewancroft.clyde.case` | refused | `repo:` scopes are not enforced; report it |
| 8 | Refresh once and read `scope` | present and unchanged | adjust the check after refresh |
| 9 | Revoke | note the status | adjust sign-out |

Also worth noting: whether the PDS accepts the query string `atrium-oauth` puts
in the DPoP `htu` on `GET` requests. The reference PDS allows it for backwards
compatibility (source), against RFC 9449.
