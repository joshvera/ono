# RFD 0007: the orchestrator hears of a stuck prompt

- Status: Implemented. One check with real agents is open
- Date: 2026-12-24
- Checklist: [RFD0007-implementation-checklist.md](RFD0007-implementation-checklist.md)
- Model: [`specs/stuck-prompt.spock`](../../specs/stuck-prompt.spock)
- Builds on [RFD 0004](RFD0004-wake-batching.md) (batched wakes) and [RFD 0005](RFD0005-role-timer-and-silence.md) (silence, timers and the one alarm)

## Summary

`onod` pastes nothing unless the composer is clearly empty, and never types a prompt twice that it could not confirm. That is right, but a prompt can then wait for as long as a person's draft sits there. `ono-web` shows this to a person after a minute. The orchestrator that sent the prompt hears nothing, and has to think of asking `agents_submission`. The silence alert does not help: it needs a worker that is in a turn, on a host that is online.

1. **A prompt that has been stuck for 5 minutes is reported to the project's orchestrator role**, as a line of the usual wake: `[Supervision: stuck]`.
2. **Once for each cause of each prompt**, so an orchestrator role hears of one prompt at most three times.
3. **It uses the alarm that `ono-worker` has already.** Nothing runs on a machine, and `onod` needs no change to work with it.

[RFD 0012](RFD0012-waiting-prompts.md) adds a notice of another kind for prompts that wait behind a long turn. The rule here stays as it is.

The rule behind 1: **waiting for a turn is normal, and waiting for somebody is not.** A prompt behind a turn goes in when the turn ends. A prompt that is stuck goes in only once somebody does something.

## 1. When a prompt is stuck

A prompt counts if it was sent with `agents_prompt` to a session that has not ended or been archived, and is in `mailbox`, `inFlight` or `unresolved`. Wakes, timers and prompts for the role itself do not count: their reader is the orchestrator, and it cannot be told about its own tab.

**The cause is the first of these that holds**, worked out from the state alone:

| | Cause | When | What helps |
|--:|---|---|---|
| 1 | `unconfirmed` | the prompt is in `unresolved` | a person says in `ono-web` whether the agent got it |
| 2 | `offline` | the host is offline | the machine comes back, or the work goes elsewhere |
| | **none** | **the worker is in a turn, or waits for a person** (`sessionStatus` says `working` or `input_required`) | nothing is wrong. A question is reported as `blocked` already |
| 3 | `composer` | `refusals` has the session (`Busy(composer)`), or `uncleared` does (`held`, `dirty` or `submitted`) | a person looks at the tab |
| | none | anything else: the prompt is on its way | |

**The order matters twice:**

- **`unconfirmed` comes before the turn.** Such a prompt is not in the queue any more, and no turn brings it back. If a turn hid it, a worker that goes on with other prompts would hide it for good. So this is reported during a turn too. It is not the false alarm that the turn's row is there to prevent.
- **`offline` comes before the turn as well.** What `ono-worker` last heard of a worker on an offline host proves nothing. A laptop that was shut during a turn would otherwise count as working until it is opened.

**A turn that is over can look open.** After a restart of the host, `activeTurn` can be stale. While the gate is open, `sessionStatus` says `idle` all the same. But the delivery of the very prompt that is watched shuts the gate, and then it says `working` again. That the gate was open is remembered by the worker's `silence` (RFD 0005), which is `null` then. So `working` counts only if `silence` is not `null`. A question of a subagent can outlast the turn, and counts without one.

### The clock

Each prompt that waits has an entry: `{ worker, project, cause, since, notBefore, told }`. `project` is `null` for a worker without one. After every input, `ono-otp` works out the cause anew and compares it with the entry. It does not look for the event that changed it. So no place in the code can forget to start or stop a clock.

