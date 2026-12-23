# The whole stack on one machine, without Cloudflare

Measured on 2026-12-23 at `8fb3817`, on macOS (arm64), with `workerd` 1.20261217.1, `miniflare` 5.20261217.1, Node 24.11.1, Rex
1.1.0-preview.2 and Tailscale 1.106.5 (`Tailscale.app`). The probes were throwaway code outside the repository. No production code has changed.

**The setup:** `ono-worker`, `ono-web`, `onod` and Rex all run on the work computer, on `127.0.0.1`, with no Cloudflare account. From
elsewhere, Josh reaches it through the Rex server that his Tailscale already leads to, with `rex forward`.

**Recommendation:**

- Run the existing `ono-worker` in plain `workerd serve`, with a config of our own and without Miniflare around it.
- A small local entry Worker serves `ono-web` from the same origin, so that one forwarded port carries everything.
- `ono local install` sets it up as a second LaunchAgent beside `onod`.
- A browser makes its own `viewer` token, and a person allows it once with `sudo` on the work computer.

Three [decisions](#decisions-for-josh) are open.

## Options

One black-box probe ran against all three: the unmodified `Account` class, the simulated `onod` from `ono-worker`'s tests over a real
WebSocket, MCP calls, the view stream, 900 events, 25 idle seconds, then SIGTERM, a restart and `kill -9`.

| | 1a. Miniflare | **1b. Plain `workerd`** | 2. Node |
|---|---|---|---|
| Durable Object, SQLite, sockets, alarms | `workerd`'s | `workerd`'s | ours: a shim of about 60 lines was enough for the probe |
| Same runtime as production and the tests | yes | yes | no |
| Processes | Node and `workerd` | one | one |
| Memory idle, then after the load | 211 MB, 279 MB | **42 MB, 77 MB** | 61 MB, 103 MB |
| CPU over 25 idle seconds, host connected | none measurable | none measurable | 0.04 s |
| State after SIGTERM and after `kill -9` | kept | kept | kept |
| Push on the same socket after idling | yes | yes | yes |
| SIGTERM with connections open | exits in 0.3 s | **never exits**, see below | exits in 0.6 s |
| `kill -9` of the main process | **leaves `workerd` behind, still serving the port** | nothing left | nothing left |
| Developer endpoints in front of our code | yes, see below | none | none |
| Storage format | as 1b | labelled experimental, see below | ours, on SQLite |
| Installed size | `workerd` and about 30 MB more | 149 MB, one binary | Node, and `ws` as a new dependency |

The machine was heavily loaded (load average about 140), so the probe's latencies say nothing and are left out. All three were
fast enough for one person.

### Why not Miniflare

It is a development server, and its front door behaves like one. In 5.20261217.1:

- A client can choose the URL that the Worker sees with the header `MF-Original-URL`. In the probe it walked past a check of the
  host name that plain `workerd` enforced.
- `MF-Route-Override` picks a Worker by name, `/cdn-cgi/local/platform-proxy` is always routed (behind a secret), and an exception
  in the front Worker answers with its stack trace.
- By default it fetches `workers.cloudflare.com/cf.json` at start and caches the answer. This can be turned off.
- An orphan that holds the port and the database is the worst case under launchd, which would start a second one beside it.

It stays right for the tests, which need its hooks for eviction and storage.

### Why not Node

It is closer than expected, and the fallback if `workerd` ever becomes a problem. But the shim would own what `ono-worker` relies on
most: "an input is stored whole, then its effects go out", alarms that survive a crash, and sockets with attachments. Every change to
`account.ts` would have to hold on two runtimes, and the test suite only proves one. It also has to replace the global `Response`,
since Node's refuses status 101. `node:sqlite` warns that it is experimental in 24.11.1 and is a release candidate from 24.15.

### What plain `workerd` needs from us

- **A stop that ends.** On SIGTERM it drains, with no deadline. `onod`'s socket and an open `ono-web` never finish, so it was still running
  after more than two minutes. A second SIGTERM did not help. SIGINT ends it at once. Under launchd, `ExitTimeOut` 2 made `bootout`
  take 2.1 s and `kickstart -k` 2.4 s, both with a stream open. For systemd: `KillSignal=SIGINT`. The worker is built for an abrupt
  stop: every host is offline until it reconnects, and requests are sent again. **Open questions are the exception.** They are not
  stored (`questions.ts`), so any restart drops them, as a deploy does today.
- **Patience after a crash.** launchd starts a job at most every 10 s. After `kill -9` it took 9 s, and a restart right after a start 10 s.
  `onod` retries by itself.
- **Care with upgrades.** `workerd.capnp` marks `localDisk`, where the objects are stored, "EXPERIMENTAL; SUBJECT TO BACKWARDS-INCOMPATIBLE
  CHANGE". Miniflare stores them the same way. This version opened databases written by 1.20260101.0 and 1.20260601.1 and kept
  their data. The way back is not safe: 1.20260601.1 then refused to start (`table _cf_ALARM has 3 columns`). So the version is pinned
  exactly, and an upgrade copies the data first, with the server stopped. Going back means restoring that copy.
- **A clean environment.** Without `tracing` in its config, `workerd` takes trace settings from variables such as
  `OTEL_EXPORTER_OTLP_ENDPOINT`, and would send traces there.
- **The binary itself.** `node_modules/.bin/workerd` is a Node script. The LaunchAgent must name the platform's binary, copied out of
  `node_modules`, so that deleting a worktree does not break it.

Also checked: an alarm set before `kill -9` fired after the restart without any request. 43,546 reads in two minutes had no error, and
memory levelled off between 113 and 133 MB. **Not checked:** days of running, sleep and wake, a power cut, and Linux.

## Shape

```
 personal machine                         work computer
 browser                                  onod, MCP clients
   | http://127.0.0.1:47800                 | http://127.0.0.1:47800
 rex forward  ==== Rex over Tailscale ====  Rex server
                                            |   | connects to 127.0.0.1:47800
                                            +---+
                                              |
                                  workerd (LaunchAgent, started by `ono local run`)
                                  local entry: host names, ono-web's files
                                  ono-worker: index.ts, Account  (unchanged)
                                              | SQLite in <state>/local/data
```

| Path on `127.0.0.1:47800` | Answered by | Role |
|---|---|---|
| `/mcp` | `ono-worker` | `mcp`, `viewer` |
| `/api/hosts/<host>/ws` | `ono-worker` | `host` |
| every other `/api/*` | `ono-worker` | `viewer` |
| `/`, `/assets/*`, and the app's routes | the local entry, with `ono-web`'s files | none |

- **Local entry** (`packages/ono-worker/src/local.ts`): refuses unknown host names, passes `/api/*` and `/mcp` to the existing
  handler, and serves `ono-web`'s built files, which are embedded in the config. No file system is reachable over HTTP.
- **One origin.** A page load on `localhost` is sent on to `127.0.0.1` with the same port (probed), since a browser keeps its token per origin and
  the two names are different ones. It is also the only address that the server listens on.
- **Host names, with any port.** Only `localhost` and `127.0.0.1` are accepted. Through a forward the browser sends the forward's port, not the
  server's, so a check of name and port refused it (421 in the probe). The name alone is what stops DNS rebinding.
- **`ono-web` already offers its own origin** as the worker's address, whatever the port. What it says about Cloudflare Access is wrong here, so
  the local build needs a mode without it.
- **CORS is not involved.** `index.ts` compares `Origin` with the request's own URL, and through a forward both have the same host and port.
  `WEB_ORIGIN` stays unset, and every other origin gets 403.
- **No outbound network** for the Worker. Only `CF_ACCESS` needs one, so the config allows none.
- **`ono local run` replaces itself with `workerd`.** It checks the port, reads the list of tokens, and passes only that and the host names,
  in an otherwise empty environment (`fromEnvironment`, probed). The config itself is a fixed file. Port and data directory are flags (probed).
- **Port 47800**, not 8787: that is `wrangler dev`'s default, which could then receive `onod`'s token while this server is down.

## Operating it

```sh
ono local install                      # LaunchAgent, tokens, and the link of this machine's onod. One sudo prompt
ono local status
ono local allow viewer <name> <hash>   # lets a browser in: the page shows this line. sudo
ono local token mcp <name>             # another token for agents, shown once. sudo
ono local list | revoke <name>         # revoke: sudo
ono local run | restart | upgrade | remove
```

| Token | Made by | Secret kept in |
|---|---|---|
| `host` | `install`, which passes it straight to the link | `worker.json`, 0600, as today |
| `mcp` | `install`, shown once with the address for an agent's MCP configuration | that configuration |
| `viewer` | the browser itself | that browser |

- **`install`** starts the server, waits until it answers, and links `onod` to `http://127.0.0.1:47800`. If `onod` is linked to another worker it
  stops, unless `--replace-link` is given. A second `install` keeps the data and the tokens.
- **`remove`** stops the server and removes the link, so that `onod` does not go on talking to whatever takes the port next. The data stays unless
  `--data` is given.
- **Where the files come from:** at first from a checkout, like `ono` itself. `pnpm --filter ono-worker build:local` makes one directory with
  `workerd`, the bundle, `ono-web` and a version, and `install --from <directory>` copies it to `<state>/local`. So a work computer needs Rust, Node
  and pnpm once. A release archive for each platform would remove that, together with the one that `ono` needs anyway.

### Letting a browser in

A `viewer` token stands for the person, so it must not pass through anything that an agent can read. That rules out more than files with mode 0600.
Agents run as the same user in the same Rex server, and `rex capture` prints any terminal's screen and scrollback. A token that a command
shows in a tab is a token that they can have. So the secret never leaves the browser:

1. `ono-web` makes a random token, keeps it, and shows one line to copy: `ono local allow viewer <name> <sha256>`.
2. The person runs it in a tab on the work computer and enters the administrator's password. The hash is no secret.
3. The page keeps trying, and is live as soon as the server is back.

This changes a rule of `ono-web`: today a 401 ends the connection for good and deletes the token. A new token has to be kept and tried again
until it is first accepted. After that a 401 means "revoked", and the old rule holds.

**Where the browser keeps it.** By default in `sessionStorage`, as today, so a new tab has to be let in again. **Remember on this device** uses
`localStorage`, and is meant for the personal machine: that browser then simply works until its name is revoked. The choice says what it costs. Where
agents run, they can read the browser's profile. **So do not remember it in a browser on the work computer.** Use the page from the personal machine.

This flow is a design and has not been probed. Signing in with a token has.

**Every change needs an administrator.** RFD 0001 says that a CLI cannot stand for the person, "because an agent can run a CLI". So the list of hashes
is a file that only root can write, beside the approval of `ono link` and checked in the same way, and each change goes through `sudo -k`.
A change restarts the server, so the command first says that open questions will be lost. Where `sudo` asks for no password, none of this protects
anything, as the RFD says of `ono link`: an agent could let itself in. `install` and `allow` therefore refuse if `sudo -k -n /usr/bin/true` succeeds.

**What this does not stop.** `onod`'s own token is in `worker.json`, as today. An agent that reads it can pose as `onod`, whose messages may
include the answer to a question. An agent can also edit the plist, the program or the database, or end the server and listen on its port, and
then receive whatever token a browser sends. All of that is deliberate tampering, which section 6 of the RFD does not claim to stop.

## From another machine, through Rex

```sh
rex -S work forward open --port 47800 http://127.0.0.1:47800    # on the personal machine. Opens the page
```

`rex forward` listens on `127.0.0.1` of the personal machine, and the Rex server connects to the port on the work computer. The work computer
opens no port to any network, and needs no `tailscale serve`, no certificate and no public name.

Probed with a private Rex server on one machine, `workerd` behind it, and a forward on another port than the server's:

- The page, the API, the view stream and `onod`'s WebSocket all worked. Another origin got 403, no token 401, and an unknown host name 421.
- In headless Chrome, with the command above, the page moved to `127.0.0.1`, the form offered the forwarded address, a `viewer` token signed
  in, and the projects appeared. After `kill -9` of the server and a new start, an open page was live again without a reload.
- Rex adds no header about the caller. The worker sees an ordinary local request, so the token alone decides.

Not probed: the same over Tailscale between two machines. Rex's help says that a forward reconnects after a lost connection and that open TCP
connections are reset, which is the case that `ono-web` handles above.

- **Always name the port.** It is part of the origin. On a free port, Rex's default, a remembered token would not be found. If
  the personal machine has its own `ono local`, use another fixed port, such as 47801.
- **Which Rex server:** any on the work computer that Josh's Tailscale already reaches. It only has to connect to a local port. To see the agents'
  tabs as well, it has to be the one that `onod` uses. Without Axo there, that can be the default one (`ono daemon install --default-rex`). A private
  one, as in the README, listens only on a socket and needs `--extra-listen` with a `tailnet` address. A forward is a block in a session, and `onod`
  has not been tested beside one.
- **Who gets in:** by default Rex admits only the owner of the Tailscale node. Whoever gets that far has a shell as this user anyway, so the forward
  adds no reach. They still need a `viewer` token to decide as the person.
- **`rex open http://localhost:47800`** in a tab on the work computer opens the page on the machine with the Rex app, and forwards the port first. It
  needs the app's Remote Control, and its choice of port is not documented, so the command above is the one to rely on. Not probed.

## Not needed: `tailscale serve`

It works in front of the same server, but would be a second way in, with a public certificate, that this setup does not use. What was learned,
in case it comes up again:

- Over plain HTTP in the probe, the API, the stream and the WebSocket all worked. With TLS, the config also needs
  `forwardedProtoHeader = "X-Forwarded-Proto"` and the `ts.net` name in the list of hosts. HTTPS itself was not run, since the first certificate
  puts the machine's name into public logs for good.
- **Its identity headers must not sign anyone in.** `serve` removes forged ones from outside, but agents are inside: a plain `curl` from this machine to
  its own `ts.net` name arrived with the user's identity, and a local program can send the header straight to the port. It proves which user's
  machine asks, not that a person does. The config removes these headers on arrival (`injectRequestHeaders`, probed).
- A Unix socket as a trusted entrance is refused by `Tailscale.app` (`501 Not Implemented` on "sandboxed macOS builds").

## Invariants

1. The server listens on `127.0.0.1` only. There is no option for another address.
2. A request for any host name but `localhost` or `127.0.0.1` is refused before anything else.
3. No header but `Authorization` says who is calling. `Tailscale-User-*` is removed on arrival.
4. Only root can change the list of hashes. `ono local run` refuses a list that anyone else could have written.
5. `ono` never sees a `viewer` token, only its hash. It shows an `mcp` token once and stores it nowhere.
6. `ono link` keeps its administrator step, also for `127.0.0.1`.
7. The Durable Object's `uniqueKey` and the account's name never change. They name the database file, so a change looks like data loss.
8. No `workerd` opens the data of another version without a copy made first.

## Checklist

One PR each:

1. **Server.** `src/local.ts`, the fixed `config.capnp`, and `build:local` with `workerd` pinned. The black-box probe becomes a test: same origin on
   another port than the server's, unknown host names, a forged identity, persistence over `kill -9`, a stop with a stream open.
2. **`ono-web`'s local mode.** No Cloudflare Access, a token made in the browser, the line to copy, **Remember on this device**, and waiting to be let
   in. Its README's rule about forgetting a refused token changes. Tests: not yet allowed, allowed, revoked.
3. **`ono local`.** All commands above. It shares the LaunchAgent code of `daemon.rs`, with `ExitTimeOut`, and the root-owned file of `link.rs`.
   `ono doctor` learns about it. Tests: the real `onod` against it, like `crates/ono/tests/cloud.rs`, a list that is not root's, an existing link,
   a port in use, `sudo` without a password, an upgrade and the way back. Needs a security review, since it decides who counts as the person.
4. **README, and a trial by hand:** install on the work computer, `rex forward` over Tailscale from the personal machine, let the browser in, a
   dropped connection, and `onod` beside a forward in the same Rex server.

Before it is recommended to anyone else: a week of real use with sleep and wake, and Linux. `ono-otp` does not change, so no Spock model does.
A second machine's `onod` is left out, since everything runs on one. `WorkerUrl` accepts only `https` or a loopback address, so it too would come
through a forward.

## Decisions for Josh

1. **Plain `workerd`** instead of Miniflare or Node, although its storage is labelled experimental? Recommended: yes, pinned, with a copy
   before each upgrade.
2. **Browsers make their own token, and `sudo` lets each one in**, instead of three tokens in files? Recommended: yes. Any agent on the work computer
   could read a `viewer` token from a file or a tab, and then settle deliveries, clear tabs and answer questions as the person. For questions
   alone `worker.json` leaves a way today, which this does not close.
3. **Are you an administrator on the work computer, and does `sudo` ask for a password there?** `ono link` already needs the first. Without
   it, `onod` cannot use any worker, a local one included. Without the second, the step proves nothing. Either way the design would need another
   proof that a person asked.
