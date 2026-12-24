# ono-sendai

Run coding agents in terminal tabs you own, and let them supervise each other.

> Status: early. `ono` and `onod` run agents on one machine, on a Rex server of their own, and `ono link`
> connects them to an `ono-worker`. None is deployed yet, and [Axo](https://github.com/leostera/axo) stays the working system until cutover.

## The pieces

| Piece | Runs | Does |
|---|---|---|
| `ono` / `onod` | your machine | Opens agents in [Rex](docs/rfds/RFD0001-ono-sendai-architecture.md#2-ono-and-onod-the-host) tabs, reports when each is ready, working, blocked or ended, and types a prompt only when the agent can take it. |
| `ono-worker` | Cloudflare | Owns projects, the orchestrator role, supervision and the one durable mailbox. Speaks the Managed Agents MCP. |
| `ono-web`, `ono-ios` | browser, phone | Read transcripts and answer approvals. Deployed separately. |

A tab is a session: close the tab and the session ends. A project's mail belongs to its orchestrator
*role*, so closing the orchestrator's tab loses nothing; the next orchestrator gets it.

An orchestrator hears when a worker is done, blocked, failed or has been silent for 30 minutes (`silentAfterMinutes` of the project). With
`projects_timer_set` it leaves a message to its role for later, which the next orchestrator gets if the role has changed hands. `projects_timer_cancel`
takes it back.

## Read

- [RFD 0001: architecture](docs/rfds/RFD0001-ono-sendai-architecture.md), with the `Axo.app` triage
- [Implementation checklist](docs/rfds/RFD0001-implementation-checklist.md): what moves from Axo, in what order
- [RFD 0002: quieter supervision, and choosing a model](docs/rfds/RFD0002-supervision-and-model-selection.md), with its [checklist](docs/rfds/RFD0002-implementation-checklist.md)
- [RFD 0003: adopting a tab, and one name for an agent and its tab](docs/rfds/RFD0003-tab-adoption-and-rename-sync.md), with its [checklist](docs/rfds/RFD0003-implementation-checklist.md)
- [RFD 0004: one wake for many workers](docs/rfds/RFD0004-wake-batching.md)
- [RFD 0005: silent workers, and a timer for the orchestrator role](docs/rfds/RFD0005-role-timer-and-silence.md), with its [checklist](docs/rfds/RFD0005-implementation-checklist.md)
- [RFD 0006: notices for the orchestrator role, from outside](docs/rfds/RFD0006-role-notices.md), a draft of which nothing is built
- [`specs/ono-otp.spock`](specs/ono-otp.spock), [`specs/delivery.spock`](specs/delivery.spock),
  [`specs/stop.spock`](specs/stop.spock), [`specs/composer.spock`](specs/composer.spock),
  [`specs/subagents.spock`](specs/subagents.spock), [`specs/closing.spock`](specs/closing.spock),
  [`specs/cancel.spock`](specs/cancel.spock), [`specs/holds.spock`](specs/holds.spock), [`specs/open.spock`](specs/open.spock),
  [`specs/placement.spock`](specs/placement.spock), [`specs/assignment.spock`](specs/assignment.spock),
  [`specs/supervision-v2.spock`](specs/supervision-v2.spock), [`specs/adoption-and-rename.spock`](specs/adoption-and-rename.spock),
  [`specs/wake-batching.spock`](specs/wake-batching.spock), [`specs/role-timer.spock`](specs/role-timer.spock) and [`specs/history.spock`](specs/history.spock)

## Try `ono` beside Axo

`ono` refuses the default Rex server and the default configuration directories, which Axo uses. Give
it its own:

```sh
cargo build --workspace
mkdir -m 700 /tmp/ono-rex
rex server run --restore=false --state-dir /tmp/ono-rex --listen unix:///tmp/ono-rex/rex.sock &
target/debug/ono daemon run --rex unix:///tmp/ono-rex/rex.sock &
target/debug/ono hooks install --harness claude --config-dir ~/ono-claude
target/debug/ono doctor
target/debug/ono open --harness claude "Say hello"
```

`rex -S unix:///tmp/ono-rex/rex.sock` shows its tabs. `crates/ono/tests/first_idle.rs` tests the real
harnesses and is ignored by default. It says what it needs.

## Trust a repository

Claude Code, Codex and `agy` ask about each folder that they have not seen, and so about every new
worktree. Trust the repository instead:

```sh
target/debug/ono trust add ~/github/ono-sendai
```

An agent that `ono` starts in it, or in a linked worktree of it anywhere, then finds its folder marked
as trusted in the harness's own settings. Any other folder is still asked about. `ono trust remove`
stops this for later launches and leaves the marks that are there.

After an upgrade from an `ono` without `trust`, run `ono daemon restart` first. An older `onod` cannot
read a configuration with trusted folders in it and refuses what the worker asks it to open.

## Link a machine to a worker

[`packages/ono-worker`](packages/ono-worker/README.md) says how to make a token and give the worker its hash.
The token goes in on stdin, so that no history or process list has it:

```sh
pnpm --silent --filter ono-worker token vera host mac | target/debug/ono link --worker https://ono-worker.example.workers.dev --host mac
target/debug/ono daemon status
```

`ono link` asks for an administrator's password, because an agent could run it too. With `--no-sudo` it
prints the command for an administrator instead. `onod` connects only once that has been run.

`ono-web` and `agents_history` show what was said in a session only after a person has
[allowed it on that machine](packages/ono-worker/README.md#transcripts). It is off by default.

### Or keep everything on one machine, without Cloudflare

`ono local` runs the worker and `ono-web` beside `onod`, and needs no account anywhere. The server listens on this machine only.
[How it works, and what it does not protect against](docs/research/2026-12-23-local-stack.md).

On the computer where the agents run, which needs Rust, Node and pnpm:

```sh
cargo install --path crates/ono              # so that the line that the page shows works as it is
pnpm install
pnpm --filter ono-worker build:local         # packages/ono-worker/dist/local
ono daemon install --rex SOCKET              # if onod does not run yet, see above
ono local init --from packages/ono-worker/dist/local --host work
ono local up                                 # now and at every login. macOS only; elsewhere let your own service manager run `ono local run`
ono doctor
```

`init` asks for an administrator's password, links `onod` to the server, and shows a token once. Agents need it in their MCP configuration, for
`http://127.0.0.1:47800/mcp`. For Claude Code: `claude mcp add --transport http ono http://127.0.0.1:47800/mcp --header "Authorization: Bearer <token>"`.
If the machine is linked to another worker, `init` stops, unless you pass `--replace-link`.

**To see it from another machine**, forward the port through the Rex server on the work computer, which your Tailscale already reaches. No other port
is opened. On the machine in front of you, where `work` is that server as `rex hosts` shows it:

```sh
rex -S work forward open --port 47800 http://127.0.0.1:47800    # opens http://localhost:47800
```

Always name the port, and keep to the same one: a passkey is good for one port of `localhost`. If 47800 is taken here, for example by a local server of this
machine's own, use another fixed one, such as `--port 47801`.

**The first time in each browser**, the page makes a passkey (Touch ID) and shows one line, `ono local allow <name> <port>:<alg>:<id>:<public key>`.
Run it on the work computer, for example in a tab of the same Rex server. Compare the ID that it prints with the one in your browser, since an agent could
show you a line of its own, and enter the administrator's password. The page then goes on by itself. After that, signing in is one tap. It lasts 12
hours, or until the server restarts.

```sh
ono local status             # the server, the link, and who may get in
ono local revoke laptop      # takes a passkey or a token back at once
ono local token claude       # another token for agents
ono local down               # stops it, also for the next login. Everything is kept
```

- **To upgrade**, build again and repeat `ono local init --from packages/ono-worker/dist/local`. If `workerd` has another version, it first copies the data to
  `local/data.<old version>.<time>` in `ono`'s state directory. To go back, run `ono local down`, then `init` with the old build, put the copy in place of
  `local/data`, and run `ono local up`.
- **A restart loses the questions that agents have asked and nobody has answered**, and nothing else. `allow`, `revoke`, `token` and an upgrade all restart the server.
- **If something is wrong**, `ono doctor` says what. The server's log is `local/server.log` in the state directory (`~/Library/Application Support/ono`).
- **To stop using it**: `ono local down` and `ono link --remove`.

To test all of it on this machine, with the real worker in `workerd`:

```sh
pnpm install
cargo test -p ono --test cloud --test adoption
cargo test -p ono --bin ono local::     # `ono local`, without sudo and launchd
```

## Adopt an agent that you started yourself

`onod` finds agents that you start in a tab of its Rex server, and `ono ls` shows them as `(by hand)`. Adopting one
puts it under `ono` as it is: the tab stays open, nothing is typed into it, and earlier turns are not reported.

```sh
target/debug/ono adopt <session> --name "Fix login"   # without a session: the agent in whose tab this runs
```

File it into a project afterwards, or do both at once with the tool `agents_adopt` or in `ono-web`, under Sessions.
`ono` cannot close, wake or resume such an agent.

## Check the models

```sh
node tools/spock/check.mjs
```

Use Node 24, Cargo and `curl`. On first use the script downloads Spock v0.18.0, pinned by checksum.
It runs the [Rust and TypeScript drive trial](tools/spock/drive/README.md) and checks the design
models. To check just the models without Cargo, run `node tools/spock/check.mjs specs`.
