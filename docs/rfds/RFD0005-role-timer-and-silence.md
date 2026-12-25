# RFD 0005: silent workers, and a timer for the orchestrator role

- Status: Accepted, implemented in `packages/ono-otp`, `packages/ono-worker` and `packages/ono-mcp`
- Date: 2026-12-23
- Checklist: [RFD0005-implementation-checklist.md](RFD0005-implementation-checklist.md)
- Model: [`specs/role-timer.spock`](../../specs/role-timer.spock)
- Measurements: [2026-12-23-durable-object-alarms.md](../research/2026-12-23-durable-object-alarms.md)
- Related: [RFD 0004](RFD0004-wake-batching.md) (batched wakes), which was built first. Section 5 says how the two fit
- Changes RFD 0001: "Supervision", "The mailbox", and the verdict on timers in "Adding a tool"
- Changed by [RFD 0009](RFD0009-transcript-activity.md): a worker that writes to its transcript is not silent, for up to 3 hours

## Summary

Supervision reports what happened. It says nothing about a worker that hangs, because nothing happens. And an orchestrator that wants to look at something in an hour has only its own session's timer, which is gone when the role changes hands.

1. **A worker that has been working for 30 minutes without an event is reported once**, as `[Supervision: silent]`.
2. **`projects_timer_set` and `projects_timer_cancel`**: a message to the project's orchestrator role with a due time.
3. **Both use the one alarm that `ono-worker` has already**, and a mistake in how it was kept is repaired.

The rule behind 1: **silence is a fact about events, not a verdict about the worker.** The signal says how long nothing was heard. A long build looks the same as a hang, so the reader has to look.

The rule behind 2: **a timer belongs to the role.** Whoever holds the role when the message can be delivered gets it.

## 1. Silence

### When a worker is silent

`ono-otp` stores `silence: { since, notBefore }` for each session: when its current silence began, and until when a report has to wait. If it is missing or `null`, nothing is due. A supervision is due a signal when all of these hold:

- the session's status is `working` as `agents_list` shows it: a turn is open, nothing waits for a person, and it has not ended or been archived;
- its host is online;
- `since` is at least the limit ago, or the last write to the transcript if that was later, but no more than 3 hours of writing count ([RFD 0009](RFD0009-transcript-activity.md));
- this supervision has not been told of this silence;
- its reader is not the worker itself.

**What begins the clock anew:**

| Event | |
|---|---|
| `working` | a new turn |
| `turn_ended`, `ready`, `blocked`, `ended` | The worker is not silent any more, and `silence` is `null`. The clock begins with the next turn |
| **`onod` says that the gate is open** (`settled`, `cleared` or `confirmed`) | The same. No event comes with it, but the turn is over |
| `unblocked`, if it lifts the last block | the person has answered, and the turn goes on |
| `continued` | the agent was `ready` beside its shells, and goes on by itself |
| `resting` | see below |
| `gap`, `subagents_ended`, an `unblocked` for a block that nobody knows | **nothing.** They do not say that this turn has moved. An older `onod`'s gap arrives as such an `unblocked` |

A new link, a handover, a restart of `ono-worker` and a lost connection do not begin it anew either. Otherwise a connection that breaks every 20 minutes would hide a hang for good.

**Why an open gate ends it.** By itself an answer about the gate only sets `ready`, and `activeTurn` can be left over from before. `agents_list` then says `idle`. But the next delivery closes the gate, and the status is `working` again, with the `since` of a turn that is long over.
So it is not enough to look at the status: `silence` has to become `null`, and a waiting signal goes with it.

**A session from before this change** has no `silence` at all, so nothing is due. If it is `working` when its host connects, its silence begins then, or with its next event if that comes first. This is only for a missing `silence`. One that is `null` was ended, and stays so until the next turn.

