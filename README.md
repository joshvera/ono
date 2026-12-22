# ono-sendai

Run coding agents in terminal tabs you own, and let them supervise each other.

> Status: design. This repository holds an RFD, formal models and an extraction plan. There is no
> code to install yet; [Axo](https://github.com/leostera/axo) stays the working system until cutover.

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
  [`specs/cancel.spock`](specs/cancel.spock), [`specs/holds.spock`](specs/holds.spock) and
  [`specs/placement.spock`](specs/placement.spock)

## Check the models

```sh
node tools/spock/check.mjs
```

Use Node 24, Cargo and `curl`. On first use the script downloads Spock v0.18.0, pinned by checksum.
It runs the [Rust and TypeScript drive trial](tools/spock/drive/README.md) and checks the design
models. To check just the models without Cargo, run `node tools/spock/check.mjs specs`.
