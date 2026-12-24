# RFD 0004: one wake for many workers

- Status: Draft, for review. No code before it is accepted.
- Date: 2026-12-23
- Model: [`specs/wake-batching.spock`](../../specs/wake-batching.spock)
- Changes [RFD 0001](RFD0001-ono-sendai-architecture.md) ("The mailbox") and [RFD 0002](RFD0002-supervision-and-model-selection.md) (sections 2 and 5). Section 7 lists the sentences.

## Summary

If six workers finish while their orchestrator is busy, ono-sendai types six messages, one per turn of the orchestrator. A worker that keeps failing by itself wakes it each time, without end.

1. **A wake is put together when it is sent.** It tells everything that waits for that session, one line per worker, blocks and failures first.
2. **It has a limit**: 8 workers and about 1,500 characters. What does not fit is counted in the last line and *stays in the mailbox* for the next wake.
3. **A failure that repeats one the reader was just told of wakes nobody** for 15 minutes. It is kept, and comes along with any other wake.

The rule behind all three: **a signal is settled only when a wake that shows it is confirmed by whoever holds the role.** Being counted, typed, or shown to a former orchestrator settles nothing.

## 1. A wake

The mailbox stays as it is, one message per worker and signal, with the merging and receipts of RFD 0002. Nothing is merged across workers in storage. Only `dispatch` changes:

- When a session is ready and the oldest mail for it is a signal, the wake takes **all signals waiting for that session, up to the first prompt**. A wake never passes a prompt, so today's order between the two stays. A prompt always goes alone.
- "For that session" means after resolving the target. Signals for the role and for the session by name go together, and keep their own targets for later.
- The wake gets a message ID of its own, and stores its text and the event IDs it shows. `onod` sees an ordinary delivery and needs no change.
- **An open wake is fixed.** Asking again sends the same text under the same ID. A signal that arrives meanwhile waits for the next wake. Otherwise `onod` answers `Delivered` for the old text, and the new line is settled unseen.
- A session has one open wake at most, and that one is asked about before a new one is made.
- An idle orchestrator is still woken at once. Nothing is held back to make a wake bigger.

A block that ends while a wake is open leaves the mailbox as today. The typed text can then be out of date, also as today.

## 2. The limit

A wake about one worker has the worker once, with the agentId that the `agents_*` tools take, and a line for each signal. This format is built already, apart from batching:

~~~text
[Supervision: completed] 🔬 rc-spec (wintermute:a7e868d9-c32c-4a02-92cb-3717923cc05a.session.0)
turn 21 completed for fix-neon-p1 (subagents: unknown)
turn 22 completed for fix-neon-p2
~~~

One about several has a line for each worker, with the same words:

~~~text
[Supervision: blocked, failed, completed] 12 agents
- blocked 🔧 build (wintermute:3f2a….session.0): waiting for a person: permission
- failed 🧪 tests (wintermute:91bc….session.0): turn 7 completed for fix-tests-1; turn 8 failed with an error
- completed 📝 docs (wintermute:77e0….session.0): turns 3, 4 completed for docs-1, docs-2; turn 5 completed
  …
+4 more agents (4 completed) in the next wake. agents_list shows who is idle or blocked now.
~~~

- **Every turn that is told is told by its number.** Turns are shortened to the number that `onod` gave them in the session, since the agentId is there already.
- **What is the same in every wake is not in it.** How to look at a worker is in the orchestrator's contract, and the ID of a supervision in `agents_supervisions`.
- **Workers are ranked, not signals.** A worker with a new block comes first, then one with a new failure, then completions, then workers with only held repeats. Within a rank, the oldest first.
- **A worker tells its signals in order**, so a failure never overtakes the same worker's earlier completion.
- **Filling:** first each worker's text up to the signal that gave it its rank, until 8 workers or the budget is reached. Then the rest of the texts, in the same order, a whole signal at a time. The first worker's text goes in even if it is over the budget, so there is always progress.
- Names and the reason of a block are cut to fit. A signal is never cut in half.
- **The last line is not a delivery.** `agents_list` shows who is idle or blocked, but not how a turn ended. So what is only counted stays, and 20 finished workers cost three wakes, not 20 and not one.
- **A wake about one worker has the first form**, whatever the number of its signals.

