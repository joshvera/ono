# RFD 0004 implementation checklist

Design: [RFD0004-role-timer-and-silence.md](RFD0004-role-timer-and-silence.md). Nothing starts before the RFD is accepted. A comes first. B and C are independent of each other.

## Before code

- [x] What the alarm does after a restart and after failures, in the local `workerd` ([measurements](../research/2026-12-23-durable-object-alarms.md)).
- [x] `specs/role-timer.spock` checked, with a control for each rule.
- [ ] Review by another model.
- [ ] Agree with the lane for batched wakes (`feat/wake-batching-and-caps`) on who changes `place` and `merge` first. A silence and a timer have to stay removable from the mailbox one by one.

## A. The alarm

- [ ] `store.ts`: a commit that finds the stored time at or before now calls `setAlarm` again. Test, failing before the change: with real `workerd`, `alarm()` fails until the runtime gives up, then another input comes, and a later deadline is met.
- [ ] `account.ts`: `alarm()` catches, logs, and sets itself again in a minute.
- [ ] `mailbox.ts`: `deadline` takes further sources. Test for every source: after an alarm at its time, no deadline is left at or before now.

## B. Silence

- [ ] `Session.silence: { since, notBefore }` and `Supervision.toldSilence`, both optional in stored state. A session from before the change gets `since` when its host connects, which every host does after a deploy.
- [ ] `Project.silentAfter`. A stored project without it has 30 minutes.
- [ ] `events.ts`: `since` as in the table of section 1. Tests for each row, with `gap`, `subagents_ended` and an `unblocked` for an unknown record changing nothing, and with two blocks of which one is lifted.
- [ ] One function says which supervisions are due a signal. Both `deadline` and the alarm use it.
- [ ] `silent` in `Signal`, `describe` and `format`, `isReplaced`, and in `on` of `agents_supervise` and `superviseOn` of `agents_create`.
- [ ] `supervise` for a link that exists keeps `toldSilence`, and so does an explicit link that becomes the role's when its supervisor ends.
- [ ] Withdrawn on: every event that begins the clock anew, `agents_delete`, a promotion of the worker.
- [ ] Tests: a second supervisor of a silent worker, a move to another project, an orchestrator that is replaced in a long turn, a host that reconnects with `turn_ended` in its log, a delete that fails.
- [ ] `silentAfterMinutes` in `projects_create`, `projects_update` and project results.

## C. The timer

- [ ] `State.timers`, and `{ type: "timer" }` as a source of mail. The ID of a set is the ID of its message.
- [ ] `projects_timer_set` and `projects_timer_cancel`, `timers` in `projects_get`, and the error `too_many_timers`.
- [ ] Archiving a project withdraws its timers, and a timer's message that comes back to an archived project is dropped.
- [ ] Tests for each cell of the table in section 2, and for a set that is repeated because its answer was lost.
- [ ] With real `workerd`: set a timer, kill the process, start it again after the due time, and the message is delivered once.

## Both

- [ ] A drive model that runs `ono-otp` against `specs/role-timer.spock`, as for `supervision-v2.spock`.
- [ ] `ORCHESTRATOR_CONTRACT` in `context.rs` names `silent` and the timer, and still fits the limit of the hook's context.
- [ ] README: the tools and the signal.
- [ ] With real agents: a Claude Code worker that runs `sleep` for longer than a limit of 5 minutes is reported once, and a timer that is set before a handover reaches the successor.
