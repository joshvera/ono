# ono-worker

The Cloudflare Worker of RFD 0001: one Durable Object per account runs `ono-otp`, keeps its state, and talks to
`onod`, MCP clients and `ono-web`.

| Path | Role | What |
|---|---|---|
| `POST /mcp` | `mcp`, `viewer` | `ono-mcp`'s tools over MCP's Streamable HTTP, one JSON answer per request |
| `GET /api/hosts/<host>/ws` | `host`, for that host only | The connection of `onod` |
| `GET /api/hosts/<host>/history` | `host`, for that host only | A second connection of `onod`, for transcripts. While a person has them turned off there, it only says so |
| `GET /api/view` | `viewer` | Everything `ono-web` shows, as one `View` |
| `GET /api/view/stream` | `viewer` | The same as server-sent events: a whole `View` at once and after every change |
| `POST /api/settle` | `viewer` | `{ message, session, attempt, action }`, action `read`, `resend` or `release` |
| `POST /api/clear` | `viewer` | A `Clear`, as the view gives it |
| `POST /api/questions/<request>` | `viewer` | `{ action, content? }`, action `accept`, `decline` or `cancel` |
| `GET /api/signin` | none | Sends the browser to `WEB_ORIGIN`. A person who is not signed in meets Cloudflare Access on the way |