A steady stream of new failures from more than eight workers can keep completions waiting. Each wake counts them, and section 4 slows such workers down.

## 3. When a wake is not confirmed

| What happens | The wake | Its signals |
|---|---|---|
| `Delivered` or `taken`, from the session that has the role | closed | all of them settled, once |
| `Busy`, or no answer | stays open, same text and ID | wait |
| `Busy { unconfirmed }`, `unresolved`, or a day without an answer | given up on, `release` sent to `onod` | **told again in the next wake, marked "(again)". The second time, a person decides**, as today |
| A late prompt of a wake that was given up on | forgotten | those still waiting are settled |
| The role moves, or its holder ends | stays with the old session until answered, and settles nothing | go to the next holder, each by its own target |
| The role comes back | asked about first; `onod` answers from its receipt | those still waiting are settled |

- **Never lost:** a signal leaves the mailbox only by being settled, or as a block that is over.
- **Never settled twice:** a wake only names signals, it does not own them. Giving up on it puts nothing back, so what the next holder has settled cannot return.
- **It can be told twice**, after a handover or a wake that was given up on. RFD 0002 has the same rule: one signal too many, never one too few.

**This is where RFD 0002 rejected "one digest of all workers"**: one unconfirmed delivery would hold up the news of every worker until a person answers. With the rule for prompts that would be so. But a prompt typed twice is work done twice, and a signal typed twice is a line read twice. So signals may be told again without a person.

**Only once by itself**, because a prompt hook that never works would otherwise wake the orchestrator forever. The count is per signal and holder. New signals in the same wake still get their own second try.

The tab's own rules do not change. `onod` types nothing more into it until it is free.

## 4. A worker that keeps failing

A **run** is a series of turns of one session that fail with the same outcome (`errored`, `interrupted` or `unknown`). It ends with:

- a turn that completes, also a quiet one or one that nobody is told of;
- another outcome;
- **a turn that took a prompt, or may have** (the same doubt as for `once`). Somebody waits for that one.

A failure that is not the first of its run is **held** while a window is open for its run and the present reader. Then:

- **The first failure of a run is never held.** Nor is a block, the end of a session, or `subagents_ended { unknown }`.
- **The window opens when a failure of the run is settled**, not when it is stored or typed, and lasts 15 minutes. A repeat that is told opens it again.
- **It belongs to one reader.** A new orchestrator was told nothing, so nothing is held from it.
- **It belongs to one run.** The model found this one: a window left over from an earlier run held back a failure of the next, whose first one had not been told yet.
- **Held is not dropped.** Repeats fold into one line, `turns 22 to 35 failed with an error (14 times)`. It comes along with any wake that has room, and an alarm tells it when the window ends, even if the worker has gone quiet.
- A repeat folds only into a line that no open or given-up wake names. Otherwise it starts a new one.

So a worker that fails by itself costs an orchestrator one wake at first and then at most one per 15 minutes.

**Limits.** `onod` reports that a turn failed, not why. Two different errors in a row without a prompt look the same, and the second can be 15 minutes late. A worker that alternates between failing and completing is not slowed down. `agents_wake` makes a new session, which starts a new run.

## 5. With the rules that exist

| | |
|---|---|
| `superviseOnce` | Still used up when a completion that counts is stored. Batching and holding come later and do not touch it. Failures leave it, held or not. A signal that waits outlives its supervision. |
| `quiet` | Stores no signal, so it is in no wake and not in the count. It does end a run. |
| `superviseOn` | Decides what is stored. Runs are tracked per worker, whatever its supervisors asked for. |
| `blocked` before `completed` | Between workers, by rank. Within one, by sequence. A block is still replaced by a later event about its record. |
| Receipts | Strike single turns, also from what did not fit. They leave the lines of an open wake alone. |
| An orchestrator's own signals | Dropped on promotion, as today. A wake that names them has nothing left to settle there. |
| `mailboxLimit` | Counts messages in the mailbox, as today. |

## 6. What the model checks

`specs/wake-batching.spock` is separate: `ono-otp.spock` has 40 million states already, and `supervision-v2.spock` has one worker. It takes from them that signals arrive once and in order, and which turns signal.

