# Renaming the coordinator to orchestrator, and where its guidance lives

2026-12-23, at `68b35a6`. Audit and recommendation only; no code has changed. Josh decides before the rename PR.

## Recommendation

1. **Rename everything in one PR, and deploy `onod` first, then `ono-worker`, then `ono-web`.** Two temporary pieces: a serde alias
   in `onod`, and a one-time rewrite of the stored rows in `ono-worker`, which keeps a copy of them. No alias for the MCP tool.
2. **Put a short orchestrator contract in `<ono-assignment>` (option A).** Do not build `ono skill setup` now.
3. **Merge PR #30 first.** The `onod` on `wintermute` already runs with its `allow_default_rex` setting. A build
   without #30 refuses the default Rex server and does not start.

## Part 1: the rename

A case-insensitive search for `coordinat` finds it in 73 tracked files. `tools/` has none. The CLI has none either: no
flag or output of `ono` names the role.

### Layer 1: stored state and contracts

| Where | Today | After | What breaks without care |
|---|---|---|---|
| `onod` checkpoints, `sessions/*.session` (`crates/ono-harnesses/src/event.rs:213`) | `"role":"coordinator"` in `assignment` and `pasted` | `"orchestrator"` | **`onod` does not start.** One unreadable checkpoint fails the whole log (`crates/onod/src/log/mod.rs:38`). |
| Host connection, `assign` (`packages/ono-otp/src/generated/event.ts:21`) | `role: "coordinator"` | `"orchestrator"` | An older `onod` notes the message in its log and drops it (`crates/onod/src/worker/connection.rs:474`). The orchestrator keeps its old assignment, or has none. |
| Durable Object rows, `projects` (`packages/ono-otp/src/contract.ts:25`) | `coordinator` | `orchestrator` | The project reads as vacant, and its mail waits. |
| Durable Object rows, `sessions` | `assignment.role` | same field, new value | A role that no code knows |
| Durable Object rows with a target: `supervisions`, `mailbox`, `inFlight`, `unresolved`, `retained` (`packages/ono-otp/src/contract.ts:61`) | `{ coordinatorOf }` | `{ orchestratorOf }` | Mail has no recipient (`packages/ono-otp/src/draft.ts:43`). |
| MCP tool (`packages/ono-mcp/src/projects.ts:141`, `packages/ono-otp/src/contract.ts:186`) | `projects_coordinate`, mode `coordinate` or `promote` | `projects_orchestrate`, mode `assign` or `promote` | The old name answers `Unknown tool` (`packages/ono-mcp/src/index.ts:36`). |
| MCP results (`packages/ono-mcp/src/wire.ts:63`) | `coordinator` in every project | `orchestrator` | Only for clients that read the field by name |
| MCP texts (`packages/ono-mcp/src/errors.ts:104`, `packages/ono-mcp/src/agents.ts:79`) | "coordinator" | "orchestrator" | Nothing |
| Viewer API, `/api/view` (`packages/ono-worker/src/view.ts:114`) | `coordinator`, `role` | `orchestrator`, new value | `ono-web` parses strictly (`packages/ono-web/src/wire.ts:25`). It says that worker and viewer are different versions (`packages/ono-web/src/ui/link-status.tsx:10`). |
| `<ono-assignment>` (`crates/ono-harnesses/src/context.rs:16`) | `Role: coordinator` | `Role: orchestrator` | Nothing. Only the tag is parsed, and it stays. |

Not affected: `ono-worker` tokens, the `ono-features` header, session and project IDs, idempotency digests, and the
`[Supervision: …]` text. The error code `coordinator_protected` (`packages/ono-otp/src/contract.ts:147`) is internal; clients see `forbidden`.

**Checked by running it:**

- A checkpoint whose role the build does not know: `Log::open` fails with `unknown variant`.
- `#[serde(alias = "coordinator")]` on `Orchestrator` reads both and writes the new one. `ts-rs` prints a warning that it ignores the
  alias; the generated type is right.
- Today's `ono-worker` code over renamed rows: `view()` throws. So **`wrangler rollback` is not a way back** once the
  rewrite has been committed.