Send a token as `Authorization: Bearer <token>`, never in the URL. A person can be a `viewer` without one, through
[Cloudflare Access](#cloudflare-access). An agent holds the `mcp` token, so settling,
clearing and answering are closed to it. `onod` can settle for its own sessions over its connection (`decide`). It does so only with
an administrator's approval of that one decision, for [`ono settle`](../../docs/rfds/RFD0001-ono-sendai-architecture.md#6-what-only-a-person-may-do). A viewer may call the MCP tools too, for example `projects_orchestrate` to fill a
vacant role.

## Access

`ONO_ACCESS` is a secret with a JSON list of `{ account, role, host?, sha256 }`. It holds hashes only. The account comes
from the entry, and nothing in a request can name another one.

```sh
pnpm --filter ono-worker token vera host mac   # prints the token, and the entry to add
wrangler secret put ONO_ACCESS                 # the whole list
```

Remove an entry to revoke its token. That stops new requests; a connection that is already open stays open until
it next reconnects. A list with any mistake in it is refused as a whole, and then nobody gets in. Set the variable `WEB_ORIGIN`
if `ono-web` is served from another origin. No other origin may call.

## Cloudflare Access

With the secret `CF_ACCESS`, people sign in to `ono-web` through Cloudflare Access (Zero Trust) and need no token:

```json
{
  "teamDomain": "your-team.cloudflareaccess.com",
  "aud": "<the application's AUD tag, 64 hex digits>",
  "accounts": { "you@example.com": "vera" }
}
```

`accounts` says which account each email address belongs to, in any case. The worker checks the JWT from Access itself: its RS256
signature against the team's keys, `iss`, `aud`, `exp`, `nbf` and `email`.

- It only ever makes a `viewer`. Hosts and agents need their tokens, as before.
- A request with an `Authorization` header is judged by that alone, whoever is signed in to the browser.
- Without a valid JWT the answer is 401. Someone who is signed in but not in `accounts` gets 403.
- With any mistake in `CF_ACCESS` nobody signs in this way (500 `misconfigured`, and the log says what is wrong). Without the
  team's keys it is 503 `access_unavailable`. Tokens work in both cases.
- Remove an address to lock someone out. As with a token, a stream that is already open stays open until it next reconnects.

### Set it up

The addresses here are those in the two `wrangler.jsonc` files. In the [dashboard](https://dash.cloudflare.com/), under
**Zero Trust > Access controls > Applications**:

1. Create one **self-hosted application** with two public hostnames and no path: `ono.joshvera.dev` and `ono-api.joshvera.dev`.
   One application, so that signing in to the page also sets the cookie for the worker. Do not use **Protect this Worker** on the
   Worker's own page instead: it refuses every WebSocket, and so every host.
2. Add an **Allow** policy that includes the **Emails** in `accounts`.
3. Under **Destinations > Public path overrides > Manage public paths**, add two patterns for `ono-api.joshvera.dev`:
   `/mcp` and `/api/hosts/*`. Agents and `onod` cannot sign in, and the worker checks their tokens. Where the dashboard does not
   have this, make a second self-hosted application for `ono-api.joshvera.dev/mcp` and `ono-api.joshvera.dev/api/hosts/*`
   with one **Bypass** policy that includes **Everyone**. The more specific path wins. Make nothing else public.
4. Under **Advanced settings > Cross-Origin Resource Sharing (CORS) settings**, turn on **Bypass options requests to origin**.
   A browser sends no cookie with a preflight, so Access would refuse each one. The worker answers them, for `WEB_ORIGIN` only.
5. Under **Advanced settings > Cookie settings**, leave **Eager redirect cookie** on and **Cookie Path Attribute** off. The first sets the
   worker's cookie at sign-in. The second would keep it from `/mcp`, where `ono-web` fills a vacant orchestrator role. **HttpOnly** can
   be on, and **SameSite** can be `Lax`.
6. Save, and copy the **Application Audience (AUD) Tag** from **Additional settings**.

Then give the worker its configuration, and deploy both:

```sh
cd packages/ono-worker
wrangler secret put CF_ACCESS      # the JSON above, on one line
wrangler deploy
cd ../ono-web && pnpm build && wrangler deploy
```

Until the worker has its secret, `ono-web` cannot connect, but hosts and agents go on working. Check it:

```sh
curl -si https://ono-api.joshvera.dev/api/view | head -1          # 302, to the login page of Access
curl -si -X POST https://ono-api.joshvera.dev/mcp | head -1       # 401, from the worker
curl -si https://ono-api.joshvera.dev/api/hosts/mac/ws | head -1  # 401, from the worker
curl -si -X OPTIONS -H 'Origin: https://ono.joshvera.dev' https://ono-api.joshvera.dev/api/settle | head -1  # 204, from the worker
```

If `ono-web` says right after signing in that you are not signed in, compare `teamDomain` and `aud` with the application.

### How the JWT gets here

Access adds the header `Cf-Access-Jwt-Assertion` to each request that it lets through. On a public path it adds nothing, and only the
browser's `CF_Authorization` cookie has the JWT, so the worker reads that where there is no header. `ono-web` therefore calls with
`credentials: "include"`, and the answers to `WEB_ORIGIN` have `Access-Control-Allow-Credentials: true`. The browser session is of
no use to any other origin, because the worker refuses those before it looks at the JWT.

A viewer token does not get past Access: `ono-web` sends it without cookies. It is for a worker without Access in front, such as a
local one.

## On one machine, without Cloudflare

`src/local.ts` is the same Worker with `ono-web` on the same origin, for plain `workerd` on `127.0.0.1` and `::1`.
[`ono local`](../../README.md#or-keep-everything-on-one-machine-without-cloudflare) sets it up and keeps its lists of tokens and passkeys. The design is in
[the note on the local stack](../../docs/research/2026-12-23-local-stack.md). By hand, for work on the worker itself:

```sh
pnpm --filter ono-worker build:local             # packages/ono-worker/dist/local: workerd, its config, the Worker, ono-web
cd packages/ono-worker/dist/local && mkdir -p "$HOME/ono-data"
env -i ONO_ACCESS='[…]' ONO_PASSKEYS='[]' ./workerd serve config.capnp -d state="$HOME/ono-data"
```

- `env -i`, because `workerd` would take other settings from the environment, such as where to send traces.
- It needs port 47800 on both addresses, and does not start if anything else has one of them. `localhost` means both, and some browsers try `::1` first,
  so whoever had the other one could imitate the page.
- Another port: `-s ipv4=127.0.0.1:<port> -s 'ipv6=[::1]:<port>'`. Always both, since one that is not named stays on 47800. `workerd` takes any address here, so name these two.
- Stop it with SIGINT. After SIGTERM it waits for open connections, and `onod`'s never ends. `kill -9` loses nothing that is stored.
- `version.json` names the version of `workerd`. Copy the data before a newer one opens it: an older one may then refuse it.

`ONO_ACCESS` is as above. A person signs in with a passkey instead of Cloudflare Access. `ONO_PASSKEYS` lists them, and holds no secret:

```json
[{ "account": "vera", "name": "laptop", "origin": "http://localhost:47800", "id": "<base64url>", "alg": "ES256", "publicKey": "<base64url>" }]
```

`id` and `publicKey` are what a browser's `credential.id` and `response.getPublicKey()` give, and `alg` is `ES256` (-7) or `RS256` (-257). `origin` is the
page that made it, with its port (the first part of what `ono-web` shows after `ono local allow <name>`, followed by `alg`, `id` and `publicKey`), since a page on any other port of `localhost` can use the same passkey. With any mistake in the list, also a key that is not
one for its `alg`, nobody signs in (500 `misconfigured`, and the log says which entry).

| Path | What |
|---|---|
| `POST /api/signin/options` | For `PublicKeyCredential.parseRequestOptionsFromJSON()`. The challenge lasts five minutes. If `allowCredentials` is empty, no passkey of this page is listed yet |
| `POST /api/signin` | The credential as JSON. Answers `{ key, expires }` and sets a cookie |
| `POST /api/signout` | Ends the session |

- **A session needs both halves**: the `HttpOnly` cookie, and `key` in the header `ono-session-key`. Browsers send a cookie for `localhost` to every port, so to
  anything that an agent serves there. The key stays in the storage of the page's own origin.
- It is good for the origin where it began. It lasts 12 hours, or until the server stops. A stream that is already open stays open until it next reconnects, as with a token.
- Only `localhost` and `127.0.0.1` are answered (421 otherwise), and a page on `127.0.0.1` is sent to `localhost`, where passkeys work.

## For ono-web

Types: `import type { View } from "ono-worker/view"`. Each field says there what it means and how to answer it.

- Each session includes its opening `placement` (a group, a split target session ID, or `null`). Only a null placement falls back to the project default in the viewer.
- `EventSource` cannot send a token or show why it was refused. Read `/api/view/stream` with `fetch`. Its events are called `view`, and a comment comes
  every 25 seconds. After a break, connect again: the first event has everything.
- `approvals` only shows what waits. Answer it in the agent's tab: the contract has no message for an approval's decision yet.
- An `uncleared` tab that is only `submitted` is normal for a moment. Show it as stuck once you have seen it for a minute. The state
  has no time for it.
- Before `POST /api/clear`, ask the person to confirm that the composer is empty and that no turn is about to start.
- Errors are `{ error: { code, … } }`. A 409 means that someone was faster or the view was old; the next `View` shows how it is now.

## For onod

Types and the parser are in [`src/protocol.ts`](src/protocol.ts). Each text message is one JSON object, `ono-otp`'s own `HostReport`, `Event`
and `Effect` wherever there is one.

1. Connect, with the header `ono-features: effort,names,recovery,adopt`. It lists what this `onod` knows and an older one would ignore without a word. Without `effort`, a create with
   an effort is `unsupported`, and so is a wake with a model or an effort. With `names`, `recovery` or `adopt`, `ono-worker` first says `hello`: what it knows itself, and which agents of
   this host that a person started it has. Then it sends every assignment and name, and whatever has no answer yet,
   except for such an open: that waits for an `onod` with the header. An adoption without an answer fails when an `onod` without `adopt` connects.
2. Send `tab_holds`, always, also when empty. Then every event without an acknowledgement in order, every `unresolved` attempt, and every
   known `turn_linked`.
3. Send the text `ping` every 30 seconds and expect `pong`. A host silent for 90 seconds counts as
   offline from the next request or alarm on. Nothing wakes the worker just to look.

- `ack_event` and `ack_unresolved` say that it is stored. Without one, send it again after reconnecting.
- `refused` says that an event was not stored. After `sequence_gap`, start again from `expected`. After `not_found`, the session does not exist
  here (its open failed, or `ono open` made it) and repeating is no use.
- Answer a repeated `host_command` from the stored result.
- Send `failure_explained` only after a `hello` that names `causes`. To any other worker, send an `unblocked` for a record that no program has, with the same ID and number.
- The same goes for `continued` and a `hello` that names `continued`.
- Send `activity` only after a `hello` that names `activity`: which agents in a turn have written to their transcripts since the last one, and how many seconds ago.
  It is no event, and nobody acknowledges it ([RFD 0009](../../docs/rfds/RFD0009-transcript-activity.md)).
- Send `found`, `adopt` and `renamed` only after a `hello` that names `adopt` or `names`. `found` is the whole list of agents that a person started and nobody
  has adopted, on each connection and after each change. `adopt` is `ono adopt`, and `adopt_result` its answer: `error` is `null` once the agent is registered, and the host command
  `agents_adopt` follows ([RFD 0003](../../docs/rfds/RFD0003-tab-adoption-and-rename-sync.md)).
- Close codes are in `CLOSE`. After 4409 another connection has taken over, so do not reconnect.

### Transcripts

`agents_history` reads the agent's own transcript on its machine, for one answer. The worker passes the page on and keeps nothing of it: not in storage, not in the `View`, not in a log.
[The design](../../docs/research/2026-12-23-agents-history.md) says which text belongs to a turn, and has the limits and errors.

**It is on until a person turns it off**, in `config.json` in the state directory of `onod` (`~/Library/Application Support/ono` on macOS). `ono link` prints the path and who can read now:

```json
"history": { "viewer": false, "mcp": false }
```

- `viewer` is for a person in `ono-web`, `mcp` for agents. A reader that the key does not name is on, so `{ "mcp": false }` leaves `ono-web` on.
- **While `mcp` is on, any agent with the account's token can read the transcripts of the agents on that machine**, wherever it runs itself. All agents have the same token, so it is not only their supervisor. With the default, that is so for every linked machine.
- The text can hold whatever the agent and the person wrote. `onod` leaves out reasoning, and the arguments and results of tools. **It takes secrets out by their pattern only**, and no such rule finds everything.
- It counts for the next read, and `onod` needs no restart. A file that is missing or cannot be read means off, and so does a key with a mistake in it.
- `ono` keeps the key when it writes the file, and never adds it. If you delete the file, your no is gone with it: the next `ono` command that writes the file leaves the key out, which means on.
- **Upgrading from before v0.1.0**, where it was off by default: without the key it is now on. **A key that names only one reader now turns the other on too**, so `{ "viewer": true }` lets agents read until you add `"mcp": false`. If you had turned both off, look at the key again. That `ono` left it out whenever it wrote the file and no reader was `true` in it.
- **Going back to an older version:** one that knows the key has it off by default, and can drop your no as above. One from before transcripts refuses a configuration with the key, and then opens no agents, so take the key out first.
- An agent that a person started with another configuration directory is `unsupported`, and so is a compressed transcript. `onod` forgets an adopted agent a minute after its end, and then it is `unsupported` too.

`onod` opens the connection only while one of the two is on. The messages are `HistoryReply` (from `onod`) and `HistoryRequest` (to it), and the code is in [`src/history.ts`](src/history.ts).
First `onod` says `hello` with the two switches, and again after each change. Each answer has the `id` of its request. The worker waits 5 seconds and never asks twice.
The ping is as above. Nothing that happens on this connection changes whether the host is online.

## What holds it together

- **An input is stored whole, then its effects go out.** State and alarm are written in one transaction with no `await` before the
  sends, and the platform holds every message until the write is on disk.
- **Sending is allowed to fail.** The state keeps each request until its answer arrives, and every connection starts by sending them again.
- **State is stored by entry**, not as one value, because a value may have at most 2 MB and `seenEvents` only grows. The fields come from
  `ono-otp`'s `empty`, so a new one needs no change here. A new field of a session does: `src/store.ts` fills in what older ones lack,
  except `silence`, which `ono-otp` fills in when the session's host connects.
- **An alarm that is overdue is set again** by the next input, and `alarm()` asks for another one a minute later if it fails. The runtime gives up on an alarm after
  seven failures and tells nobody ([measurements](../../docs/research/2026-12-23-durable-object-alarms.md)).
- **After a crash or a deploy every host is offline** until it connects again. After hibernation the connections are still there.
- **A tool call waits for the host**: 30 seconds for an open, a delete or a new configuration, 15 for a `turn`, 10 for a stop. After that it answers with what is
  known: the session as `starting`, the submission as queued, the stop as `uncertain`. The request itself stays in force.
- Questions from `elicitation_create` are not stored. They end with the call that asked.
- **An answer with text from a transcript is checked again on its way out.** The Worker in front asks once more who is calling, and sends no text to someone whose sign-in ended during the read.
  A token that was just taken out of `ONO_ACCESS` may still get the answer to a read that had begun.

Not here yet: `projects_usage` has no source for its numbers, and `agents_models` has no message to ask a host with.
Both answer `unsupported`.

## Tests

`pnpm --filter ono-worker test` runs the bundled Worker in `workerd` on this machine, with real storage, alarms, hibernation and restarts, against
a simulated `onod` (`test/support/onod.ts`) and a simulated Cloudflare Access team with keys of its own (`test/support/cloudflare-access.mjs`). It needs no Cloudflare account and no network.
`test/local.test.mjs` runs what `build:local` makes, and `test/support/browser-assertions.json` has sign-ins recorded from Chrome and Firefox.
