# RFD 0012: the orchestrator hears of prompts that wait behind a long turn

- Status: Implemented. Checks with real agents are open (section 7)
- Date: 2026-12-25
- Model: [`specs/waiting-prompts.spock`](../../specs/waiting-prompts.spock)
- Measurements: [2026-12-25-prompts-behind-long-turns.md](../research/2026-12-25-prompts-behind-long-turns.md)
- Builds on [RFD 0005](RFD0005-role-timer-and-silence.md) (silence) and [RFD 0007](RFD0007-stuck-prompts.md) (stuck prompts), which says that waiting for a turn is not reported

## Summary

A prompt to a busy worker waits until the turn ends. If the turn takes seven hours, so does the prompt, and nobody is told.

1. **A prompt that has waited behind a turn for 20 minutes is reported** to the project's orchestrator role, once: `[Supervision: waiting]`. The notice names every prompt that waits for this worker, also the younger ones.
2. **A notice that a worker is silent or still busy names them too.**
3. **`agents_prompt` says whether the prompt waits behind a turn**, and how many go in before it.

No prompt's text is in any of this, only IDs. `onod` needs no change.

## 1. When a prompt waits behind a turn

All of these hold, from what `ono-worker` knows:

- It is in `mailbox`, for a session that has not ended or been archived.
- The session is in a turn or waits for a person, by the same rule as for a stuck prompt.
- Its host is online. Otherwise the prompt is `stuck`, and nobody knows whether the turn goes on.
- **No attempt is out that could have begun this very turn.** The `working` of a prompt's own turn can come before the answer that it was delivered. If `onod` has answered that it typed nothing, the prompt waits after all. `Pending` gets the field `refused` for that, which is gone as soon as `onod` is asked again or says that it is typing.

**So a prompt is never `stuck` and `waiting` at once.** They stay two kinds, since they ask for different things: a stuck prompt needs somebody at the tab, and a waiting one needs a decision about the turn, or none.

### The clock

It is the prompt's age, `createdAt`. Nothing is started or stopped, so a restart, a handover, a refusal or a chain of short turns cannot hide a prompt.

**Why 20 minutes.** 95% of the turns on one machine were over by then. It is earlier than the 30 minutes of a silence, and much earlier than the 3 hours after which a worker that goes on writing is reported. It is no setting of a project until somebody needs one.

After a reconnect of the host a notice waits for a minute, so that `onod` can say what has ended since.

## 2. The notice

```text
[Supervision: waiting] 🔥 builder (mac:4f1c…)
3 prompts wait behind turn 7, the oldest for 20 minutes: verdict-81, sign-off-81, rebase-2
```

```text
[Supervision: silent] 🔥 builder (mac:4f1c…)
still busy after 180 minutes in turn 7 (a long job or a loop). 2 prompts wait behind it, the oldest for 45 minutes: verdict-81, sign-off-81
```

- **Ten IDs at most**, each cut at 60 characters, and then "and 3 more".
- **One mail for each prompt in the mailbox, one line for each worker in the wake.** So each can be taken back by itself. If the same wake says that the worker is silent, that line has the prompts and there is no second one.
- **Its rank is after `stuck` and before `silent`.**
- **It goes to the role**, like `stuck`, and is no value of `on` in `agents_supervise`. A supervisor by name reads of the prompts with a silence.

### Once

As soon as one prompt is due, all that wait for the same worker are told and count as told. A later prompt has a notice of its own after 20 minutes, which says how many were reported before. A silence that the role hears of counts for all that wait as well.

As for a stuck prompt, a notice that is withdrawn unread does not count, and a successor in the role is not told again of what its predecessor has read.

### A notice can wait for hours itself

The orchestrator can be busy too. So **the words are made when the wake is, not when the notice is stored.** They say how it is then: which prompts still wait, for how long, behind which turn.

