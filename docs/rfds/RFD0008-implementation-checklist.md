# RFD 0008 implementation checklist

Design: [RFD0008-failure-causes.md](RFD0008-failure-causes.md).

## Before code

- [x] What each harness reports, and in which order ([measurements](../research/2026-12-24-failure-causes.md)).
- [x] `specs/failure-causes.spock` checked, with a control for each rule.
- [x] Review by another model: `REVISE`, with two P1 and three P2 findings. All five are worked in, one of them differently (`unexplained` instead of `endedTurns`, section 2). It also answered the questions of section 8.
- [x] Second review, of the revision: `ACCEPT`, without findings.

## A. `ono-harnesses` and `onod`

- [x] `FailureCause` and `ResetsAt` in `event.rs`, with TypeScript generated from them. `ResetsAt` has `#[ts(type = "number")]`, and the generated file says `number`. Tests for `ResetsAt`: now, the past, 32 days, a second more, a negative number, a fraction, a number in a string.
- [x] Optional `cause` in `Lifecycle::TurnEnded`, only with `Outcome::Errored`. `Lifecycle::FailureExplained { turn, cause }`.
- [x] A parser for each harness, from the captured shapes. Tests for each cell of the table in section 1, for an unknown kind (`other`) and for a line that cannot be parsed (nothing).
- [x] Test for each harness: a message with instructions and line breaks in it leaves no trace in the event.
- [x] Codex: the window that is used up gives the time. Tests: only the first, only the second, both, none, `null` windows, and a `token_count` of an earlier turn.
- [x] Claude Code: the line has to follow the prompt with this turn's `promptId`. Tests: an error of the turn before, one of a subagent, and a turn without a known prompt.
- [x] `onod` keeps `native` from `UserPromptSubmit` for every turn, and not only in `located` for linked ones. Tests: a prompt that a person typed, the launch prompt, a hook before and after `working`, and a second prompt in the same turn.
- [x] Pi: `extension.ts` follows the table of section 2. It clears its record in `before_provider_request` (not in `message_start`, which comes after the answer), reports only in `agent_settled` and only after an error, and sends the status and the parsed numbers, not `errorMessage`.
- [x] Pi, tests with the real program and a local server (`pi_tells_only_of_its_last_attempt` and `why_a_turn_failed` in `crates/ono/tests/live.rs`):
  - 429 on attempt 1, dropped connection on attempt 2: nothing is reported, and no trace of the 429. (That a failure without a cause is told as "failed with an error" is tested in `ono-otp`.)
  - Dropped connection, then 429: `overloaded`.
  - 429, then success: nothing is reported.
  - A call of the model that succeeds, then in the same turn one that is dropped: nothing is reported. *This one only with a simulated Pi (`crates/ono-harnesses/tests/extension.test.mjs`).*
  - Usage limit, then a stream that is cut after its headers: `other`.
- [x] Pi: the handler of `agent_settled` does not wait. Test: with an `ono hook` that hangs, `error` comes without delay, and the next prompt waits 1 s at most.
- [x] `agy`: `Stop` with `terminationReason: "ERROR"`. It does not end the turn.
- [x] `turn_ended` is logged in the step in which the status is handled. Test: with a transcript that never gets its line, or cannot be read, the failure is out at once.
- [x] The later tries stop when the cause is found, the next turn begins or the session ends. Tests with a controlled clock.
- [x] A turn that completes or is interrupted drops what was noted.
- [x] A restart of `onod` between the status and the evidence leaves the failure without a cause, and the next turn does not get it.

## B. `ono-otp` and `ono-worker`

- [x] `protocol.ts` parses `cause` and `failure_explained`. Tests: a missing `cause`; an unknown kind becomes `other`, and a `resets_at` that is not a number is left out, both without `Malformed`.
- [x] `describe` and `repeated` have the words of section 2. Test: the time is in UTC and rounded up.
- [x] `Session.unexplained`, set and removed as in section 2. Not `endedTurns`, which `pruneTurns` empties in the same transition. Test: a failure without any prompt is told and confirmed, and then its cause still arrives.
- [x] `failure_explained` does nothing for a turn that is not `unexplained`: one that completed, was interrupted, is older, or has a cause already. It is acknowledged all the same.
- [x] It decides for each supervisor alone, as in the table of section 2. A test for each row, with `unresolved` and `past` wakes too, and these:
  - The role was told, and a named supervisor's signal still waits: a late signal for each. The wake that told the role is still remembered, so the waiting signal is not changed (section 2).
  - Both wait and only one is typed: the other reader gets one wake, with both signals.
  - One reader supervises by role and by name: it is told once.
  - A supervisor whose `on` does not have `failed`: nothing.
  - The role is vacant: the signal waits for the next holder.
- [x] A signal that is changed in place keeps its turn and "for `<requestId>`". Test with a prompted turn, whose origin is gone by then.
- [x] A late signal has `isLate: true` and `repeats: 0`. It is not counted as another failed turn, is not folded, and uses up no `superviseOnce`.
- [x] `Run.causes`, one for each kind with the latest time. Folding joins them. Test: three held failures with three causes are folded, and the wake names all three.
- [x] `told` in a window. `openWindow` adds to it if the window is open.
- [x] `isHeld` is `(isLate || repeats > 0)` and **every** kind in `run.causes` is in `told`. Tests: turns 5 to 7 with `connection`, `usage_limit`, `connection` after `connection` was told, folded, are not held; the same without the `usage_limit` are; a late signal with a kind that was told is held, and with a new one is not.
- [x] Tests for each row of the table in section 3, for causes that alternate, for another time with the same kind, and for a successor in the role.
- [x] Windows, runs, sessions and signals from before the change can be read. A window without `told` counts as `{ other }`. Tests: after the update a repeat with `other` is held, and one with `usage_limit` wakes once.
- [x] `failure_explained` changes neither the clock of `silent` nor `ready`.
- [x] Nothing in `ono-otp` or `ono-worker` compares `resetsAt` with the clock.

## Both

- [x] Drive models that run `ono-otp` against `specs/failure-causes.spock`, with a control for each rule that it can break alone.
- [x] `ORCHESTRATOR_CONTRACT` in `context.rs` says that `resets` is only information, and names the timer and another harness. It still fits the limit of the hook's context.
- [x] RFD 0004: the hold and the first point of "Limits" refer here.
- [x] README: the causes, and a row for this RFD.
- [x] An older `ono-worker` gets an event without a meaning for `failure_explained`, and nothing behind it before its `hello`. Test: one without `causes`, one without `recovery` and one that says no `hello`.
- [x] With real agents and a local model: a connection that is cut, in each harness (`why_a_turn_failed`). Also a rate limit in all but `agy`, which tries that again for over two minutes, and a usage limit in all but Claude Code, which tells one apart only with a subscription.
- [ ] The first real usage limit is compared with the measurements.
