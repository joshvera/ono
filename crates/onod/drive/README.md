# Driving the host

From the repository root, run

```sh
"$(node tools/spock/ensure-spock.mjs)" test crates/onod/drive --json
```

Use `--filter _drive` for positives alone. Each reset opens a fresh, locked
directory. The Rust example uses the same log, hooks, timers and key paths
as callers of the library. The test tab owns the current Rex records, queued
changes and counts of actual key calls. The driver retains the last API
answer. It reads the session, events, receipts, links and gate from onod.

The positive tests require strict action and field coverage. Spock samples
disabled steps every fourth step. The driver refuses actions outside each
fixture's domain. A delivery that gets Busy or a stale clear that does
nothing is a successful input. The integration tests also exercise refusals
directly, including mismatched keys, late hooks, stale snapshots and
incomplete reads.

The negative tests keep the design counterexample names. Each invokes
`mutant.mjs` to compile a separate copy under `target/onod-drive`, changing
one production expression. The launcher requires that expression to occur
exactly once. After a refactor, update the matching expression and check the
shrunk trace. Build errors and missing coverage do not satisfy `diverges`.

| Drive fixture | Design comparison |
| --- | --- |
| delivery | The look before the paste, one real paste, another attempt probing Busy, deadlines, a swallowed second Enter, late hooks, turns and drafts in a held tab, restart, settle and clear from delivery.spock |
| stop | The first published Working ID, including a question, a newer snapshot and an intervening complete turn from stop.spock |
| links | Confirmation before Working, missing or late reads and abandoned link searches from cancel.spock. The delivery fixture also checks Working before confirmation. |
| composer | A Claude turn, Esc, interruption, late events and the one-shot wipe from composer.spock |
| holds | Claude holds during paste, at restart and between turns, plus live changes and replacement snapshots from holds.spock |
| closing | Live hide, reconnect, Undo, moves between two Rex sessions, late arrivals and exits, the ten seconds after `block_closed` read by read, and the two-minute wait from closing.spock |
| restart | What rest is before `ono restart` closes a tab, the hold meanwhile, and a conversation that Claude Code moved away, from drive/restart.spock (`examples/restart.rs`) |
| open | An open without an answer from `specs/open.spock`: late requests, a key asked for again, placeholders, Undo, moves, the two-minute wait, a person settling, and restarts of onod and Rex |
| names | One name for an agent and its tab, from `Tab` in `specs/adoption-and-rename.spock`: renames on both sides, writes without an answer, moved panes and windows, renames that a correction went over, two agents in one window, restarts, and files of an older onod |
| background | A Claude Code session that goes on in a daemon's process, from `specs/background.spock`: late and missing hooks, agents that are given the text, some with a daemon of their own, a second tab, another session with the old conversation, a restarted daemon or onod, and what a resume opens |
| resting | Claude Code whose turn is over while its jobs run, from `specs/resting.spock`: tasks that it only counts, with the records of a subagent or of too few, hooks and reports in any order, reads that fail, prompts that Claude Code keeps or that another hook refuses, drafts, stops, doubt, gaps, restarts, and what `ono restart` sees (`examples/resting.rs`). Records of tasks change only while no prompt is on its way, and never by way of a state that opens the gate for a moment. A task that ends while a prompt is on its way is tested in `tests/resting.rs`. Its second model starts beside shells and has fewer actions, since the walk of the first rarely gets to some of the faults |