| | |
|---|---|
| The prompt is delivered, cancelled or undecided | The notice goes |
| The worker ends, is archived, gets the role or changes its project, or the project is archived | The same |
| The turn ends and the prompt does not go in, since an older one does | The notice stays, and is worth no wake until the prompt is behind a turn again |
| `onod` answers a wake with `Busy`, so nothing was typed | A wake that speaks of prompts is not kept for later. The next one is written anew. If the first was typed after all, its answer still counts |

Notices of this kind do not count for the limit of 50 messages in the orchestrator's mailbox. Two workers with 25 prompts each would otherwise keep every prompt from the orchestrator.

## 3. The answer to `agents_prompt`

```json
{ "duplicate": false, "submission": { "state": "queued" }, "waitsBehind": { "turnId": "4f1c…:7", "ahead": 2 } }
```

`waitsBehind` is `null` if the prompt is on its way, or if something else than a turn holds it up. `turnId` is `null` if the worker asks something outside of a turn. `ahead` counts the prompts that go in first. It is what was true when the prompt was stored, and `agents_submission` does not have it.

## 4. What the orchestrator is told to do

> "waiting": prompts wait for a long turn. agents_cancel ends it if one cannot.

Claude Code's limit left almost no room, so other sentences of the contract are shorter now. None of its instructions is gone.

## 5. Versions and rollback

| | |
|---|---|
| Old `onod`, new `ono-worker` | Works. The contract does not name `waiting`, so the notice says all by itself |
| New `onod`, old `ono-worker` | The contract names a kind that never comes |
| Old page of `ono-web` | It shows no label for the new kind until it is loaded again |
| At the deploy | Prompts that have waited for longer are told a minute after their host is back, in one line for each worker |
| Rollback | `State` has one more field, `waits`, which the older code does not read. It tells a stored notice with an empty heading, `[Supervision: ]`, and its text. This was tried with the code of `aa634e8` |

## 6. What the model checks

Two prompts, one worker, and a role that two others, the worker itself or nobody can hold.

| Model | States | Shows |
|---|--:|---|
| `waiting_prompts` | 232,880 | A notice is only about prompts that wait behind a turn that is not their own. Each is read of once. None is left out, lost or old |
| `waiting_prompts_and_roles` | 23,322 | The same with handovers and a vacant role. Nobody hears of itself |
| `a_long_wait_is_reported`, `a_successor_is_told` | the same | If an alarm comes at some point, whoever holds the role is told |

Fourteen models each drop one rule, and a property breaks. Seven show that the interesting cases happen.

**The shipped code** is driven through three models, for 512 random runs each. Fifteen more runs break one rule in it as it loads, and each is noticed. The drive leaves out handovers during a wake, which `wake-batching.spock` has.

**Not modeled:** words and their length, the supervision of a silence, projects that are archived or changed, and the limit of the mailbox. Tests cover these.

## 7. What it does not do, and what is open

- **It does not end the turn**, and delivers nothing earlier.
- **The orchestrator's own queue is not reported.** Its reader would be the one who is busy.
- **A text that is being typed, or was sent into a connection that broke, stays as it is.** It can be a few minutes or, after a long break, hours old.
- **The turn's number and the count are what `ono-worker` knows.** While events are on their way they can be a moment behind.

- [ ] A real worker with a long turn and two prompts behind it: one notice, and none after that.
- [ ] Whether 20 minutes is right, after some weeks of use.

## Alternatives

- **A cause of `stuck`.** It has its own clock and a limit of 5 minutes, and its rule is that waiting for a turn is no cause. An orchestrator is told never to resend such a prompt and to tell the user, which is wrong here.
- **Only a line in the notices of a silence.** A worker that goes on writing is reported after 3 hours.
- **A notice again every 20 minutes.** The project has decided against repeated notices.
- **A wake to the sender.** `agents_prompt` does not say who sent it.
- **To let `agents_prompt` wait for the delivery.** An idle worker's tab takes some seconds, and a busy one's hours.
