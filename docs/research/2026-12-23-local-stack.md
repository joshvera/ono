# The whole stack on one machine, without Cloudflare

Measured on 2026-12-23 at `8fb3817`, on macOS (arm64), with `workerd` 1.20261217.1, `miniflare` 5.20261217.1, Node 24.11.1 and
Tailscale 1.106.5 (`Tailscale.app`). The probes were throwaway code outside the repository. No production code has changed.

**Recommendation:** run the existing `ono-worker` in plain `workerd serve`, with a config of our own and without Miniflare around it.
A small local entry Worker serves `ono-web` from the same origin. `ono local` installs it as a second LaunchAgent beside `onod`.
Tailscale is only the HTTPS front. Everyone signs in with a token. Zero-token sign-in through Tailscale works, but it would let agents
act as the person, so this note advises against it. Four [decisions](#decisions-for-josh) are open.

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
 browser, onod, MCP client on this machine          phone, laptop, another machine's onod
        | http://127.0.0.1:47800                           | https://<machine>.<tailnet>.ts.net
        |                                             tailscaled (TLS, tailnet only)
        +------------------------+-------------------------+
                                 | 127.0.0.1:47800
                          workerd (LaunchAgent, started by `ono local run`)
                          local entry: host names, ono-web's files
                          ono-worker: index.ts, Account  (unchanged)
                                 | SQLite in <state>/local/data
```

- **Local entry** (`packages/ono-worker/src/local.ts`): refuses unknown host names, answers `/api/*` and `/mcp` with the existing
  handler, and serves `ono-web`'s built files, which are embedded in the config. No file system is reachable over HTTP.
- **`ono-web` connects as it is, with a token typed in.** On an origin that it does not know it already offers that origin as the
  worker's address. But it also offers Cloudflare Access when the token is left empty, and its **Sign in** link would end at a bare 401 here.
  The local build needs a mode without Access.
- **CORS is not involved.** `index.ts` compares `Origin` with the request's own URL. Behind TLS that only matches if `workerd` is told
  `forwardedProtoHeader = "X-Forwarded-Proto"`: with it the probe got 200, without it 403 `forbidden_origin`. `WEB_ORIGIN` stays unset.
- **No outbound network** for the Worker. Only `CF_ACCESS` needs one, so the config allows none.
- **`ono local run` replaces itself with `workerd`.** It checks the port, reads the list of tokens, and passes only that and the host names,
  in an otherwise empty environment (`fromEnvironment`, probed). The config itself is a fixed file. Port and data directory are flags (probed).
- **Port 47800**, not 8787: that is `wrangler dev`'s default, which could then receive `onod`'s token while this server is down.

## Operating it

```sh
ono local install                      # tokens, LaunchAgent, and the link of this machine's onod. One sudo prompt
ono local status
ono local token add viewer phone       # a named token, shown once. Also: mcp <name>, host <host>. sudo
ono local token list | revoke <name>   # revoke: sudo
ono local tailscale                    # allows this machine's ts.net name, and prints the serve command
ono local run | restart | upgrade | remove
```

- **`install`** makes three tokens, starts the server, waits until it answers, and links `onod` to `http://127.0.0.1:47800`. It shows the
  `viewer` token and the `mcp` token once, the latter with the address for an agent's MCP configuration. If `onod` is linked to another worker
  it stops, unless `--replace-link` is given. A second `install` keeps the data and the tokens.
- **`remove`** stops the server, removes the link, and prints the command that ends `tailscale serve`. Otherwise `onod` and the tailnet would go
  on talking to whatever takes the port next. The data stays unless `--data` is given.
- **Where the files come from:** at first from a checkout, like `ono` itself. `pnpm --filter ono-worker build:local` makes one directory with
  `workerd`, the bundle, `ono-web` and a version, and `install --from <directory>` copies it to `<state>/local`. So a work computer needs Rust, Node
  and pnpm once. A release archive for each platform would remove that, together with the one that `ono` needs anyway.

**Making a token needs an administrator.** RFD 0001 says that a CLI cannot stand for the person, "because an agent can run a CLI". A command that
prints a `viewer` token would do just that. So the list of tokens is a file that only root can write, beside the approval of `ono link` and
checked in the same way, and every change to it goes through `sudo -k`. Changes need a restart, so the command says that open questions will be lost.

**Only hashes are stored.** The brief asked for tokens in files with mode 0600. Every agent runs as the same user, so 0600 does not keep a
`viewer` token from them, and with it an agent can answer its own question with one `curl`. The list holds SHA-256 hashes, as `ONO_ACCESS` does
now. A lost token is replaced, not looked up.

**What this does not stop.** `onod`'s own token is in `worker.json`, as today. An agent that reads it can pose as `onod`, whose messages may
include the answer to a question. An agent can also edit the plist, the program or the database. All of that is as in section 6 of the RFD.

**A token on a phone.** `ono-web` keeps its token per tab, so each new tab asks again. That is tiresome with 47 characters. The local build should
offer **Remember on this device** (`localStorage`), off by default: on a phone nobody else reads it, but on a machine with agents the browser's
profile is one more file that they can read.

**Another machine:** make a host token on the server, and give it to `ono link` there:

```sh
ssh -t server ono local token add host laptop   # asks for sudo there. Then paste it into:
pbpaste | ono link --worker https://<machine>.<tailnet>.ts.net --host laptop
```

`WorkerUrl` accepts this address as it is, and `onod` already trusts the system's root certificates. The server's own `onod` should stay
on `127.0.0.1`, so that it works while Tailscale is down. The approval names the address, so changing it means linking again.

## Tailscale

`tailscale serve --bg --https=443 http://127.0.0.1:47800` is all that it takes. Through `serve`, over plain HTTP in the probe, the API, the
view stream and `onod`'s WebSocket all worked. HTTPS itself was not run: the first certificate puts the machine's name into the public
Certificate Transparency logs for good, which is the owner's choice. `ono local tailscale` must say so before it prints the command.

What the identity headers are worth:

- `serve` removes `Tailscale-User-*` from what a caller sends and sets its own. It also replaces `X-Forwarded-For` with the caller's
  tailnet address (probed), and sets `X-Forwarded-Proto` to `https` behind TLS (read in 1.106.5's `serve.go`, not probed).
- Tagged devices and Funnel get no identity. Everyone else whom the tailnet's rules let in does, colleagues and people with whom the machine is
  shared included. They all reach the sign-in form as well, so on a company tailnet the token is what keeps them out.
- **Listening on loopback only is not enough.** It keeps other machines from forging the header, but agents are on this machine:
  - A local program can send the header straight to the port.
  - It need not even forge it. A plain `curl` from this machine to its own `ts.net` name arrived with the user's identity. The same goes
    for agents on every other machine that is signed in as that user.
  - A web page could do it too, by DNS rebinding, if host names were not checked.
- A Unix socket as a separate, trusted entrance does not work here: `Tailscale.app` answers `501 Not Implemented` on "sandboxed macOS builds".

So the header proves which *user's machine* asks, not that a *person* does. RFD 0001 (section 6) keeps exactly that line: an agent must not
approve its own request with the tools it is given.

**Advice: do not build it.** Limiting it to listed devices, on a port of its own, would stop honest requests through `serve`, but not a local
`curl` with two invented headers, and neither the login nor the device's address is a secret. To turn it on is to make every local program a
`viewer`. A token remembered on the phone gives nearly the same comfort without that. The config therefore removes the identity headers
on arrival (`injectRequestHeaders`, probed), so that no later code trusts them by accident.

## Invariants

1. The server listens on `127.0.0.1` only. There is no option for another address.
2. A request for a host name that is not listed is refused before anything else. This is what stops DNS rebinding.
3. `Tailscale-User-*` never decides anything, and is removed on arrival.
4. Only root can change the list of tokens. `ono local run` refuses a list that anyone else could have written.
5. `ono` writes no `viewer` or `mcp` token to disk, a log, an argument or an address. An MCP client has to store its own.
6. `ono link` keeps its administrator step, also for `127.0.0.1`.
7. The Durable Object's `uniqueKey` and the account's name never change. They name the database file, so a change looks like data loss.
8. No `workerd` opens the data of another version without a copy made first.
9. Funnel is never set up or suggested.

## Checklist

One PR each:

1. **Server.** `src/local.ts`, the fixed `config.capnp`, `build:local` with `workerd` pinned, and `ono-web`'s local mode. The black-box probe becomes
   a test: same origin behind TLS, unknown host names, a forged identity, persistence over `kill -9`, a stop with a stream open.
2. **`ono local`.** All commands above but `tailscale`. It shares the LaunchAgent code of `daemon.rs`, with `ExitTimeOut`, and the root-owned file of
   `link.rs`. `ono doctor` learns about it. Tests: the real `onod` against it, like `crates/ono/tests/cloud.rs`, a list that is not root's, an
   existing link, a port in use, an upgrade and the way back. Needs a security review, since it decides who counts as the person.
3. **Tailscale.** `ono local tailscale`, **Remember on this device**, and the README. By hand, once: HTTPS with a real certificate, a phone, and
   a second machine's `onod`.

Before it is recommended to anyone else: a week of real use with sleep and wake, and Linux. `ono-otp` does not change, so no Spock model does.

## Decisions for Josh

1. **Plain `workerd`** instead of Miniflare or Node, although its storage is labelled experimental? Recommended: yes, pinned, with a copy
   before each upgrade.
2. **No zero-token sign-in through Tailscale**, and a remembered token on the phone instead? Recommended: yes.
3. **`sudo` for every new token, and only hashes on disk**? Recommended: yes. Without it, any agent can make itself the person.
4. **Do you have an administrator password on the work computer?** `ono link` already needs one. Without it, `onod` cannot use any worker, a
   local one included, and the design needs another proof that a person asked.
