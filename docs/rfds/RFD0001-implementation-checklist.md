# RFD 0001 implementation checklist

Moves the agent-running part of Axo into this repository piece by piece. Design:
[RFD0001-ono-sendai-architecture.md](RFD0001-ono-sendai-architecture.md).

**Axo stays the live system for the Vrai and Spock projects until Phase 5.** Nothing here edits the
Axo repository, its daemon, its database or its deployed worker.

Paths of the form `axo:path` are in the Axo repository at `8644886f` plus its uncommitted changes.

## Rules while both exist

- [ ] **Separate names.** LaunchAgent `dev.ono-sendai.onod`, state in
  `~/Library/Application Support/ono`, its own socket and its own worker hostname.
- [ ] **Separate Rex server.** `axod` scans every tab of the default Rex server about every ten
  seconds, adopts any agent it recognizes, and closes a tab when its session is archived
  (`axo:crates/axo-server/src/rex.rs:261`, `:588`). Development tabs must live on a second server,
  reached with `rex -S`. Phase 0 proves that this works.
- [ ] **Separate hook configuration.** If both daemons hook the same Claude, both try to answer its
  permission requests. Until cutover, `ono` installs hooks only into a directory given by
  `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, never the default one. `agy` reads
  `~/.gemini/config/hooks.json` with no override in Axo's installer
  (`axo:crates/axo-agent/src/hooks_install.rs:74`), so `agy` and Pi run under a separate `HOME`.
- [ ] **Copy, then adapt.** Copied code gets its first commit unmodified, naming the source commit,
  so later changes are reviewable.

## What moves

| From Axo | Lines | To | How |
|---|--:|---|---|
| `axo:crates/axo-rex/src/lib.rs` | 911 | `crates/ono-rex` | Copy. Add `child_exited`, a server address and a driver trait. |
| `axo:crates/axo-server/src/rex.rs` | 2,474 | split | Launch arguments and hook parsing to `ono-harnesses`; reconcile to `onod`. The follow-up queue is not copied. |
| `axo:crates/axo-agent/src/hooks_install.rs` | 320 | `crates/ono-harnesses` | Copy. Codex moves from `notify` to its hooks file, because `notify` holds only one command and the installer fails if it is taken. |
| `axo:crates/axod/src/hook.rs` | 102 | `crates/ono` | Rewrite: the socket when `onod` is up, the spool when it is down. |
| `axo:crates/axo-agent/src/agy/transcript.rs` | 894 | `crates/ono-harnesses` | Copy. |
| `axo:crates/axo-server/src/callers.rs` | 477 | `crates/onod` | Copy the Rex ancestry check; drop panes and the app signature. |
| `axo:crates/axo-ipc/src` | 1,724 | `crates/onod` | Copy the socket server and peer credentials only. |
| `axo:packages/axo-api-worker/src/project-store.ts` | 242 | `packages/ono-otp` | Reimplement as pure transitions; keep its tests' cases. |
| `axo:packages/axo-api-worker/src/supervision-store.ts` | 355 | `packages/ono-otp` | Reimplement, addressed to the role. |
| `axo:packages/axo-api-worker/src/supervision-signals.ts` | 182 | `packages/ono-otp` | Copy the message formatting. Drop everything that reads a transcript. |
| `axo:packages/axo-api-worker/src/http/managed-agents-mcp.ts` | 2,585 | `packages/ono-mcp` | Take the schemas and result shapes of the tools in scope. |
| `axo:packages/axo-api-worker/src/mcp/projects-fleet.ts`, `supervision-fleet.ts` | 1,599 | `packages/ono-mcp` | Same. |
| `axo:packages/axo-api-worker/src/mcp/inbox.ts` | 983 | none | Replaced by the mailbox. Its test cases are worth reading. |
| `axo:packages/axo-web-app/src/chat` | | `packages/ono-web` | Phase 4. Transcript and approval views only. |

## Phase 0: settle the contracts

One short lane, before anything runs in parallel. Everyone else builds against its result.

- [x] Decide mid-turn closes, linking and MCP scope (RFD, "Decisions").
- [ ] Cargo and pnpm workspaces, CI that runs `node tools/spock/check.mjs`, formatting and tests.
- [ ] `ono-harnesses::event`: lifecycle events, `Delivery { id, session, text }` and
  `DeliveryResult`, with `ts-rs` output committed.
- [ ] `packages/ono-otp/src/contract.ts`: `State`, `Input`, `Effect` and the typed errors, plus the
  query and command interface `ono-mcp` calls. P1-otp implements it and P1-mcp builds against it.
- [ ] The spooled hook payload format, in `ono-harnesses`. `ono` writes it and `onod` reads it.
- [ ] The driver trait in `ono-rex` and the adapter trait in `ono-harnesses`, signatures only where a
  Phase 1 lane implements them.
- [x] Show that a second Rex server can run beside the default one, and that `axod` ignores it.
- [x] For each harness, record which hook fires when a turn finishes, is interrupted with Esc, fails
  on an API error, and has a permission denied or cancelled. Any ending with no event would leave the
  session busy forever. [Done](../research/2026-12-22-turn-endings.md): Codex and `agy` have gaps.
- [ ] Decide whether agent state comes from the terminal (RFD, "Decisions"). It changes P1-rex,
  P1-harness and P1-log, so settle it before they start.
- [ ] Record what Rex reports for ⌘W in the app, and for each real harness quitting normally, being
  interrupted twice, and being hung up on. Update the reason table if any of them surprises us.

**Done when** the bindings compile on both sides and the Rex and hook questions have recorded answers.

## Phase 1: five parallel lanes

The lanes share only the Phase 0 contracts. A lane that needs one changed stops and asks. None edits another's directory.

| Lane | Owns | Builds | Done when |
|---|---|---|---|
| **P1-rex** | `crates/ono-rex` | The Rex driver: open, split, close, focus, paste, event stream, exit reasons, reconcile snapshot | Against a real second Rex server: every row of the reason table, and a paste that arrives intact |
| **P1-harness** | `crates/ono-harnesses` | Four adapters: launch, resume, hook parsing, readiness, transcript path; the hook installer; the spool writer | Recorded hook payloads parse for all four; each real CLI runs a launch prompt, started by hand in a tab; killing the spool writer at any point leaves no torn payload |
| **P1-log** | `crates/onod/src/log` | The durable event log with `onod` as its only writer, acknowledgement, spool import, receipts per message and session, boot id | Killing `onod` at any point loses no completed append, yields no torn event and imports no payload twice |
| **P1-otp** | `packages/ono-otp` | The state machine as a pure function, with traces checked against `specs/ono-otp.spock` and `specs/placement.spock` | Random runs conform to the specs with every `ono-otp` action covered, and each `ono-otp` rule has a test that fails without it |
| **P1-mcp** | `packages/ono-mcp` | Tool schemas, argument checks, result and error mapping, over an in-memory `ono-otp` interface | Results match recorded Axo results for the tools in scope, apart from the additions in RFD section 5 |

Suggested staffing: `lane-executor` on Sonnet for all but one. **P1-otp on Opus because** it is the
shared core: persistence and concurrency rules every other piece relies on. An independent review of
P1-otp and P1-log before Phase 2; the other three can be reviewed with their pull requests.

P1-harness has the most unknowns (four CLIs, each with its own startup behavior). Start it first. If
it runs long, ship Claude Code and Codex and let the other two follow.

## Phase 2: one machine, no cloud

- [ ] `onod`: event log, delivery, reconcile on start, caller checks.
- [ ] `ono`: `daemon`, `hooks`, `open`, `ls`, `watch`, `doctor`, `hook`.
- [ ] End to end on the second Rex server, with real harnesses:
  - [ ] For each harness, a paste sent on the first ready event is received. This needs both P1-rex
    and P1-harness, so it is the first thing to test here.
  - [ ] Finish a turn and exit at once. `ready { completed }` comes before `ended`.
  - [ ] Restart `onod` in the middle of a turn. The agent keeps running and its `ready` arrives.
  - [ ] Stop `onod`, let a turn finish, start it. The `ready` arrives.
  - [ ] Deliver while starting, working and at a permission dialog. Each answers `Busy`, and the
    screen is unchanged.
  - [ ] Close, crash and `kill -9` a tab. Each reports its reason.
  - [ ] Reboot the machine once, by hand, with a turn open.

## Phase 3: the worker

- [ ] `ono-worker`: one Durable Object per account running `ono-otp`, its storage and its alarms.
- [ ] Host connection, `ono link`, account authentication for MCP and web.
- [ ] End to end through MCP:
  - [ ] Worker completes, blocks and crashes; the coordinator gets each signal once.
  - [ ] Close the coordinator's tab with a worker running. The project shows `vacant`; promote
    another session; it receives the signal.
  - [ ] Drop the connection between delivery and reply. The prompt is pasted once. Promote another
    session before the retry: the new coordinator gets it too.
  - [ ] Promote a worker, let it finish a turn. It is not prompted about itself.
  - [ ] Take the host offline, prompt it, bring it back.

## Phase 4: viewers

- [ ] Transcript sync, on its own connection. Supervision still works with it switched off.
- [ ] `ono-web`: session list, reader, approval inbox, vacancy notice, push notifications.
- [ ] `ono-ios`, or the web app on the phone until it earns its own.

## Phase 5: cutover, one project at a time

- [ ] Run a scratch project on `ono` for a week with real work.
- [ ] Pick the first of Vrai and Spock with its owner. For that project:
  - [ ] Let its Axo agents reach the end of their turns, and its queues empty.
  - [ ] Recreate the project, its instructions and its placement in `ono`.
  - [ ] Reopen each conversation with the harness's own resume; promote the coordinator.
  - [ ] Point the coordinator's MCP configuration at `ono-mcp`.
  - [ ] Keep the Axo project untouched for two weeks. Going back is reopening the same
    conversations there.
- [ ] Move the hooks: remove Axo's, install `ono`'s in the default directories. This is
  machine-wide, so it waits until the last Rex project on that machine moves.
- [ ] Repeat for the other project.
- [ ] Decide separately what happens to the rest of Axo.

## Worth fixing in Axo meanwhile

Axo stays live through Phase 5, so these are worth small fixes there. They are not part of this work.

- [ ] Refuse or queue `followUp` and `steer` when a Rex session is `NeedsAttention` or has not
  reported ready (`axo:crates/axo-server/src/sessions.rs:1041`). Today the text and Enter can land in
  a permission dialog. Confirm by reproducing it first.
- [ ] Claim a supervision signal after it is delivered or queued, not before
  (`axo:packages/axo-api-worker/src/host-do.ts:1630`).