All 33 expectations match, in about half a minute with four cores and 3.2 GB. Ten models are searched in full:

| Model | States | Scope |
|---|--:|---|
| `wake_batching` | 880,884 | two workers, one signal each, handovers, vacancies, wakes given up on |
| `no_room_for_all` | 147,050 | the same with room for one worker |
| `three_workers_given_up` | 150,007 | three workers, room for two, no handover |
| `three_workers_handed_over` | 16,164 | the same with handovers, and nothing given up on |
| `news_during_a_wake` | 1,018,113 | one worker with two signals, all faults |
| `workers_keep_their_order` | 16,828 | two workers, three signals each, texts that stop early |
| `repeated_failures` | 212,040 | one worker, four turns, handovers |
| `repeated_failures_given_up` | 825,932 | one worker, three turns, wakes given up on |
| `repeated_failures_of_two` | 53,541 | two workers, three turns each |
| `everything_is_told` | 8,316 | liveness: with a holder that stays and answers, everything is told in the end |

Twenty more each drop one rule and must fail:

| Rule dropped | What breaks |
|---|---|
| A wake takes all workers it has room for | one worker is told at a time |
| Blocks and failures first | a completion is told and a failure left out |
| A worker keeps its order | a failure overtakes the completion before it |
| A text reaches the signal that gave its rank | the failure is cut off |
| Being counted settles nothing | a line is settled unseen |
| An answer settles every line of the wake | the others are told again |
| Asking again keeps the text | a line is settled unseen |
| New signals stay out of an open wake | the same |
| Only the holder of the role settles | the next one never hears of it |
| A wake that was given up on is told again | its signals are lost |
| Giving up puts nothing back | settled signals return |
| Told again only once by itself | wakes without end |
| Repeats are held | each failure wakes the orchestrator |
| Held is not dropped | a failure is lost |
| A clean turn ends a run | the first failure after it is held |
| A prompt ends a run | the failure somebody waits for is held |
| The window opens when a failure is settled | held before anything was told |
| The window belongs to a reader | a new orchestrator is told nothing |
| The window belongs to a run | the first failures of the next run are not covered, but its repeats are held |
| Windows end by an alarm | a worker that goes quiet is never told of |

Three witnesses show that the interesting cases happen: a wake with all three kinds, a held failure that comes along, and a late prompt that saves a wake.

**Not modeled:** all faults with three workers, or repeats with handovers and given-up wakes at once (each pair is); blocks together with repeats, except for liveness; prompts between signals; supervisors named by session; receipts together with wakes; folding, which the model has as single lines; characters; and time, so a window just ends. That a wake is told in the end is checked without wakes that are given up on, since those can wait for a person.

## 7. If accepted

Sentences that change:

- RFD 0001, "The mailbox": "`failed` is never dropped or merged away". Repeats of a run fold, with their number.
- RFD 0001, "Writing a prompt": an unconfirmed delivery waits for a person. A signal does so only the second time.
- RFD 0002, summary: "`failed` and `blocked` are never silenced, merged or struck". As above.
- RFD 0002, section 5: "One digest of all workers" points here.

Tests that the code needs beyond the model:

- Drive the real `transition` from this spec, as `supervision-v2.spock` does.
- A prompt between signals; a wake over a role and a named session, then a handover.
- The limit with the longest IDs, and with 20 merged completions before a failure.
- State stored before the change: an open attempt at a single signal is a wake with one line, and an unresolved one still waits for its person.

## 8. Alternatives

- **Merge across workers in the mailbox.** Then one message has many workers, targets and outcomes. Striking, replacing a block and a handover would each have to take it apart.
- **Settle what was counted.** One wake instead of three for 20 workers, and the orchestrator has to find out by itself which turns it was never told of.
- **Leave an unconfirmed wake to a person.** No line is ever read twice, and all workers' news waits overnight. This is what a reviewer should challenge first.
- **Wait a few seconds before waking an idle orchestrator.** Fewer wakes still, and every signal is late.
- **Drop repeated failures**, with only a count in `agents_get`. An orchestrator that never polls would not see it.
- **Slow down all failures of a worker, also of prompted turns.** The orchestrator would then wait up to 15 minutes for an answer to its own prompt.