- **`since` is when the prompt became stuck, for whichever cause.** It stays when one cause follows another. Otherwise a connection that breaks every four minutes would hide a draft for good.
- **Without a cause the clock is cleared**, and so it is by a turn. It begins anew the next time.
- **`notBefore` is a minute after a new cause, and a minute after every reconnect of the host.** The first keeps a connection that breaks for a moment, as in a deploy, from being reported. The second lets `onod` say how its tabs are now, since `refusals` and `uncleared` are from before. It must not depend on the cause having changed: a host can reconnect before anybody noticed that it was gone.
- **An alert is due at `max(since + 5 minutes, notBefore)`**, if its cause has not been told.

A restart, hibernation or a handover does not touch the clock.

### A connection that dies without a word

If a laptop is shut, its socket stays open. `ono-worker` finds out in `#dropSilent`, which runs before each request and each alarm. If neither comes, the host counts as online. With the code of today, the next alarm after a prompt was typed into such a connection is **24 hours** away (run at `169853f`).

So **while a prompt waits without a cause, there is an alarm every 5 minutes.** If the connection has died, that look finds out, and the clock begins. The orchestrator then usually hears of it within 10 minutes of the prompt, and not 5. `#dropSilent` needs 90 seconds without a ping, so a connection that dies just before a look is only found by the next one. If nothing is wrong, the look costs one alarm, and the next is due 5 minutes later.

## 2. The alert

```text
[Supervision: stuck] 🔥 builder (mac:4f1c…)
prompt fix-auth-2 has been stuck for 5 minutes: a person has to look at the tab, which takes no prompt
```

| Cause | Words after the colon |
|---|---|
| `composer` | a person has to look at the tab, which takes no prompt |
| `offline` | its host is offline |
| `unconfirmed` | nobody knows whether the agent got it, and a person has to decide. Do not send it again |

- **It is a signal** with the kind `stuck`, in the short format of RFD 0004. Several prompts of one worker share its line. The ID of the prompt is put on one line and cut at 60 characters.
- **Its rank is after `failed` and before `silent`:** `blocked`, `failed`, `stuck`, `silent`, `completed`. A stuck prompt surely needs somebody. A silence may be a long build.
- **It is never merged, struck by a read, silenced by `quiet`, or counted for `once`**, like a silence.

### Who gets it

**The orchestrator role of the worker's project**: the target is `{ orchestratorOf: project }`, and no supervision is involved.

- **A worker without a project** has no orchestrator, and its prompts are only shown in `ono-web`. No alarm is asked for, neither for an alert nor for a look. The clock of a prompt that is stuck runs all the same, so that a project which gets the worker hears of it at once if it has been stuck for long.

- **A handover** takes the alert along, as it does all mail to the role. While the role is vacant, it waits. The former holder's answer settles nothing.
- **A worker never hears of itself.** While it holds the role, nothing is due, and no alarm is asked for either, or it would come again at once, for ever. An alert that waits when the worker is promoted is dropped.

### Once, and what counts as told

`told` has the causes that were reported for this prompt. It stays for as long as the prompt waits, also when the cause goes and comes back.

**An alert that is withdrawn before anybody has read it does not count as told.** So the next orchestrator hears of a prompt that was stuck while the worker held the role. As a signal leaves the mailbox only once its wake is confirmed, "still in the mailbox" is the same as "unread".

**Getting the role needs a step of its own.** `promote()` drops all mail about the new holder at once, before anything is compared. An alert that is gone from the mailbox would then look as if it had been read. So `promote()` calls `stuck.untell()` before `dropOwnMail()`, as it does for a silence.

The ID of the alert is the message, the project and the cause, without a time. With the project, a wake of the old one that is still open cannot settle an alert of the new one. If a wake that is open still names an alert that was withdrawn and has come back, its answer settles both.

### When it goes away

An alert is withdrawn as soon as its cause is not the prompt's cause any more. That follows from comparing, and needs no list of events:

| | |
|---|---|
| The prompt is delivered, settled or cancelled | there is no entry |
| The worker has ended, or is archived for a delete | the same. If the delete fails, the clock begins anew |
| The tab is free again, or a turn starts | no cause, except for `unconfirmed` |
| The host is back | another cause, or none |
| The project is archived | nothing is due and nothing waits. The clock goes on, so after a restore it is reported at once if it is still stuck |
| The worker gets the role | as above |
| The worker moves to another project | the alert goes, and `told` is emptied: the new orchestrator has heard nothing |

