# RFD 0002 implementation checklist

Design: [RFD0002-supervision-and-model-selection.md](RFD0002-supervision-and-model-selection.md). Nothing starts before the RFD is accepted. The three parts can ship apart, and
effort is the smallest. In each, `ono-worker` is deployed before `onod`, so that it knows the new events.

## Before code

- [ ] Model `Busy` closing an attempt in `specs/delivery.spock` or `specs/ono-otp.spock`: with replies lost and commands repeated, no late copy of the old attempt is typed as well. If that fails, keep the attempt and
  accept that such a message does not merge.
- [ ] Probe Claude Code, Codex and Pi with the real program and a local model, and record the version. A harness that fails any of these gets no receipts:
  - [ ] The hook tells a subagent's call from the session's own.
  - [ ] The last line of an answer is the same in the hook and in the next request to the model: for short answers, for ones just below and above the harness's limit, for very long ones, and with a lower limit
    in its configuration. Where the model does not get it, the hook must not report it.
  - [ ] Stop the turn after the hook has run and before the next request. The request after that still has the answer.
  - [ ] Pi: a script that returns only the token, only part of the record, or the record followed by other text does not count.
- [ ] Probe Codex's `PostToolUse` with the hook trust that `ono hooks install` sets up.

## A. Effort

- [x] `ono-harnesses`: `enum Effort`, `LaunchRequest.effort`, and all four adapters, for start and resume. Tests assert the full argument list.
- [x] `ono-otp`: `Effort` and `effort` on `agents_create`; `Session.requested`; a wake copies it.
- [x] `ono-mcp`: `effort` in the schema. Its description says that a model may not have every level. `requested` in `agents_get` and `agents_list`.
- [x] `onod`: `Opening::AgentsCreate.effort`, `Opening::AgentsWake { model, effort }`, `OpenTab.effort`. It says on connect that it knows `effort`; `ono-worker` answers `unsupported` without that.
- [x] Codex with only an effort: it gets the last model in the conversation's transcript with it, on a wake and for `agents_create` with a `sessionId`. Tests with the real Codex, also where a newer session changed the model and after `onod` restarted.
- [x] An unanswered open is not repeated to an `onod` that would misread it. It waits for one that knows `effort`.
- [x] Stored state from before the change reads as `requested: { model: null, effort: null }`.
- [x] Tests: `effort: "ultra"` is refused and opens nothing. The digest of a call without `effort` is the same as before. The same key with another effort is `idempotencyConflict`.
- [x] With the real agents and a local model: the level is in the request after a start and after a wake.

## B. Which turns signal

- [ ] `quiet` on `agents_prompt`, stored with the submission and part of the digest.
- [ ] `ono-otp`: no signal for a plain completion linked to a quiet submission. Signals name the `requestId`.
- [ ] `once` is used up only by the session's end, or by a plain completion that is linked to a submission that is not quiet, or that has no link while no quiet attempt is in doubt.
- [ ] `ono-otp` stores the doubt by session and attempt when it sends a quiet prompt, apart from `inFlight`, `unresolved` and the submission. Only its own link, a `Busy` that closes the attempt, or the session's end
  removes it. A link for an attempt that was given up still makes its turn quiet.
- [ ] `onod`: `Stop` hooks for Claude Code and `agy`, the ten-minute timer, `resting { turn }`. The time is injected in tests. After a restart the timer starts again only with a new hook.
- [ ] Tests: a quiet turn that fails, asks, blocks, or whose link comes late still signals. A `once` supervision survives a block, a failure and a quiet turn.
- [ ] Test: with `once`, a quiet prompt starts a turn without a link, its attempt becomes unconfirmed, and a person chooses `resend`. The first turn completes: it signals and `once` stays. A requested turn completes:
  it signals too. The same with `release`, with `read`, and with the link of the first attempt arriving after the resend.
- [ ] Test: with `once`, a quiet turn ends before its link arrives, then a requested turn completes. Both signal. The first prompt of `agents_create` uses `once` up.
- [ ] With the real Claude Code and `agy`: one signal for a turn with a short job, and one `resting` for a job that does not end.

## C. Merging and receipts

- [ ] `ono-otp`: a signal's source holds several events. Deduplication, a promotion's drop of own mail, and the return of a released message work with all of them.
- [ ] Merge into the last waiting message of the same worker and supervision, without an open attempt, up to twenty turns.
- [ ] `ono-worker`: the record as the last line of `agents_submission`, at most 512 bytes, kept for a day. `agents_history` follows in Phase 4 of RFD 0001.
- [ ] `ono-harnesses`: the hook after a tool call for Claude Code and Codex, and `tool_result` in Pi's extension, outermost tool only. `onod` sends `received { session, record }`, best effort, and only for tested versions.
- [ ] `ono-otp`: strike the named turn if the record matches what was issued and the session is the recipient now. Tests: a changed worker, turn, outcome, request or token; a record replayed by another session.
- [ ] A drive model that runs `ono-otp` against `specs/supervision-v2.spock`, as for the other specs.
- [ ] Tests: each control in the spec has a test that fails without its rule.
- [ ] With real agents: a busy Claude Code orchestrator gets one message for three turns, and none for a turn that it polled. Then with a lost connection, and with a handover in between: the signal arrives.
