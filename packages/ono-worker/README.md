# ono-worker

The Cloudflare Worker of RFD 0001: one Durable Object per account runs `ono-otp`, keeps its state, and talks to
`onod`, MCP clients and `ono-web`.

| Path | Token | What |
|---|---|---|
| `POST /mcp` | `mcp`, `viewer` | `ono-mcp`'s tools over MCP's Streamable HTTP, one JSON answer per request |
| `GET /api/hosts/<host>/ws` | `host`, for that host only | The connection of `onod` |
| `GET /api/view` | `viewer` | Everything `ono-web` shows, as one `View` |
| `GET /api/view/stream` | `viewer` | The same as server-sent events: a whole `View` at once and after every change |
| `POST /api/settle` | `viewer` | `{ message, session, attempt, action }`, action `read`, `resend` or `release` |
| `POST /api/clear` | `viewer` | A `Clear`, as the view gives it |
| `POST /api/questions/<request>` | `viewer` | `{ action, content? }`, action `accept`, `decline` or `cancel` |

Send the token as `Authorization: Bearer <token>`, never in the URL. An agent holds the `mcp` token, so settling,
clearing and answering are closed to it. A viewer may call the MCP tools too, for example `projects_orchestrate` to fill a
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

## For ono-web

Types: `import type { View } from "ono-worker/view"`. Each field says there what it means and how to answer it.

- Each session includes its opening `placement` (a group, a split target session ID, or `null`). Only a null placement falls back to the project default in the viewer.
- `EventSource` cannot send a token. Read `/api/view/stream` with `fetch`. Its events are called `view`, and a comment comes
  every 25 seconds. After a break, connect again: the first event has everything.
- `approvals` only shows what waits. Answer it in the agent's tab: the contract has no message for an approval's decision yet.
- An `uncleared` tab that is only `submitted` is normal for a moment. Show it as stuck once you have seen it for a minute. The state
  has no time for it.
- Before `POST /api/clear`, ask the person to confirm that the composer is empty and that no turn is about to start.
- Errors are `{ error: { code, … } }`. A 409 means that someone was faster or the view was old; the next `View` shows how it is now.

## For onod

Types and the parser are in [`src/protocol.ts`](src/protocol.ts). Each text message is one JSON object, `ono-otp`'s own `HostReport`, `Event`
and `Effect` wherever there is one.

1. Connect, with the header `ono-features: effort`. It lists by comma what this `onod` knows and an older one would ignore without a word. Without it, a create with
   an effort is `unsupported`, and so is a wake with a model or an effort. `ono-worker` at once sends every assignment, then whatever has no answer yet,
   except for such an open: that waits for an `onod` with the header.
2. Send `tab_holds`, always, also when empty. Then every event without an acknowledgement in order, every `unresolved` attempt, and every
   known `turn_linked`.
3. Send the text `ping` every 30 seconds and expect `pong`. A host silent for 90 seconds counts as
   offline from the next request or alarm on. Nothing wakes the worker just to look.

- `ack_event` and `ack_unresolved` say that it is stored. Without one, send it again after reconnecting.
- `refused` says that an event was not stored. After `sequence_gap`, start again from `expected`. After `not_found`, the session does not exist
  here (its open failed, or `ono open` made it) and repeating is no use.
- Answer a repeated `host_command` from the stored result.
- Close codes are in `CLOSE`. After 4409 another connection has taken over, so do not reconnect.

## What holds it together

- **An input is stored whole, then its effects go out.** State and alarm are written in one transaction with no `await` before the
  sends, and the platform holds every message until the write is on disk.
- **Sending is allowed to fail.** The state keeps each request until its answer arrives, and every connection starts by sending them again.
- **State is stored by entry**, not as one value, because a value may have at most 2 MB and `seenEvents` only grows. The fields come from
  `ono-otp`'s `empty`, so a new one needs no change here. A new field of a session does: `src/store.ts` fills in what older ones lack.
- **Rows from before the rename to orchestrator are rewritten once**, when the object starts (`src/orchestrator-rename.ts`). An older version of this Worker
  cannot read them afterwards, so do not roll back past it. The old rows stay in the table `entries_before_rename` until that file is removed.
- **After a crash or a deploy every host is offline** until it connects again. After hibernation the connections are still there.
- **A tool call waits for the host**: 30 seconds for an open, a delete or a new configuration, 15 for a `turn`, 10 for a stop. After that it answers with what is
  known: the session as `starting`, the submission as queued, the stop as `uncertain`. The request itself stays in force.
- Questions from `elicitation_create` are not stored. They end with the call that asked.

Not here yet: `agents_history` and `projects_usage` need transcripts (phase 4), and `agents_models` has no message to ask a host with.
All three answer `unsupported`.

## Tests

`pnpm --filter ono-worker test` runs the bundled Worker in `workerd` on this machine, with real storage, alarms, hibernation and restarts, against
a simulated `onod` (`test/support/onod.ts`). It needs no Cloudflare account and no network.