**Live on `wintermute`, 08:55:** of 52 checkpoints, one has the coordinator role, and it is a live session.

### How to convert

- **`onod`:** rename the variant and add the alias. `onod` rewrites the checkpoint of every session that has not ended when it
  starts (`crates/onod/src/log/mod.rs:47`), so the old value disappears by itself there.
- **`ono-worker`:** rewrite the rows once, in the `Store` constructor (`packages/ono-worker/src/store.ts:73`), in one transaction, with a mark in `meta`.
  Converting on load like `current` (`packages/ono-worker/src/store.ts:62`) is not enough: `commit` writes only what changed (`packages/ono-worker/src/store.ts:109`), so old
  rows would stay and the dual read would become permanent.
- **Update rows in place.** `load` orders them by `position`, so deleting and inserting could reorder mail.
- **Copy the old rows to a second table in the same transaction.** Then a wrong conversion can be repaired by the next deploy. PR B drops the table.
- **Convert by field, not by text.** Names, instructions and prompts are in the same rows and may contain the word.
- **No alias for `projects_coordinate`.** `ono-worker` does not announce tool changes (`packages/ono-worker/src/mcp.ts:42`), so an open agent may keep the
  old list until its MCP connection restarts. That only affects changing who has the role, which `ono-web` can do too.
- This ends a promise of RFD 0001: that `ono-mcp` keeps Axo's names (`docs/rfds/RFD0001-ono-sendai-architecture.md:833`). Axo itself still has `projects_coordinate`. Amend the RFD in the
  same PR.

### Layer 2: code, web UI and tests

| Area | Files | Lines | Note |
|---|---|---|---|
| `crates/*/src` | 2 | 2 | `event.rs`, `context.rs` |
| `crates/*/tests` | 7 | 18 | 3 files are recorded `agy` transcripts. **Leave those**: they are evidence, and only the tag is parsed. |
| `packages/ono-otp/src` | 8 | 39 | `roles.ts` has most. `generated/event.ts` comes from `cargo run -q -p ono-harnesses --example bindings`. |
| `packages/ono-mcp/src` | 5 | 20 | |
| `packages/ono-worker/src` | 3 | 7 | |
| `packages/ono-web/src` | 8 | 44 | Labels (`packages/ono-web/src/labels.ts:12`), the promote action (`packages/ono-web/src/api.ts:53`), `attention.ts`, `projects.tsx` |
| `packages/*/test` | 22 | 160 | |

New tests: `onod` opens a checkpoint with the old role, and reads an `assign` message with it. `Store` converts old rows of every kind in
their order, keeps user text that says "coordinator", keeps the copy, and does nothing the second time.

### Layer 3: docs and specs

| Area | Files | Lines | Do |
|---|---|---|---|
| `packages/ono-otp/drive` | 7 | 48 | Rename together with `ono-otp/src`. Mutations match source text and test names (`packages/ono-otp/drive/mutations.mjs:9`), and the fixtures map error codes (`packages/ono-otp/drive/fixtures.ts:81`). |
| `specs/` | 3 | 63 | Rename, with `Coordinating` to `Orchestrating`, then `node tools/spock/check.mjs`. State counts must not change. |
| `docs/rfds/` | 4 | 73 | Rename, including model names in RFD 0001's tables. Keep the line about Axo's own coordinator (`docs/rfds/RFD0001-ono-sendai-architecture.md:35`) and the verb in "`ono-mcp` coordinates agents". |
| `README.md`, package READMEs | 3 | 5 | Rename. `README.md:6` also still says that nothing is deployed. |
| `docs/research/` | 1 | 4 | Leave. Dated records. |

### Sequence

