# The whole stack on one machine, without Cloudflare

Measured on 2026-12-23 at `8fb3817`, on macOS (arm64), with `workerd` 1.20261217.1, `miniflare` 5.20261217.1, Node 24.11.1, Rex
1.1.0-preview.2, Tailscale 1.106.5 (`Tailscale.app`), Chrome 159 and Firefox 147. The probes were throwaway code outside the repository.

**The setup:** `ono-worker`, `ono-web`, `onod` and Rex all run on the work computer, on `127.0.0.1`, with no Cloudflare account. From
elsewhere, Josh reaches it through the Rex server that his Tailscale already leads to, with `rex forward`.

**The design**, as [decided](#decisions) on the same day:

- The existing `ono-worker` runs in plain `workerd serve`, on `127.0.0.1` and `::1` only, with a config of our own and without Miniflare around it.
- A small local entry Worker serves `ono-web` from the same origin, so that one forwarded port carries everything.
- A person signs in with a passkey (Touch ID) on `http://localhost:<port>`. A new passkey is allowed once with `sudo` on the work computer.
- `ono local init` and `ono local up` set it up as a second LaunchAgent beside `onod`.

All of it is built ([how to set it up](../../README.md#or-keep-everything-on-one-machine-without-cloudflare)). What is left is in the [checklist](#checklist).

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
   | http://localhost:47800                 | http://127.0.0.1:47800
 rex forward  ==== Rex over Tailscale ====  Rex server
                                            |   | connects to 127.0.0.1:47800
                                            +---+
                                              |
                                  workerd (LaunchAgent, started by `ono local run`)
                                  local entry: host names, passkeys, ono-web's files
                                  ono-worker: index.ts, Account  (unchanged)
                                              | SQLite in <state>/local/data
```

| Path | Answered by | Role |
|---|---|---|
| `/mcp` | `ono-worker` | `mcp`, `viewer` |
| `/api/hosts/<host>/ws` | `ono-worker` | `host` |
| `/api/signin/options`, `/api/signin`, `/api/signout` | the local entry | none |
| every other `/api/*` | `ono-worker` | `viewer` |
| `/`, `/assets/*`, and the app's routes | the local entry, with `ono-web`'s files | none |

- **Local entry** (`packages/ono-worker/src/local.ts`): refuses unknown host names, signs people in, passes `/api/*` and `/mcp` to the existing
  handler, and serves `ono-web`'s built files, which are embedded in the config. No file system is reachable over HTTP.
- **One origin for people: `localhost`.** A page load on `127.0.0.1` is sent on to `localhost` with the same port, because passkeys do not work on
  an IP address. `onod` and MCP clients go on using `127.0.0.1`.
- **Host names, with any port.** Only `localhost` and `127.0.0.1` are accepted. Through a forward the browser sends the forward's port, not the
  server's, so a check of name and port refused it (421 in the probe). The name alone is what stops DNS rebinding.
- **`ono-web` already offers its own origin** as the worker's address, whatever the port. What it says about Cloudflare Access is wrong here, so
  the local build needs a mode without it.
- **CORS is not involved.** The entry compares `Origin` with the request's own URL, and through a forward both have the same host and port.
  `WEB_ORIGIN` stays unset, and every other origin gets 403.
- **No outbound network** for the Worker. Only `CF_ACCESS` needs one, so the config allows none.
- **`ono local run` replaces itself with `workerd`.** It reads the lists of tokens and passkeys, and passes only those,
  in an otherwise empty environment (`fromEnvironment`, probed). The config itself is a fixed file. Port and data directory are flags (probed).
- **Port 47800**, not 8787: that is `wrangler dev`'s default, which could then receive `onod`'s token while this server is down.

## Operating it

```sh
ono local init --from <directory> --host <name>   # files, tokens, and the link of this machine's onod. One sudo prompt
ono local up | down | status       # the LaunchAgent. up also at every login
ono local allow <name> <passkey>   # lets a passkey in: <port>:<alg>:<id>:<public key>. The page shows this line. sudo
ono local token <name>             # another token for agents, shown once. sudo
ono local revoke <name>            # a passkey or a token. sudo
ono local run                      # what the LaunchAgent runs
```

| Who | Proves it with | Made by | Secret kept in |
|---|---|---|---|
| `host` | a token | `init`, which passes it straight to the link | `worker.json`, 0600, as today |
| `mcp` | a token | `init`, shown once with the address for an agent's MCP configuration | that configuration |
| `viewer` | a passkey | the person's browser | the device or its password manager, behind Touch ID |

- **`init`** checks both addresses of the port, and links `onod` to `http://127.0.0.1:47800`. If this machine is linked to another worker it stops, unless
  `--replace-link` is given. It looks at the approval as well, which counts for every state directory of the user. A second `init` keeps the data, the
  tokens and the passkeys, and asks for no password if nothing changes for anyone.
- **`up`** waits until the server answers. If it does already, `up` leaves it alone.
- **`down`** keeps the data and the link. So `onod` goes on offering its token to whatever takes the port. A program of this user could read that token
  anyway, but one of another user could not. `ono link --remove` ends it.
- **The lists** are one file, `/etc/ono-sendai/<uid>.local.json`, with the port, the hashes of the tokens, and the passkeys. A passkey's line that was not
  copied whole is refused before the password. Only the worker can tell whether a whole key is a good one. So `allow` waits until the restarted server
  offers it, and otherwise says how to take it back.
- **Upgrade:** `init --from` with a new build. With another version of `workerd` it copies the data first, with the server stopped.
- **Where the files come from:** at first from a checkout, like `ono` itself. `pnpm --filter ono-worker build:local` makes one directory with
  `workerd`, the bundle, `ono-web` and a version, and `init --from <directory>` copies it to `<state>/local/program`. So a work computer needs Rust, Node
  and pnpm once. A release archive for each platform would remove that, together with the one that `ono` needs anyway.

### Signing in with a passkey

A `viewer` stands for the person, so what proves one must not pass through anything that an agent can read. That rules out files with mode 0600,
and also terminals: agents run as the same user in the same Rex server, and `rex capture` prints any terminal's screen and scrollback. With a
passkey there is nothing to read. The private key stays with the person's device, and each sign-in needs the person there.

**Once for each browser:**

1. `ono-web` makes a passkey on `http://localhost:<port>` and shows one line to copy: `ono local allow <name> <port>:<alg>:<id>:<public key>`. The port stands for the
   page's origin, which is always on `localhost`. None of it is secret. The page keeps the line over a reload, since a browser gives the public key only once.
2. The person runs it in a tab on the work computer and enters the administrator's password. The server restarts with the new list.
3. The page asks `/api/signin/options` until its passkey is on the list.

**After that**, one tap: the page gets a challenge, the browser signs it, and the worker answers with a session of 12 hours.

**No CBOR is needed.** A browser's `getPublicKey()` returns the key as SubjectPublicKeyInfo, which Web Crypto imports as it is, and
`getPublicKeyAlgorithm()` says which kind it is. An attestation would prove nothing here, since `sudo` decides who is let in. An assertion is a JSON text, 37 or more plain
bytes, and a signature. Only ES256's has to be rewritten, from ASN.1 to two numbers of 32 bytes.

Probed with virtual authenticators, on plain HTTP:

| | Chrome 159 | Firefox 147 |
|---|---|---|
| Make and use a passkey with RP ID `localhost` on `http://localhost:<port>` | ES256 and RS256 | ES256; its test authenticator has no RS256 |
| The same on `http://127.0.0.1:<port>`, with any RP ID | `SecurityError` | `SecurityError` |
| A page on **another port** of `localhost` uses the same passkey | **works**, and signs its own port | **works**, and signs its own port |
| A server on another port gets an `HttpOnly; SameSite=Lax` cookie | **yes** | **yes** |
| That page reads the first one's `localStorage` | no | no |
| Other programs hold `127.0.0.1` and `::1` on one port. Who answers for `localhost`? | **`::1`** | `127.0.0.1` |

Safari was not probed: remote automation is off on this machine. Neither was a real Touch ID sensor.

Agents run development servers on `localhost` all the time, and the person opens them. So what the table says about other ports decides three things:

- **The allowed origin is part of each entry**, port included. It must not come from the request: whoever relays an assertion signed on port 3000 can
  also write port 3000 into `Host` and `Origin`.
- **A cookie alone is not a session.** It would reach whatever listens on the other port, `HttpOnly` or not. So a session has two halves: the cookie, which no script can
  read, and a key, which the page keeps in its own storage and sends in the header `ono-session-key`. In Chrome, a server on another port did get the
  cookie, and got 401 with it.
- **The cookie's name has the port in it.** Otherwise two workers forwarded to the same machine would end each other's sessions.

The secret that signs challenges and sessions is random and exists only in the memory of `workerd`. Not in its environment, which another program of the same
user can read. So a restart ends every session, and the next tap starts a new one. A challenge lasts five minutes and works once.

**The server holds both addresses of `localhost`.** With `127.0.0.1` alone, any program of the same user could listen on `::1` with the same port. Chrome on the work
computer would go there first, and that program could serve the page with the right origin and pass a sign-in on, while the server runs on undisturbed. `workerd` does not
start unless it gets both (probed), so such a program now shows as a server that is down. Each socket has its own `-s` flag, and one that is not named stays on 47800,
so `ono local run` has to give both. A computer without IPv6 on its loopback interface cannot run this config.

`rex forward` listens on `127.0.0.1` only. On the personal machine the other address stays open to programs there, which are not the agents that this is about.

**Every change needs an administrator.** RFD 0001 says that a CLI cannot stand for the person, "because an agent can run a CLI". So the lists of
tokens and passkeys are files that only root can write, beside the approval of `ono link` and checked in the same way, and each change goes through `sudo -k`.
A change restarts the server, so the command first says that open questions will be lost. Where `sudo` asks for no password, none of this protects
anything, as the RFD says of `ono link`: an agent could let itself in. `init`, `allow` and `token` therefore refuse if `sudo -k -n /usr/bin/true` succeeds.
The person also has to compare: an agent can show a line of its own to copy.

**What this does not stop.** `onod`'s own token is in `worker.json`, as today. An agent that reads it can pose as `onod`, whose messages may
include the answer to a question. An agent can also edit the plist, the program or the database, or end the server and listen on its port, and
then pass on a sign-in and use the session that comes back. All of that is deliberate tampering, which section 6 of the RFD does not claim to stop.

## From another machine, through Rex

```sh
rex -S work forward open --port 47800 http://127.0.0.1:47800    # on the personal machine. Opens http://localhost:47800
```

`rex forward` listens on `127.0.0.1` of the personal machine, and the Rex server connects to the port on the work computer. The work computer
opens no port to any network, and needs no `tailscale serve`, no certificate and no public name.

Probed with a private Rex server on one machine, `workerd` behind it, and a forward on another port than the server's:

- The page, the API, the view stream and `onod`'s WebSocket all worked. Another origin got 403, no token 401, and an unknown host name 421.
- In headless Chrome, before there were passkeys, an open page was live again without a reload after `kill -9` of the server and a new start.
- With what `build:local` makes, in headless Chrome: a page on `127.0.0.1` moved to `localhost`, made a passkey, and signed in with it once it was listed.
  The session survived a reload, and ended with `kill -9` of the server. The next tap started a new one.
- Rex adds no header about the caller. The worker sees an ordinary local request, so only the token or the session decides.

Not probed: the same over Tailscale between two machines. Rex's help says that a forward reconnects after a lost connection and that open TCP
connections are reset, which is the case that `ono-web` handles above.

- **Always name the port.** It is part of the origin. A passkey is allowed for one port, so on a free one, Rex's default, nobody
  could sign in. If the personal machine has its own `ono local`, use another fixed port, such as 47801, and make the passkey there.
- **Which Rex server:** any on the work computer that Josh's Tailscale already reaches. It only has to connect to a local port. To see the agents'
  tabs as well, it has to be the one that `onod` uses. Without Axo there, that can be the default one (`ono daemon install --default-rex`). A private
  one, as in the README, listens only on a socket and needs `--extra-listen` with a `tailnet` address. A forward is a block in a session, and `onod`
  has not been tested beside one.
- **Who gets in:** by default Rex admits only the owner of the Tailscale node. Whoever gets that far has a shell as this user anyway, so the forward
  adds no reach. They still need the passkey to decide as the person.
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
  machine asks, not that a person does. The worker reads none of these headers.
- A Unix socket as a trusted entrance is refused by `Tailscale.app` (`501 Not Implemented` on "sandboxed macOS builds").

## Invariants

1. The server listens on `127.0.0.1` and `::1` with the same port, and on nothing else. Without both it does not start.
2. A request for any host name but `localhost` or `127.0.0.1` is refused before anything else.
3. Only a listed token, or a session with both its halves, says who is calling. No other header does.
4. Only root can change the lists of tokens and passkeys. `ono local run` refuses a list that anyone else could have written.
5. A passkey is good for the one origin in its entry, port included, and so is its session. An assertion is good for one sign-in.
6. The secret behind sessions never leaves the memory of `workerd`.
7. `ono` shows an `mcp` token once and stores it nowhere. It never makes a `viewer` token.
8. `ono link` keeps its administrator step, also for `127.0.0.1`.
9. The Durable Object's `uniqueKey` and the account's name never change. They name the database file, so a change looks like data loss.
10. No `workerd` opens the data of another version without a copy made first.

## Checklist

One PR each:

1. **Server** (built). `src/local.ts`, `src/passkeys.ts`, `src/sessions.ts`, the fixed `config.capnp`, and `build:local` with `workerd` pinned. Tests run
   what it makes.
2. **`ono-web`'s local mode** (built). A start page of its own, which only `build:local` bundles. It makes a passkey (with a random `user.id`, or another app on
   `localhost` could replace it), shows the line to copy, waits, signs in and out, and keeps the session's key in `localStorage`, which all tabs share like the cookie.
   By hand, still to do: Touch ID in Chrome and Safari.
3. **`ono local`** (built). It shares the LaunchAgent code with `ono daemon`, and the root-owned files with `ono link`. `ono doctor` checks it. Tests: the real server
   and the real `onod`, a list that is not root's, an existing link, a port in use on `127.0.0.1` or `::1`, `sudo` without a password, an upgrade and the way back.
   In them, a child process stands in for launchd and this user for root. Needs a security review, since it decides who counts as the person.
4. **A trial by hand** (the README is written): `init` and `up` with the real `sudo` on the work computer, `rex forward` over Tailscale from the personal
   machine, let a passkey in, a dropped connection, and `onod` beside a forward in the same Rex server.

Before it is recommended to anyone else: a week of real use with sleep and wake, and Linux. `ono-otp` does not change, so no Spock model does.
A second machine's `onod` is left out, since everything runs on one. `WorkerUrl` accepts only `https` or a loopback address, so it too would come
through a forward.

## Decisions

Decided by Josh on 2026-12-23:

1. **Plain `workerd`**, although its storage is labelled experimental: pinned, with a copy before each upgrade.
2. **He is an administrator on the work computer, and `sudo` asks for a password there.** So `sudo` can stand for the person.
3. **Passkeys for the person**, instead of a token or its hash to copy. `host` and `mcp` keep their tokens.
4. **`localhost` in the browser.** The server was to listen on `127.0.0.1` only. After the review of the server on 2026-12-24 it listens on `::1` as well, see
   [Signing in with a passkey](#signing-in-with-a-passkey).
