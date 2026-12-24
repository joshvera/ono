# RFD 0005 implementation checklist

Design: [RFD0005-role-timer-and-silence.md](RFD0005-role-timer-and-silence.md). Nothing starts before the RFD is accepted. A comes first. B and C are independent of each other.

## Before code

- [x] What the alarm does after a restart and after failures, in the local `workerd` ([measurements](../research/2026-12-23-durable-object-alarms.md)).
- [x] `specs/role-timer.spock` checked, with a control for each rule.
- [x] Review by another model: `REVISE`, with three P1 and three P2 findings. All six are worked in.
- [ ] Second review, of the revision.
- [ ] Agree with the lane for batched wakes (RFD 0004, `feat/wake-batching-and-caps`) on who changes `dispatch`, `place` and `merge` first, and on section 5 of the RFD. A silence and a timer have to stay removable from the mailbox one by one.

## A. The alarm

- [ ] `store.ts`: a commit that finds the stored time at or before now calls `setAlarm` again, for `Math.max(at, now)`. Test, failing before the change: with real `workerd`, `alarm()` fails until the runtime gives up, then another input comes, and a later deadline is met.
- [ ] `account.ts`: `async alarm(): Promise<void>` catches, logs, and awaits `this.ctx.storage.setAlarm(...)` for a minute later in the `catch`. Test, with real `workerd`: it fails once, and comes again without another input.
- [ ] `mailbox.ts`: `deadline` takes further sources. Test for every source: after an alarm at its time, no deadline is left at or before now (`the_alarm_rests`). For silence also with two supervisions that have the same reader, by the role and by its holder's session, and with a signal that the mailbox has already.

## B. Silence

- [ ] `Session.silence: { since, notBefore }` and `Supervision.toldSilence`, both optional in stored state. `silence` is `null` once it is over. Missing or `null`, nothing is due. Only a missing one is filled in when the host connects and the session is `working`, which covers sessions from before the change, since every host connects after a deploy.
- [ ] `Project.silentAfter`. A stored project without it has 30 minutes.
- [ ] `events.ts`: `since` as in the table of section 1. Tests for each row, with `gap`, `subagents_ended` and an `unblocked` for an unknown record changing nothing, and with two blocks of which one is lifted.
- [ ] One function says which supervisions are due a signal. Both `deadline` and the alarm use it.
- [ ] The alarm sets `toldSilence = since` on **every** supervision that was due, also if `signal()` skipped it because its reader has the message, or `place` found the message in the mailbox.
- [ ] `gate()` in `host.ts` sets `silence` to `null` when the gate opens, and withdraws the signal. Test: a settle answers `gateOpen` while `activeTurn` is still set, then another message is delivered, and no silence is reported.
- [ ] Withdrawing uses `forget()`, so that the attempt goes too. Test: a signal meets `Busy`, the turn ends, the orchestrator is ready, and nothing is sent.
- [ ] `silent` in `Signal`, `describe` and `format`, `isReplaced` (the same `since`, and `sessionStatus` is `working`), and in `on` of `agents_supervise` and `superviseOn` of `agents_create`.
- [ ] `supervise` for a link that exists keeps `toldSilence`. `end()` drops it from an explicit link that becomes the role's: today it copies all fields. Test: a named supervisor is told and ends, and the orchestrator is told once.
- [ ] Withdrawn on: every event that begins the clock anew or removes it, an open gate, `agents_delete`, a promotion of the worker.
- [ ] Tests: a second supervisor of a silent worker, a move to another project, an orchestrator that is replaced in a long turn, a host that reconnects with `turn_ended` in its log, a delete that fails.
- [ ] `silentAfterMinutes` in `projects_create`, `projects_update` and project results.

## C. The timer

- [ ] `State.timers`, and `{ type: "timer" }` as a source of mail. The ID of a set is the ID of its message.
- [ ] `projects_timer_set` and `projects_timer_cancel`. Both remove only messages that are not `frozen()`.
- [ ] The rules for `name`, `minutes` and `note`. Tests: a blank name, one with a line break, 64 and 65 characters, two spellings of one name, 0, 1.5 and 10,081 minutes, a blank note.
- [ ] `too_many_timers` as a `ContractError`, passed on as it is in `packages/ono-mcp/src/errors.ts`. Tests: the 21st is refused, a set that replaces one of 20 is not, and an unconfirmed one does not count.
- [ ] `timers` in `projects_get`, one entry for each name: `running`, else `waiting`, else `unconfirmed`.
- [ ] Test: a message has an attempt and the name is set again. The set answers `replaced: false`, `projects_get` shows one entry, and a cancel removes the new timer and answers `unconfirmed`.
- [ ] Archiving a project removes its timers and calls `forget()` for their messages, except those in `unresolved`. `isReplaced` drops one that comes back to an archived project. Test: a message meets `Busy`, the project is archived, the orchestrator is ready, and nothing is sent.
- [ ] Tests for each cell of the table in section 2, and for a set that is repeated because its answer was lost.
- [ ] With real `workerd`: set a timer, kill the process, start it again after the due time, and the message is delivered once.

## Both

- [ ] A drive model that runs `ono-otp` against `specs/role-timer.spock`, as for `supervision-v2.spock`.
- [ ] `ORCHESTRATOR_CONTRACT` in `context.rs` names `silent` and the timer, and still fits the limit of the hook's context.
- [ ] README: the tools and the signal.
- [ ] With real agents: a Claude Code worker that runs `sleep` for longer than a limit of 5 minutes is reported once, and a timer that is set before a handover reaches the successor.