| Step | What | Check |
|---|---|---|
| 0 | Merge #30. `feat/ono-trust` does not touch these lines, so its order does not matter. | |
| 1 | **PR A: the rename**, all three layers, with the alias and the row rewrite. Independent review, since it migrates stored state. | `cargo test`, `pnpm test`, `pnpm typecheck`, `cargo test -p ono --test cloud`, Spock |
| 2 | Before the deploy: note the time, keep the old `ono` and `onod` binaries, and note what `agents_supervisions` says for a worker that the role supervises, and the waiting, unresolved and retained messages in `ono-web`. | `hosts_list` shows only `wintermute`; any other host needs step 3 too |
| 3 | Install `ono` and `onod`, then `ono daemon restart`. The old worker still says `coordinator`; the alias reads it. | `ono daemon status` is connected. The live checkpoint says `orchestrator`. `onod.log` has no new `cannot read a message of the worker`. |
| 4 | Deploy `ono-worker`. Rows are rewritten when the object starts; `onod` reconnects and gets every assignment again (`packages/ono-worker/README.md:53`). | `projects_get` names the same session. The **old** worker's supervision still names it, and its next turn reaches it. The message counts match step 2. A new worker proves nothing about old rows. |
| 5 | Deploy `ono-web` right after. Open pages show the version message until they are reloaded. | The project shows its orchestrator |
| 6 | **PR B: remove the alias and the row rewrite**, once step 4 is verified for every account and no checkpoint has `"role":"coordinator"`. | Each account has its own object, rewritten when it next wakes. A restart does not rewrite an ended session's checkpoint: change such a file by hand with `onod` stopped. |

Worker first would be wrong: `onod` would drop the orchestrator's assignment without telling anyone but its log.

**Going back.**

- **After step 3:** stop `onod`, put `coordinator` back in the affected checkpoint, start the old binary.
- **Step 4, the rewrite throws:** every route of the account fails, since the object's constructor does it (`packages/ono-worker/src/account.ts:38`). The
  transaction was not committed, so `wrangler rollback` works.
