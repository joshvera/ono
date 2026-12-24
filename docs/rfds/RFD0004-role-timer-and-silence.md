# RFD 0004: silent workers, and a timer for the orchestrator role

- Status: Draft
- Date: 2026-12-23
- Checklist: [RFD0004-implementation-checklist.md](RFD0004-implementation-checklist.md)
- Model: [`specs/role-timer.spock`](../../specs/role-timer.spock)
- Measurements: [2026-12-23-durable-object-alarms.md](../research/2026-12-23-durable-object-alarms.md)
- Changes RFD 0001: "Supervision", "The mailbox", and the verdict on timers in "Adding a tool"

## Summary

Supervision reports what happened. It says nothing about a worker that hangs, because nothing happens. And an orchestrator that wants to look at something in an hour has only its own session's timer, which is gone when the role changes hands.

1. **A worker that has been working for 30 minutes without an event is reported once**, as `[Supervision: silent]`.
2. **`projects_timer_set` and `projects_timer_cancel`**: a message to the project's orchestrator role with a due time.
3. **Both use the one alarm that `ono-worker` has already**, and a mistake in how it is kept today is repaired.

The rule behind 1: **silence is a fact about events, not a verdict about the worker.** The signal says how long nothing was heard. A long build looks the same as a hang, so the reader has to look.

The rule behind 2: **a timer belongs to the role.** Whoever holds the role when the message can be delivered gets it.

## 1. Silence

### When a worker is silent

`ono-otp` stores `since` for each session: when its current silence began. A supervision is due a signal when all of these hold:

- the session's status is `working` as `agents_list` shows it: a turn is open, nothing waits for a person, and it has not ended or been archived;
- its host is online;
- `since` is at least the limit ago;
- this supervision has not been told of this silence;
- its reader is not the worker itself.

**What begins the clock anew:**

| Event | |
|---|---|
| `working` | a new turn |
| `turn_ended`, `ready`, `blocked`, `ended` | The worker is not silent any more. The clock begins with the next turn |
| `unblocked`, if it lifts the last block | the person has answered, and the turn goes on |
| `resting` | see below |
| `gap`, `subagents_ended`, an `unblocked` for a block that nobody knows | **nothing.** They do not say that this turn has moved. An older `onod`'s gap arrives as such an `unblocked` |

A new link, a handover, a restart of `ono-worker` and a lost connection do not begin it anew either. Otherwise a connection that breaks every 20 minutes would hide a hang for good.

**A worker that rests** has been reported as such after ten minutes ([RFD 0002](RFD0002-supervision-and-model-selection.md)). If it stays `working`, it is reported as silent 30 minutes later, once. For a development server that is one message too many. Without it, an agent that
goes on after its rest and then hangs would never be reported, since going on is no event.

### The signal

```text
[Supervision: silent] 🔥 builder (4f1c…), supervision 9a2e…
Still in a turn, and nothing heard for 30 minutes: no end, no question, no new turn. It may be a long job or a hang.
Use agents_get(agentId: "4f1c…") or agents_history(agentId: "4f1c…") to inspect.
```

It is called `silent` and not `stalled`, because `ono` does not know that anything has stalled.

- **Once for each silence and supervision.** The supervision stores the `since` that it was told of. So a second supervisor, or the orchestrator of another project that the worker is moved to, still hears of it, and the first does not hear twice.
  `agents_supervise` for a link that exists keeps what it was told.
- **It is withdrawn when it is over.** As with a block, any event that begins the clock anew takes the waiting signal out of the mailbox, and so do an archived session and a promotion of the worker itself. A signal that comes back from an attempt is checked the same way. One that has
  been typed cannot be taken back.
- **It is never merged**, struck by a read, silenced by `quiet`, or counted for `once`.
- **`on` gets a fourth value, `silent`.** A supervision without `on` has it. One that lists its events gets only those, as today.
- Its event ID is made from the session and `since`, so the mailbox recognizes a repeat.

### Three cases that need care

**The host was offline.** Silence then says something about the connection. Nothing is reported while the host is offline. After it is back, `ono-worker` waits one more minute, so that `onod` can send what it has logged. Only the report waits: `since` stays. After a laptop has slept, a worker in
a long turn can be reported although it slept too. That is one signal too many, and not one too few.

`ono-worker` notices a dead connection after up to 90 seconds. `alarm()` looks for one before it does anything else, as today, so a wrong report needs a connection that died in the last 90 seconds of the 30 minutes.

**The worker holds the role.** An orchestrator does not supervise itself, so its links are not due while it holds the role. It is important that they do not count as told: a silent orchestrator that is replaced is then reported to its successor at once. They must not ask for an
alarm either, or it would come again and again with nothing to do.

**A delete that fails.** The session was archived, its signal withdrawn, and now it is back. It begins a new silence.

