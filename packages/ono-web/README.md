# ono-web

See every project and agent, and decide what waits for a person, from a desktop or a phone. It keeps no state of its own:
everything on screen is the newest `View` from [`ono-worker`](../ono-worker/README.md).

```sh
pnpm --filter ono-web build   # static files in dist/
pnpm --filter ono-web dev     # rebuilds on change, and prints its address
pnpm --filter ono-web test    # typecheck, then all tests
```

Serve `dist/` from any static host that answers unknown paths with `index.html`, and set the worker's `WEB_ORIGIN` to exactly that
origin. Send `frame-ancestors 'none'` as a header there, since the page's own policy cannot say it. Then open it and enter
the worker's address and a `viewer` token (`pnpm --filter ono-worker token <account> viewer`).

Behind [Cloudflare Access](../ono-worker/README.md#cloudflare-access) nobody needs a token: leave it empty. Where `WORKERS` in
`src/settings.ts` names the worker for an address, as for `https://ono.joshvera.dev`, there is nothing to enter at all.

| Section | What needs a person |
|---|---|
| Projects | A project without an orchestrator, why, and who could be promoted |
| Sessions | Every session by project, with its status, its holds, and a page of its own |
| Deliveries | Messages that may not have arrived: `read`, `resend` or `release` |
| Tabs | `held`, `dirty` and stuck `submitted` tabs to `clear`, tabs whose composer or typing has kept mail waiting for a minute, and stops that did not work |
| Inbox | Questions to answer, and approvals that wait in an agent's tab |

`?` lists the keys. Focus is the selection, so whatever has the focus is what a letter acts on.

## Rules it keeps

- **Without a token** the browser's Access session speaks, as a cookie that this page never reads. When it has ended, what was shown goes away and
  there is a link to sign in. Access answers in the worker's place in a way that this page may not read, so after a failed request
  it asks its own address, which is behind Access too.
- **The token** is in `sessionStorage` and in the `Authorization` header, nowhere else. It is sent only over https or to localhost, never
  along a redirect, and forgotten when the worker refuses it.
- **Nothing is decided on an old view.** While the connection is down, the last view stays with its time, and every decision is
  disabled. The first event after a reconnect replaces everything.
- **Nothing is assumed from an answer.** A decision counts as made once a view shows it. Without an answer, the viewer says that it does not know.
- **A decision names exactly what was on screen.** If the attempt or hold changes meanwhile, the question goes away.
- **Stuck is timed here**, because the worker's state has no time for it: a minute after this page first saw the attempt as `submitted`.
  It counts elapsed time, so correcting the clock changes nothing. It goes on across reconnects, starts again with a reload, and
  cannot run out while disconnected. Only then can such a tab be cleared.
- **An unknown shape is an error**, not a guess: a view that does not fit `ono-worker/view` is reported with the place.

## Not here yet

- Transcripts. They need the sync of phase 4.
- Deciding an approval. The contract has no message for it, so the inbox only shows where to answer.
- Where each tab was placed. The view has only the project's default.
- Push notifications.

## Tests

`test/viewer.test.mjs` runs the built bundle in jsdom against the built worker in `workerd`, with the simulated `onod` from
`ono-worker`'s tests, and with the browser's cross-origin rules. The others test one module each, with the clock and the network
in their hands. No test covers layout.
