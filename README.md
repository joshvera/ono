# ono-sendai

Run coding agents in terminal tabs you own, and let them supervise each other.

> Status: early. `ono` and `onod` run agents on one machine, on a Rex server of their own. There is no
> worker yet, and [Axo](https://github.com/leostera/axo) stays the working system until cutover.

## The pieces

| Piece | Runs | Does |
|---|---|---|
| `ono` / `onod` | your machine | Opens agents in [Rex](docs/rfds/RFD0001-ono-sendai-architecture.md#2-ono-and-onod-the-host) tabs, reports when each is ready, working, blocked or ended, and types a prompt only when the agent can take it. |
| `ono-worker` | Cloudflare | Owns projects, the coordinator role, supervision and the one durable mailbox. Speaks the Managed Agents MCP. |
| `ono-web`, `ono-ios` | browser, phone | Read transcripts and answer approvals. Deployed separately. |

A tab is a session: close the tab and the session ends. A project's mail belongs to its coordinator
*role*, so closing the coordinator's tab loses nothing; the next coordinator gets it.

## Read

- [RFD 0001: architecture](docs/rfds/RFD0001-ono-sendai-architecture.md), with the `Axo.app` triage
- [Implementation checklist](docs/rfds/RFD0001-implementation-checklist.md): what moves from Axo, in what order
- [`specs/ono-otp.spock`](specs/ono-otp.spock), [`specs/delivery.spock`](specs/delivery.spock),
  [`specs/stop.spock`](specs/stop.spock), [`specs/composer.spock`](specs/composer.spock),
  [`specs/subagents.spock`](specs/subagents.spock), [`specs/closing.spock`](specs/closing.spock),
  [`specs/cancel.spock`](specs/cancel.spock), [`specs/holds.spock`](specs/holds.spock), [`specs/open.spock`](specs/open.spock) and
  [`specs/placement.spock`](specs/placement.spock)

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

## Check the models

```sh
node tools/spock/check.mjs
```

Use Node 24, Cargo and `curl`. On first use the script downloads Spock v0.18.0, pinned by checksum.
It runs the [Rust and TypeScript drive trial](tools/spock/drive/README.md) and checks the design
models. To check just the models without Cargo, run `node tools/spock/check.mjs specs`.