### The limit

`silentAfterMinutes` on `projects_create` and `projects_update`: 5 to 1,440, or `null` for never. Without it, and for a worker in no project, it is 30. The due time is computed from `since` and is not stored, so a new limit counts at once, also for a silence that has begun.

Thirty minutes is a guess, to be adjusted with use. Every turn that takes longer costs one message.

## 2. The timer

### Tools

| Tool | Arguments | Answer |
|---|---|---|
| `projects_timer_set` | `projectId`, `name`, `minutes` (1 to 10,080, a week), `note` (up to 2,000 characters) | `{ timer: { name, note, dueAt }, replaced }` |
| `projects_timer_cancel` | `projectId`, `name` | `{ status: "cancelled" \| "unconfirmed" \| "not_found" }` |

There is no third tool for a list: `projects_get` shows `timers`, with `state: "running" | "waiting"`. A new orchestrator reads its project anyway.

- **The caller chooses the name**, and there is one timer for each name in a project. Setting it again replaces it. So a call whose answer was lost can be repeated, which starts its minutes again, and after a compaction the orchestrator needs no ID that it has forgotten.
- **Minutes from now, not a time of day**, since agents are bad at knowing what time it is.
- **It fires once.** There is no repeat: whoever gets the message can set the next one, and a timer that nobody renews ends by itself.
- **At most 20 in a project**, running or waiting. The next one is refused with `too_many_timers`. Waiting ones count, or a vacant role would collect them without end.
- **Anybody with the account's token can set one**, for any project. `ono-worker` does not know which agent calls. The same is true of `agents_prompt`.

Both pass the test in RFD 0001: they act on the role and the mailbox, and an agent cannot do it well itself, because its own timer ends with its session.

### From due to delivered

```text
[Timer: ci] Due at 14:32 UTC, set 45 minutes before, for the orchestrator of ono-sendai.
Check whether the nightly run is green, then merge #48.
```

When a timer is due, one commit removes it and puts its message into the mailbox, addressed to the role. From there it is mail like any other: it waits while the orchestrator is busy, its host is offline or the role is vacant, and goes to whoever holds the role then. Like a signal it is
stored even if the mailbox is full. An alarm can be late, so the message says when it was due.

| | The timer runs | Its message waits | An attempt is out, or unconfirmed |
|---|---|---|---|
| `projects_timer_cancel` | removed: `cancelled` | removed: `cancelled` | stays: `unconfirmed` |
| `projects_timer_set` with the same name | replaced | replaced | the old message can still arrive, and the new timer runs |
| The project is archived | removed | removed | dropped if it comes back |
| The role changes hands, or becomes vacant | stays | stays, for the next holder | as for all mail to the role |

`cancelled` means that nobody will get it. `unconfirmed` means that somebody may have it, as with `agents_cancel`. Today an attempt stays open after `Busy`, also if nothing was typed. So a timer's message that has met a busy orchestrator once can no longer be cancelled, until
the rule for `Busy` in [RFD 0002](RFD0002-supervision-and-model-selection.md) is built. It is still delivered once. An archived project refuses new timers, and restoring it brings none back.

## 3. One alarm

A Durable Object has one alarm. `ono-otp` computes the earliest deadline from the state and asks for it when that changes, and `ono-worker` keeps the earliest time that was asked for. That stays. `deadline` in `mailbox.ts` gets two more sources, the running timers and
the supervisions that are due a signal, beside the attempts, receipts and kept mail of today. When the alarm comes, everything that is due is handled in one commit, which also asks for the next one.

Four rules keep it right. The first two exist:

1. **The earlier time wins.** An input can ask for its own time only, as a receipt does.
2. **After an alarm, the next one is always asked for.**
3. **What an alarm handles is no longer due afterwards.** Each source has to guarantee that. If not, the alarm comes again at once, for ever.
4. **An alarm that is overdue is set again** by the next commit. This is new, and repairs a mistake that is there today.

**The mistake.** The runtime gives up on an alarm after seven failures, on Cloudflare and in the local `workerd`. `store.ts` does not notice: it still has the old time, finds it earlier than everything else, and never calls `setAlarm` again. That account then has no alarm for good
([measurements](../research/2026-12-23-durable-object-alarms.md)). It takes two and a half minutes of failures, and no case of it is known. But a lost timer is silent, so it is worth the one condition. In addition `alarm()` catches its own errors, logs them and tries again in a minute, so that
an account without other inputs recovers too.

The alarm survives a restart. Cloudflare promises it, and in the local `workerd` it was measured: an alarm that came due while the process was dead came when it ran again, without any request.

**Nothing changes in `onod`**, except the orchestrator's contract, which should name the new signal and the timer. An older `onod` works.