It uses `forget()`, and `tidy()` drops a wake that has nothing left to tell. So one that has only met `Busy` is not sent again. If its text was being typed, the orchestrator may still read it, as for a silence.

## 3. The alarm

`deadline()` in `alarm.ts` gets one more source, the earliest of all entries: when an alert is due, or the next look. The four rules of [RFD 0005, section 3](RFD0005-role-timer-and-silence.md#3-one-alarm) stay as they are, and so does `Store.commit`, which sets an overdue alarm again.

**What an alarm handles is no longer due afterwards:** an alert is told, or was not due because nobody can hear of it, and a look moves on by 5 minutes. One function says when an entry is due, for `deadline()` and for the alarm.

The order within one input is: apply it, compare, send, compare again, ask for the alarm. An alarm also compares before it looks and tells, as in the model. The first comparison is before `dispatch()`, so that nothing is sent that is over. The second is after it, since `dispatch()` gives up on attempts that are a day old.

## 4. Deploying it

**`State` gets one field, `stuck`, a map from message to entry.** `Store.load` begins a field that it does not find with its value in `empty`, so nothing has to be migrated.

- **Prompts that are stuck at the deploy** have no entry. The first input makes one, with `since` at that time, so there is no flood of alerts for old prompts, and each is reported 5 minutes later. A host that was online gives that input at once: the deploy closes its socket, and `ono-worker` marks it as offline when it starts. If every host was offline before the deploy, the first input is whatever comes next, a host that connects or a request of the orchestrator. Until then the prompt has no clock. Nobody is there to hear of it either, since an orchestrator needs a host that is online.
- **After a rollback** the older code does not read `stuck`. A stored alert is told by its `compose()` with an empty heading, `[Supervision: ]`, and its text as it should be. This was tried with today's `compose()`. Entries from before the rollback are compared with the state at the next deploy like any others. One whose cause is still the same keeps its old clock, and can be told at once.
- **An older `onod`** works. It says `Busy { composer }` as `Busy { working }` and reports no refusals until it knows `recovery`, so that one cause is missed there, as it is in `ono-web`.

## 5. What the model checks

`specs/stuck-prompt.spock` is a file of its own. Put into `role-timer.spock`, its states would multiply with those of silences and timers. It has one prompt to one worker, a tab that a person uses too, a connection that can break with or without a word, a host whose log comes late, a role that the worker, two others or nobody can hold, and the alarm of `role-timer.spock`.

All 46 expectations match. Seven models are searched in full and hold, and so do the five that drive the shipped code:

| Model | States | Shows |
|---|--:|---|
| `stuck_prompt` | 194,370 | An alert is true, is never about a prompt that only waits for a turn, is read once for each cause, and does not wait or get sent once it is over. The alarm is set for the earliest deadline or before, rests after it was handled, and is never far while a prompt waits |
| `stuck_prompt_and_roles` | 1,197,524 | The same with handovers, a vacant role, a worker that gets the role, and a project that is archived and restored. No alert is lost, and nobody hears of itself |
| `one_alarm_for_all` | 389,987 | The same with another deadline, and a runtime that gives up on an alarm |
| `stored_before` | 204,881 | The same from a state that was stored before this was built |
| `a_stuck_prompt_is_reported` | 422,844 | If a due alarm comes at some point and other inputs go on, a prompt that is stuck for long enough is told, also if the runtime gave up on an alarm once |
| `a_successor_is_told` | 18,950 | The same with handovers |
| `one_stored_before_is_reported` | 442,835 | The same for a state from before |

Twenty-four more each drop one rule and must fail:

| Rule dropped | What breaks |
|---|---|
| Waiting for a turn is normal | a busy worker is reported |
| `unconfirmed` comes before the turn | a worker that goes on hides it |
| `offline` comes before the turn | a laptop that was shut during a turn hides it |
| A deleted worker is quiet | its alert waits |
| A reconnect waits for the log | a busy worker is reported for a draft that is gone |
| A new cause has to last | a connection that breaks for a moment is reported |
| The clock outlasts its cause | a connection that breaks often hides a draft |
| The clock is stored | restarts hide it |
| Comparing, and not waiting for a change | a prompt that was stuck at the deploy is never reported |
| Somebody looks again | a dead connection is not noticed |
| Told once (two controls) | it is read twice, and the alarm comes again for ever |
| Each cause is told | the host is back, a draft is in the way, and nobody hears |
| An old alert is withdrawn | it waits |
| Withdrawing reaches its attempt | it is sent again after `Busy` |
| An unread alert does not count as told | nobody ever hears of it |
| A worker's own alert is dropped | it is woken about itself |
| Its own alert asks for no alarm | the alarm comes again for ever |
| Archiving withdraws | an archived project wakes its orchestrator |
| The alert is the role's | it is lost in a handover |
| Only the role's holder settles it | the successor never hears |
| The earlier time wins | a deadline has no alarm |
| After an alarm, ask for the next | the same |
| An overdue alarm is set again | nothing is reported any more |

Ten show that the interesting cases happen: each cause is read, two causes of one prompt are, a dead connection is noticed by an alarm, a successor reads an alert, one waits for a vacant role, one is withdrawn unread, a worker that loses the role is due one, and an alarm that was given up on comes back.

**The model changed the design once.** A first version waited a minute only if the cause had changed. But a host whose connection died unnoticed reconnects as *online, then online*, and nothing changes. An old `refusals` was then reported for a worker in a turn. So every reconnect waits.

**Not modeled:** more than one prompt or worker, and a wake that names several alerts (`wake-batching.spock`); a move to another project; how a prompt is typed, given up on and settled (`delivery.spock`); that a dead connection is only noticed 90 seconds after its last ping, so a look can come too early and the next one finds it; a text that is being typed when its alert is withdrawn; the words.

### The shipped code

Five models with all rules (`driven_*` and `reported_*`, up to 1,064,456 states) drive `ono-otp` for 512 random runs each. Sixteen more runs break one rule in the shipped code as it loads, and each has to be noticed.

The drive leaves out a handover while a wake is open (`wake-batching.spock` has that), what no command does, and the state from before this was built, which has tests of its own. The spec looks for dead connections and handles the alarm in one step. `Account.alarm` commits twice, and the first finds the alarm overdue and sets it again. If the second then has nothing to ask for, the alarm comes once more and does nothing. The driver takes that as the spec's `alarm_comes_again`.

## 6. Decided in the review

By Gemini Neon, before there was code. It accepted all of these:

| Question | Decision |
|---|---|
| Is an `unconfirmed` prompt reported while its worker is in a turn? | Yes. It is not in the queue, and a turn does not settle it |
| Once for each prompt, or for each cause? | For each cause. "The host is offline" and "a draft is in the way" need different people, and after the first the orchestrator expects the prompt to go in |
| Is it told again if the same cause comes back? | No. The orchestrator knows about this prompt, and a draft that comes and goes would wake it each time |
| Can a supervision turn it off, or a named supervisor get it? | No. It is about a prompt and not about the worker's turns. So `stuck` is not a value of `on`, and `agents_unsupervise` does not stop it |
| Is the limit a setting of the project? | Not until somebody needs it. Unlike a long build, a stuck prompt is never what somebody wanted |
| Is `submitted` part of `composer`? | Yes. After 5 minutes it is a tab that takes no prompt until a person has looked, and `ono-web` says so after one |

## Alternatives

- **An event for each change** ("a refusal began", "the host went away") that starts and stops a clock. That needs a hook in at least seven places, and does nothing for a prompt that was stuck before the deploy.
- **Clocks on the host, the tab and the attempt**, as `refusals` has one today. Then the time that a prompt has been stuck is spread over three clocks, and each has to survive the others.
- **A wake for `ono-web`'s condition after 60 seconds.** A person who writes a prompt often takes longer than that.
- **Sending the prompt to another worker.** That needs judgment, and for `unconfirmed` it could do the work twice.
- **`onod` reports it.** It is offline in one of the three cases.
