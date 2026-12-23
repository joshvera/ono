# RFD 0002 implementation checklist

Design: [RFD0002-supervision-and-model-selection.md](RFD0002-supervision-and-model-selection.md). Nothing starts before the RFD is accepted. The three parts can ship apart, and
effort is the smallest. In each, `ono-worker` is deployed before `onod`, so that it knows the new events.

## Before code

- [ ] Model `Busy` closing an attempt in `specs/delivery.spock` or `specs/ono-otp.spock`: with replies lost and commands repeated, no late copy of the old attempt is typed as well. If that fails, keep the attempt and
  accept that such a message does not merge.
- [ ] Probe, for each of Claude Code, Codex and Pi: does the hook after a tool call tell a subagent's call from the session's own? Without that, no receipts for that harness.
- [ ] Probe Codex's `PostToolUse` with the hook trust that `ono hooks install` sets up.

## A. Effort

- [ ] `ono-harnesses`: `enum Effort`, `LaunchRequest.effort`, and all four adapters, for start and resume. Tests assert the full argument list.
- [ ] `ono-otp`: `Effort` and `effort` on `agents_create`; `Session.requested`; a wake copies it. A Codex session with only an effort wakes with neither.
- [ ] `ono-mcp`: `effort` in the schema. Its description says that a model may not have every level. `requested` in `agents_get` and `agents_list`.
- [ ] `onod`: `Opening::AgentsCreate.effort`, `Opening::AgentsWake { model, effort }`, `OpenTab.effort`. It says on connect that it knows `effort`; `ono-worker` answers `unsupported` without that.
- [ ] Stored state from before the change reads as `requested: { model: null, effort: null }`.
- [ ] Tests: `effort: "ultra"` is refused and opens nothing. The digest of a call without `effort` is the same as before. The same key with another effort is `idempotencyConflict`.
- [ ] With the real agents and a local model: the level is in the request after a start and after a wake.

## B. Which turns signal

- [ ] `quiet` on `agents_prompt`, stored with the submission and part of the digest.
- [ ] `ono-otp`: no signal for a plain completion linked to a quiet submission. Signals name the `requestId`.
- [ ] `once` is used up only by a plain completion or the session's end.
- [ ] `onod`: `Stop` hooks for Claude Code and `agy`, the ten-minute timer, `resting { turn }`. The time is injected in tests. After a restart the timer starts again only with a new hook.
- [ ] Tests: a quiet turn that fails, asks, blocks, or whose link comes late still signals. A `once` supervision survives a block, a failure and a quiet turn.
- [ ] With the real Claude Code and `agy`: one signal for a turn with a short job, and one `resting` for a job that does not end.

## C. Merging and receipts

- [ ] `ono-otp`: a signal's source holds several events. Deduplication, a promotion's drop of own mail, and the return of a released message work with all of them.
- [ ] Merge into the last waiting message of the same worker and supervision, without an open attempt, up to twenty turns.
- [ ] `ono-worker`: the closing line and receipt on `agents_submission`; receipts kept for a day. `agents_history` follows in Phase 4 of RFD 0001.
- [ ] `ono-harnesses`: the hook after a tool call for Claude Code and Codex, and `tool_result` in Pi's extension, outermost tool only. `onod` sends `received { session, receipt }`, best effort.
- [ ] `ono-otp`: strike the named turns if the session is the recipient now.
- [ ] A drive model that runs `ono-otp` against `specs/supervision-v2.spock`, as for the other specs.
- [ ] Tests: each control in the spec has a test that fails without its rule.
- [ ] With real agents: a busy Claude Code coordinator gets one message for three turns, and none for a turn that it polled. Then with a lost connection, and with a handover in between: the signal arrives.