## 4. What the model checks

`specs/role-timer.spock` has one worker, a role that the worker or others can hold or nobody, timers under one name, today's deadlines as one more, and the alarm as the runtime has it beside what `ono-worker` stored about it. Time is a counter. An alarm can be late, come again, or be given up on.
The connection can break, and `onod`'s log then arrives later.

Five models are searched in full and hold:

| Model | States | Shows |
|---|--:|---|
| `silence` | 617,686 | A silence is told once, only when it is true, and no message about one that is over waits. The alarm is set for the earliest deadline or before, and rests after it was handled |
| `role_timer` | 68,727 | With three timers under one name and today's deadlines: each fires once and not early, and runs, waits, was given to the role's holder or was withdrawn, never two of these. Nobody gets one that was `cancelled` |
| `one_alarm_for_all` | 1,663,012 | Both together, with one timer and a shorter clock |
| `silence_is_reported` | 450,096 | If a due alarm comes at some point and other inputs go on, a silence that somebody should hear of is told, also if the runtime gave up on an alarm once |
| `timers_fire` | 20,517 | The same for a timer that is due |

Twenty-five more each drop one rule and must fail:

| Rule dropped | What breaks |
|---|---|
| Once for each silence | the same silence is told again |
| A blocked worker is not silent | it is reported, though its block was |
| Nothing is reported while the host is offline | a worker that has long finished is reported |
| A reconnect waits for the log | the same |
| A reconnect keeps the clock | a hang behind a bad connection is never reported |
| The clock is stored | a hang is never reported if `ono-worker` restarts often enough |
| Only events about the turn count | a hang is never reported if something else keeps happening |
| A silence that is over is withdrawn | the orchestrator hears of a worker that has moved on |
| A message that returns is checked | the same |
| An orchestrator's own links ask for no alarm | the alarm comes again for ever |
| They do not count as told | an orchestrator that was replaced while it hung is never reported |
| Told is stored with the supervision | a new supervisor hears nothing |
| A failed delete begins a new silence | the withdrawn signal is lost |
| Firing is one commit | a timer fires twice |
| Only what is due fires | another deadline's alarm fires a timer early |
| The timer is the role's | it is gone after a handover |
| It waits while the role is vacant | it is lost |
| A cancel reaches the mailbox | a cancelled timer is delivered |
| A cancel leaves an attempt alone | the same, after the answer was `cancelled` |
| Setting a name again replaces it | two timers have one name |
| Archiving withdraws | an archived project wakes its orchestrator |
| Only the role's holder settles a message | the successor never hears of it |
| The earlier time wins | a deadline has no alarm |
| After an alarm, ask for the next | the same |
| An overdue alarm is set again | no timer ever fires again. This is the code of today |

Seven show that the interesting cases happen: a successor gets a timer, one waits for a vacant role, one is cancelled while it waits, one alarm handles a silence and a timer, a silence is reported after a reconnect, a worker that loses the role is due a report, and an alarm that was given up on comes back.

The model corrected one thing: the first version always asked for the earliest of all deadlines, and then rule 1 of section 3 could be dropped without harm. It is needed because `Machine.issue` asks only for its own.

**Not modeled:** that an attempt stays open after `Busy` (in the model the message is back in the mailbox and can be cancelled, which allows more); more than one worker, timer name or supervision at a time; explicit supervisors; a change of the limit, or a move to another project (both follow from what is stored where); the limit of 20; a connection that has died and is not yet noticed; how an attempt is
typed, given up on and released, and that a session takes a message once (`delivery.spock`); `alarm()` catching its own errors; the clock of the machine being set back.

## 5. Questions for the review

| | Proposed answer |
|---|---|
| Should a worker that rests be reported as silent as well? | Yes, once. See section 1 |
| Should the limit be a setting of the supervision instead of the project? | No. Two limits for one worker need two clocks, and nobody has asked for it |
| Should `silent` be on for supervisions without `on`? | Yes. Otherwise nobody who needs it has it |
| Is a timer that repeats needed? | No. It would go on in a project that nobody looks at |
| Should `ono-web` show a silent worker? | Later. It is not needed for either goal |

## Alternatives

- **`onod` watches for silence.** It is closer to the agent. But it restarts, can be offline, and does not know who supervises whom. It would also need a new event and an update on every machine.
- **Looking at the agent's screen or its processes** to tell a hang from a long job. RFD 0001 rules out reading the screen, and a hung agent often has running processes.
- **Silence as a timer that is set with each turn.** One mechanism less, but every turn of every worker would write and remove a timer, and the timer would need all the conditions of section 1 anyway.
- **A cron in the harness.** It belongs to the session, which is the problem.
- **`agents_prompt` with a delay.** It addresses an agent and not the role, and would show the prompt as queued for hours.