**A worker that rests** has been reported as such after ten minutes ([RFD 0002](RFD0002-supervision-and-model-selection.md)). One that is `ready` beside its shells ([RFD 0001](RFD0001-ono-sendai-architecture.md#a-turn-that-rests-beside-its-shells)) is not silent, however long they run. That also holds while it takes no prompt, because one is on its way, a person's text is in its composer or `onod` holds the tab. Neither `resting` nor a delete that fails begins the clock then. What waits is reported as stuck. If it stays `working`, as while a subagent runs, it is reported as silent 30 minutes later, once. For a development server that is one message too many. Without it, an agent that
goes on after its rest and then hangs would never be reported, since going on is no event.

### The signal

```text
[Supervision: silent] 🔥 builder (mac:4f1c…)
nothing heard for 30 minutes in turn 9a2e… (a long job or a hang)
```

It is called `silent` and not `stalled`, because `ono` does not know that anything has stalled.

- **Once for each silence and supervision.** The supervision stores the `since` that it was told of, as `toldSilence`. So a second supervisor, or the orchestrator of another project that the worker is moved to, still hears of it, and the first does not hear twice.
  `agents_supervise` for a link that exists keeps what it was told.
- **One reader gets one message, and all its supervisions count as told.** The orchestrator can also supervise a worker by its session. `store()` in `roles.ts` then stores one message for both and skips the second supervision. Both get `toldSilence`. So does one whose
  message the mailbox has already. Otherwise the second stays due, and the alarm comes again for ever. The only supervision that is not marked is one whose reader is the worker itself, and that one is not due.
- **If a supervisor that was named ends**, its supervision goes to the role (`end()` in `roles.ts`), and `toldSilence` is not taken along: the orchestrator was never told. If the role supervises the worker already, that supervision stays as it is.
  A signal that still waits moves to the role too, with the same event ID, so the orchestrator does not get two.
- **It is withdrawn when it is over**, as a block is: by everything in the table that begins or removes the clock, by an archived session, and by a promotion of the worker itself. After a promotion the silence can go on. If the dropped signal was unread, it no longer counts as told, neither for the role nor for the old holder's own supervision, so whoever replaces the worker hears of it. A signal stays in the mailbox until a wake that names it is confirmed ([RFD 0004](RFD0004-wake-batching.md)), so none has to come back.
- **Withdrawing takes the signal out of the mailbox**, and before anything is sent, a wake that has nothing left to tell goes too (`tidy()` in `wakes.ts`). So a signal that has only met `Busy` is not sent again.
  If the text was being typed, the orchestrator may still read it, as today for a block. A wake that a person has to decide about (`unresolved`) stays.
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
| `projects_timer_set` | `projectId`, `name`, `minutes`, `note` | `{ timer: { name, note, dueAt }, replaced }` |
| `projects_timer_cancel` | `projectId`, `name` | `{ status: "cancelled" \| "unconfirmed" \| "not_found" }` |

| Argument | Rule |
|---|---|
| `name` | 1 to 64 characters after trimming, on one line: no control characters and no line or paragraph separators, since it is in the first line of the message. Two names are the same if they differ only in case or Unicode form, as for projects (`nameKey`). The spelling of the last set is shown |
| `minutes` | an integer from 1 to 10,080, a week |
| `note` | required, 1 to 2,000 characters and not blank. It can have several lines. Whoever gets it may not be the one who wrote it |

What breaks a rule is refused with `invalid_argument`, an unknown project with `not_found`, and a set in an archived project with `archived`.

There is no third tool for a list: `projects_get` shows `timers`, each with `name`, `note`, `dueAt` and a `state`. A new orchestrator reads its project anyway. **There is one entry for each name**, the first of these that exists:

| `state` | |
|---|---|
| `running` | not due yet |
| `waiting` | due, and its message is in the mailbox without an attempt |
| `unconfirmed` | its message has an attempt in `inFlight` or is in `unresolved`. Somebody may have it |

- **The caller chooses the name**, and there is one timer for each name in a project. Setting it again replaces it. So a call whose answer was lost can be repeated, which starts its minutes again, and after a compaction the orchestrator needs no ID that it has forgotten.
- **Minutes from now, not a time of day**, since agents are bad at knowing what time it is.
- **It fires once.** There is no repeat: whoever gets the message can set the next one, and a timer that nobody renews ends by itself.
- **At most 20 in a project**, running or waiting. Waiting ones count, or a vacant role would collect them without end. Unconfirmed ones do not, since the caller cannot remove them. **A set that replaces a timer is never refused for this**: count after the old one is removed.
- **The next one is refused with `too_many_timers`**, a `ContractError` of its own with the `limit`. `errors.ts` passes the code on as it is, like `already_exists`, and not as the `invalid_argument` of a limit in the `projects` family. Its message says to cancel one, and `retry` is `never`.
- **Anybody with the account's token can set one**, for any project. `ono-worker` does not know which agent calls. The same is true of `agents_prompt`.

Both pass the test in RFD 0001: they act on the role and the mailbox, and an agent cannot do it well itself, because its own timer ends with its session.

### From due to delivered

```text
[Timer: ci] Due 2026-12-23 14:32 UTC, set 45 minutes before, for the orchestrator of ono-sendai.
Check whether the nightly run is green, then merge #48.
```

When a timer is due, one commit removes it and puts its message into the mailbox, addressed to the role. From there it is mail like any other: it waits while the orchestrator is busy, its host is offline or the role is vacant, and goes to whoever holds the role then. Like a signal it is
stored even if the mailbox is full. An alarm can be late and a role vacant for days, so the message says when it was due, with the date.

| | The timer runs | Its message waits | It has an attempt (`inFlight`) | A person has to decide (`unresolved`) |
|---|---|---|---|---|
| `projects_timer_cancel` | removed: `cancelled` | removed: `cancelled` | stays: `unconfirmed` | stays: `unconfirmed` |
| `projects_timer_set` with the same name | `replaced: true` | `replaced: true` | stays, and the new timer runs beside it: `replaced: false` | the same |
| The project is archived | removed | removed | forgotten, with the attempt | stays. Dropped if it is released while the project is archived |
| The role changes hands, or becomes vacant | stays | stays, for the next holder | as for all mail to the role | as for all mail to the role |

**`cancelled` means that nobody will get it. `unconfirmed` means that somebody may**, as with `agents_cancel`. For that, a cancel and a set touch only messages without an attempt. One with an attempt is still in the mailbox, so looking there is not enough.

**One name can have two**: an old message with an attempt, and a new timer that was set since. A cancel then removes the new timer *and* answers `unconfirmed`, because of the old one. `not_found` is the answer if there is neither, also for a cancel that is repeated after its answer was lost.

**After `Busy` an attempt stays open today, even if nothing was typed.** So a timer's message that has met a busy orchestrator once can no longer be cancelled, until the rule for `Busy` in [RFD 0002](RFD0002-supervision-and-model-selection.md) is built. It is still delivered once. This lane does not wait for that rule.

**Archiving goes further than a cancel, and uses `forget()`** as a silence that is over does (section 1): `dispatch()` has then nothing to send again. It can, since it promises nobody that the message was not read. `place()` also drops a timer's message that comes back while its project is archived.
An archived project refuses new timers, and restoring it brings none back that were removed.

## 3. One alarm

A Durable Object has one alarm. `ono-otp` computes the earliest deadline from the state and asks for it when that changes, and `ono-worker` keeps the earliest time that was asked for. That stays. `deadline` in `alarm.ts` has two more sources, the running timers and
the supervisions that are due a signal, beside the attempts, receipts, kept mail and windows of before. When the alarm comes, everything that is due is handled in one commit, which also asks for the next one.

Four rules keep it right. The first two exist:

1. **The earlier time wins.** An input can ask for its own time only, as a receipt does.
2. **After an alarm, the next one is always asked for.**
3. **What an alarm handles is no longer due afterwards.** Each source has to guarantee that. If not, the alarm comes again at once, for ever. For silence it means that *every* supervision that was due is marked, also one that got no message of its own (section 1).
4. **An alarm that is overdue is set again** by the next commit, for `Math.max(at, now)`, since Cloudflare does not say what it does with a time in the past. This is new, and repairs a mistake that was there before.

**The mistake.** The runtime gives up on an alarm after seven failures, on Cloudflare and in the local `workerd`. `store.ts` did not notice: it still had the old time, found it earlier than everything else, and never called `setAlarm` again. That account then had no alarm for good
([measurements](../research/2026-12-23-durable-object-alarms.md)). It takes two and a half minutes of failures, and no case of it is known. But a lost timer is silent, so it is worth the one condition. In addition `alarm()` catches its own errors, logs them and tries again in a minute, so that
an account without other inputs recovers too. For that it becomes `async alarm(): Promise<void>` and awaits `this.ctx.storage.setAlarm(...)` in the `catch`. If that fails too, `alarm()` fails, and the runtime tries again.

The alarm survives a restart. Cloudflare promises it, and in the local `workerd` it was measured: an alarm that came due while the process was dead came when it ran again, without any request.

**Nothing changes in `onod`**, except the orchestrator's contract, which names the new signal and the timer. An older `onod` works.

## 4. What the model checks

`specs/role-timer.spock` has one worker, supervised by the role and by a session, a role that the worker or others can hold or nobody, timers under one name, today's deadlines as one more, and the alarm as the runtime has it beside what `ono-worker` stored about it. Time is a counter. An alarm can be
late, come again, or be given up on. The connection can break, and `onod`'s log then arrives later. An attempt that met `Busy` stays open and is sent again without a look at the mailbox, as in `mailbox.ts`.

All 53 expectations match. Fourteen models are searched in full and hold. Seven of them are the design:

| Model | States | Shows |
|---|--:|---|
| `silence` | 798,872 | A silence is told once, only when it is true, and no message about one that is over waits or is sent again. The alarm is set for the earliest deadline or before, and rests after it was handled |
| `two_supervisions` | 37,859 | The same with a second supervision by a session, which can hold the role as well, and can end. No broken connections or deletes |
| `role_timer` | 107,991 | With three timers under one name and today's deadlines: each fires once and not early, and runs, waits, was given to the role's holder or was withdrawn, never two of these. Nobody gets one that was `cancelled`, and none is sent for an archived project |
| `one_alarm_for_all` | 2,489,120 | Both together, with one timer and a shorter clock |
| `silence_is_reported` | 586,048 | If a due alarm comes at some point and other inputs go on, a silence that somebody should hear of is told, also if the runtime gave up on an alarm once |
| `both_supervisors_hear` | 37,657 | The same for two supervisions, and for the role after the session that was named has ended |
| `timers_fire` | 28,869 | The same for a timer that is due |

Thirty-one more each drop one rule and must fail:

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
| All supervisions of a reader are told together | the alarm comes again for ever |
| What a named supervisor was told is not the role's | the orchestrator hears nothing |
| An unread signal that a promotion drops does not count as told | the worker is replaced while it still hangs, and nobody hears of it |
| An open gate ends the silence | the orchestrator hears of a worker that has finished |
| Withdrawing a silence reaches its attempt | it is sent again after `Busy`, although it is over |
| Archiving reaches the attempt of a timer | it is sent again after `Busy` for an archived project |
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
| An overdue alarm is set again | no timer ever fires again. This was the code before |

Eight show that the interesting cases happen: a successor gets a timer, one waits for a vacant role, one is cancelled while it waits, one alarm handles a silence and a timer, a silence is reported after a reconnect, a worker that loses the role
is due a report, two supervisors are both told, and an alarm that was given up on comes back.

The model corrected one thing: the first version always asked for the earliest of all deadlines, and then rule 1 of section 3 could be dropped without harm. It is needed because `Machine.issue` asks only for its own.

**The other seven drive the shipped code.** Spock picks steps, `packages/ono-otp/drive/role-timer.mjs` turns them into inputs, and what `ono-otp` then has is compared with the model. They leave out what other drives cover (handovers during an attempt, wakes that are
given up on) and what no command does. The runtime's alarm and what `Store.commit` does with it belong to the driver. The real ones are tested in `packages/ono-worker`, with `workerd`'s own alarm. Twenty-five controls each break one rule in the shipped code, and all are noticed.

**Not modeled:** more than one worker, timer name or attempt at a time; a text that is being typed when its message is forgotten, which the orchestrator may still read; a change of the limit, or a move to another project (both follow from what is stored where); the rules for names, the limit of 20 and
the answers of the tools; what `projects_get` shows; a connection that has died and is not yet noticed; how an attempt is typed, given up on and released, and that a session takes a message once (`delivery.spock`); that a wake tells several signals (`wake-batching.spock`); `alarm()` catching its own errors; the clock of the machine being set back.

## 5. With batched wakes

[RFD 0004](RFD0004-wake-batching.md) was built first, so this adapts to it:

- **A silence is a signal**, so it is a line in a wake, in the short format of RFD 0004. It is never held as a repeat. A worker with a silence is ranked after failures and before completions: it may need somebody, and a completion does not.
- **A wake that is open is fixed**, also after `Busy`. A silence that ends is treated as a block that ends: it leaves the mailbox. If the wake tells nothing else, it is not sent again. If it also tells of other workers, its text stays as it is and still names the silence.
  That is the price of a wake about several workers.
- **A timer is not a signal.** It goes alone, like a prompt. If `onod` could not confirm it, a person decides, and it is not told again without one.

## 6. Decided

These were questions for the review, which confirmed all five answers.

| | |
|---|---|
| Is a worker that rests reported as silent as well? | Yes, once. See section 1 |
| Is the limit a setting of the supervision instead of the project? | No. Two limits for one worker need two clocks, and nobody has asked for it |
| Is `silent` on for supervisions without `on`? | Yes. Otherwise nobody who needs it has it |
| Is there a timer that repeats? | No. It would go on in a project that nobody looks at |
| Does `ono-web` show a silent worker? | Later. It is not needed for either goal |

## Alternatives

- **`onod` watches for silence.** It is closer to the agent. But it restarts, can be offline, and does not know who supervises whom. It would also need a new event and an update on every machine.
- **Looking at the agent's screen or its processes** to tell a hang from a long job. RFD 0001 rules out reading the screen, and a hung agent often has running processes.
- **Silence as a timer that is set with each turn.** One mechanism less, but every turn of every worker would write and remove a timer, and the timer would need all the conditions of section 1 anyway.
- **A cron in the harness.** It belongs to the session, which is the problem.
- **`agents_prompt` with a delay.** It addresses an agent and not the role, and would show the prompt as queued for hours.