`background` has an adapter of its own, `examples/background.rs`. Its processes are real ones
from `tests/common/family.rs`, so `onod` judges real ancestry and terminals. Rex, the clock and
Claude Code's files are simulated, and the adapter calls `background` in the order in which
`Engine::hook` does. That order, a tab that is hidden
while a hook is on its way, and notes in ended or resumed sessions are tested with a real Rex in
`src/engine/backgrounding.rs`, on macOS only. Three counterexamples of the design have no fault
here. `a_job_can_be_followed_if_two_hooks_miss` is a limit of it, and `a_later_process_is_followed`
and `a_tie_moves` only show that these states are reached. `the_note_outlives_a_start` breaks the
half of its rule that is in `Log::converse`. Three faults have
no design counterexample, because the design takes the look of a process for granted. With
`an_agent_below_the_tied_one_counts` a nested `claude -p` speaks for the tied session. With
`a_daemon_with_a_terminal_counts` and `a_daemon_below_a_session_counts` an agent that another one
hosts is tied, as with `any_shape_is_tied`. Prompts that come after onod has given up on an
attempt, and what follows then, are in the design only.

`specs/settle.spock` drives `ono settle` together with onod and ono-worker, and is run from
`specs/`. Its driver is `crates/ono/drive/settle.mjs`, and its Rust mutants are in `mutant.mjs`
as well. They get a copy of `crates/ono` too.

`specs/adoption-and-rename.spock` drives `onod::names` together with ono-otp, and is run from
`specs/` too. Its driver is `drive/rename.mjs`, which has Rex, the person and both connections, and
sends each side the messages of the other. `examples/rename.rs` is the part in Rust. Faults of
ono-otp are in the driver, those of onod in `mutant.mjs`. The shipped code with one of them stands
for an older version there. What the design keeps for its properties, and what onod keeps in memory
only, is not observed. Openings and updates from an older file are in `names` only.

`names` has an adapter of its own too, `examples/names.rs`, with Rex, the person and
`ono-worker` simulated. Narrow models of it lose a write, have one refused and move a pane, which
random walks through every action seldom do in the right order. The engine reads a
tab as soon as it may, so a read that a move overtakes is not in it. That, the reads
and writes of `link`, and labels on the wire are tested with a real Rex.

`open` has an adapter of its own, `examples/open.rs`. Rex, the person and the
clocks are simulated there. The stored request, the placeholder's file and
every decision are those of `src/opens.rs`. The `coming_back` model also takes
a reply in late, after the tab may have come back. Three broken rules of the
design have no fault here. `label_is_trusted`, `name_is_trusted` and
`looks_for_the_label_only` cannot be written, because `opens::Mux` does not
pass on any label. The driver in `ono-rex` and the engine are tested with a
real Rex server instead. So are tabs that move between a read and its use,
which is up to the engine and `link`.

`closing` moves the tab between two sessions, but the search through all of
them is the driver's, and is tested with a real Rex server. So is a crash right
after a move whose events come late. The two rules about an ended process have
no fault here, because `Log` is never told of one. `long_wait_hides_the_exit`
has the same fault as `wait_ends_behind_the_stream`.

The worker owns attempt allocation, cancellation routing and applying
replacement snapshots. These tests make no claims about a person's clear
decision, repeated old done reports, an interruption hidden by a later turn,
or the interval between a read and a key. Live harness tests belong to
Phase 2.

## Integration boundary

Use a private local directory per host. A session transaction rewrites its
checkpoint and unacknowledged events together. Cost grows with the session's
pending events and retained history. Stop processing on storage errors and
reopen before retrying. A recovery read needs the boot ID of the current
machine and a clock whose awake counter pauses during sleep.

Serialize operations per tab. Subscribe before reading, call `gap` on
connection loss, reconcile, then replay buffered events with `held_change`
for a found tab or `change` for a missing one. `BlockClosed` ends no session by
itself: `tick` reads once a second and ends it when nothing has followed for
ten. Dispatch a whole MuxEvent
before advancing the connection's sequence. Route live changes in order,
including changes available to `Tab::pending` within a read budget. Schedule
`tick` for Enter, retry, wipe and absence deadlines. A missing Rex reply
must never be replaced with cached records. Send the worker a fresh
`replay` on connection, pending unresolved attempts and events in sequence,
then live reports. `src/engine.rs` does this for one Rex connection, and
`crates/ono/tests` runs it with a real Rex server.
