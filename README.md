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

## Read

- [RFD 0001: architecture](docs/rfds/RFD0001-ono-sendai-architecture.md), with the `Axo.app` triage
- [Implementation checklist](docs/rfds/RFD0001-implementation-checklist.md): what moves from Axo, in what order
- [RFD 0002: quieter supervision, and choosing a model](docs/rfds/RFD0002-supervision-and-model-selection.md), with its [checklist](docs/rfds/RFD0002-implementation-checklist.md)
- [RFD 0003: adopting a tab, and one name for an agent and its tab](docs/rfds/RFD0003-tab-adoption-and-rename-sync.md), with its [checklist](docs/rfds/RFD0003-implementation-checklist.md)
- [`specs/ono-otp.spock`](specs/ono-otp.spock), [`specs/delivery.spock`](specs/delivery.spock),
  [`specs/stop.spock`](specs/stop.spock), [`specs/composer.spock`](specs/composer.spock),
  [`specs/subagents.spock`](specs/subagents.spock), [`specs/closing.spock`](specs/closing.spock),
  [`specs/cancel.spock`](specs/cancel.spock), [`specs/holds.spock`](specs/holds.spock), [`specs/open.spock`](specs/open.spock),
  [`specs/placement.spock`](specs/placement.spock), [`specs/assignment.spock`](specs/assignment.spock),
  [`specs/supervision-v2.spock`](specs/supervision-v2.spock) and [`specs/adoption-and-rename.spock`](specs/adoption-and-rename.spock)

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

To test all of it on this machine, with the real worker in `workerd`:

```sh
pnpm install
cargo test -p ono --test cloud --test adoption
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