- **Step 4, the rewrite commits something wrong:** no `wrangler rollback`. Deploy a repair that reads the copied rows. The last resort is Cloudflare's
  [point-in-time recovery](https://developers.cloudflare.com/durable-objects/api/sql-storage) to the time noted in step 2, up to 30 days back. It needs deployed code
  too, and loses everything stored since.

## Part 2: where the guidance lives

### What each option costs

Sizes are measured in characters. Tokens are estimated at four characters each.

| | A: in the assignment | B: `ono skill setup` |
|---|---|---|
| Reaches the agent | Always, with the role | If the model decides to load it |
| Install | None. Changes with `onod`. | Per machine and harness, plus `status`, `remove` and conflict handling, as in `rex skill` |
| Follows a handover | Yes: the next assignment has it or not | No. A replaced orchestrator still has the skill in its conversation. |
| After compaction | Added again by the hooks | Depends on the harness |
| Size | 1,040 characters, about 260 tokens, **in every prompt that `onod` types** | About 1,040 tokens once for today's skill, plus about 70 for its description in every session on the machine, workers too |
| Room for detail | Little | Plenty |

The cost that matters for A is repetition, not the hook. `onod` puts the whole assignment into every prompt it types (`crates/onod/src/delivery/input.rs:143`), and
each supervision signal is such a prompt. After about four wakes A has used more tokens than loading the skill once. That is
still small: 100 wakes are about 26,000 tokens, spread over the conversation until it is compacted.

Do not save it by typing a shorter form. The hooks add nothing to a prompt that `onod` typed (`crates/onod/src/delivery/mod.rs:281`), because RFD 0001 relies on the
text being complete (`docs/rfds/RFD0001-ono-sendai-architecture.md:694`). In `agy` and Pi, the contract would be missing after a compaction that such a prompt follows.

### Per harness

| Harness | How A arrives | Limit | B's directory |
|---|---|---|---|
| `claude` | `additionalContext` | 10,000 characters (`crates/ono-harnesses/src/claude.rs:17`). Over it, the hook adds **nothing** (`crates/onod/src/engine.rs:1365`); only prompts that `onod` types still have the assignment. | `~/.claude/skills` |
| `codex` | `additionalContext` | None here; Codex moves long text to a file (`crates/ono-harnesses/src/codex.rs:312`) | `~/.agents/skills` |
| `agy` | `injectSteps` (`crates/ono-harnesses/src/agy.rs:301`), again after a `CHECKPOINT` (`crates/ono-harnesses/src/agy.rs:183`) | None known | `~/.agents/skills` |
| `pi` | A visible message (`crates/ono-harnesses/src/pi.rs:129`) | None known | `~/.agents/skills` |

The directories are those that `rex skill status` reports on `wintermute`.

**Claude's limit needs one change.** The frame around this project's name and instructions is 316 characters, and those two may have
9,000 (`packages/ono-otp/src/projects.ts:9`). That leaves 684, too little for the contract. Lower `ASSIGNMENT_LIMIT` to 8,000: 316 + 1,040 + 8,000 = 9,356. Escaping closing tags in the
instructions can add about 500, which still fits. Add a test for that worst case. The limit is only checked when a project is created or updated, so first look
for longer ones, archived ones included: they would stay too long, and refuse every update. This project's instructions have 966 characters today.

### Recommendation: A, without B for now

The role is the one thing `onod` knows and a skill has to guess. A needs no installation and cannot be forgotten. It does
stretch one line of RFD 0001, that `onod` decides nothing from the role (`docs/rfds/RFD0001-ono-sendai-architecture.md:714`): it would now choose a text by it. Amend that line in PR C.

A hybrid is only worth it when there is reference material that does not fit. Today there is none: what the skill has beyond the
contract is either in the `git-twig` skill or this project's own way of working. Build B, as a stub that prints the guide
from the installed `ono` like `rex` does, if the contract has to grow past 1,100 characters, or if orchestrators repeatedly get
something wrong that a longer text would fix.

**PR C, after the rename.** In `context.rs`, only for `Role::Orchestrator` with a project, between the project line and the project's instructions:

```text
Orchestrator contract, from ono:
- Run this project through worker agents. Delegate edits, builds, long test runs and reviews. Keep this session for triage, planning, briefs and verification; short read-only checks are yours.
- Start workers with agents_create and this projectId, so that their signals come to you. Give each writing worker its own checkout. Its first prompt must stand alone: goal, scope, checkout and branch, acceptance checks, where to report, and whether it may commit, push or open a PR.
- Never poll or sleep. End your turn: [Supervision: completed|blocked|failed] wakes you. "completed" means that a turn ended, not that the task is done. Check the report, the diff and the checks.
- On blocked or failed, read that worker once, then unblock, re-brief or replace it. Send prompts whose plain completion you do not need with quiet: true.
- Have another agent review consequential changes before they merge, and write its findings to a file or a PR comment.
Project instructions add to this, and win where they differ.
```

Deploy `ono-worker` with the lower limit first, then `onod`.

### What stays in the project instructions

These are choices of this project, not of the platform: probe, Spock, cross-model review, then code; which models to prefer; `git twig` worktrees and their
cleanup. Every member gets the project instructions, so today each worker also reads the orchestrator's norms. Moving the general
ones into the contract makes worker prompts shorter.

### When to retire the short-term pieces

Retire both on the same day, when all of this is true:

1. PR C runs on `wintermute`, and `ono-worker` has the lower limit.
2. In all four harnesses, an orchestrator has the contract at the start, after a compaction, and in a prompt that `onod` typed. A worker does not.
3. After a handover, the new orchestrator has it, and the old one's next assignment says `worker` without it.
4. One real task went from brief to reviewed merge with the skill disabled, without polling and without edits by the orchestrator.

Then:

- Delete `~/.agents/skills/ono-orchestrate` and any links to it. On 2026-12-23 it had no link in `~/.claude/skills`, so Claude orchestrators may
  not see it at all.
- With `projects_update`, remove the `SHORT-TERM` comment and the general norms (delegate, never poll, quiet acks, durable reviews). Keep the
  project's own.

## Decisions for Josh

1. Option A alone, with B deferred?
2. `projects_orchestrate` with mode `assign` or `promote`, and no alias for the old tool?
3. The contract text above?

An independent critic reviewed this note before it was committed. Its findings on the rollout checks, recovery and the limit are included.
