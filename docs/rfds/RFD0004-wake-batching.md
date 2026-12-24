# RFD 0004: one wake for many workers

- Status: Accepted, implemented in `packages/ono-otp`
- Date: 2026-12-23
- Model: [`specs/wake-batching.spock`](../../specs/wake-batching.spock)
- Changes [RFD 0001](RFD0001-ono-sendai-architecture.md) ("The mailbox") and [RFD 0002](RFD0002-supervision-and-model-selection.md) (sections 2 and 5). Section 7 lists the sentences.

## Summary

If six workers finish while their orchestrator is busy, ono-sendai types six messages, one per turn of the orchestrator. A worker that keeps failing by itself wakes it each time, without end.

1. **A wake is put together when it is sent.** It tells everything that waits for that session, one line per worker, blocks first and then failures.
2. **It has a limit**: 8 workers and about 1,500 characters. What does not fit is counted in the last line and *stays in the mailbox* for the next wake.
3. **A failure that repeats one the reader was just told of wakes nobody** for 15 minutes. It is kept, and comes along with any other wake.

The rule behind all three: **a signal is settled only when a wake that shows it is confirmed by the session it is for.** Being counted, typed, or shown to a former orchestrator settles nothing.

## 1. A wake

The mailbox stays as it is, one message per worker and signal, with the merging and receipts of RFD 0002. Nothing is merged across workers in storage. Only `dispatch` changes:

- When a session is ready, look at the signals for it that are older than its first prompt. **If one of them is due, a wake takes them all. If none is, the prompt goes at once** and they stay in the mailbox. A prompt always goes alone, and an `interrupt` goes first, as today.
- **Not due** is a held failure (section 4), what a person has to decide about (section 3), and a completion of a deleted worker (section 5). Held failures come along with a wake, but open none. The other two are in no new wake.
- "For it" means after resolving the target. Signals for the role and for the session by name go together, and keep their own targets for later.
- **What is told again has a wake of its own** (section 3). New signals are never in it.
- The wake gets a message ID of its own, and stores its text and the event IDs it shows. `onod` sees an ordinary delivery and needs no change.
- **What an open or undecided wake shows is frozen by event ID.** Today `frozen()` compares message IDs, and a wake's is not that of its signals. Without this, a merge or a receipt changes what was typed.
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
- **Workers are ranked, not signals.** A worker with a block comes first, then one with a failure that is due, then completions, then workers with only held repeats. Within a rank, the oldest first.
- **A worker tells its signals in order**, so within a wake a failure never overtakes the same worker's earlier completion.
- **Filling:** first each worker's text up to the signal that gave it its rank, until 8 workers or the budget is reached. Then the rest of the texts, in the same order, a whole signal at a time. The first worker's text goes in even if it is over the budget, so there is always progress.
- Names and the reason of a block are cut to fit. A signal is never cut in half.
- **The last line is not a delivery.** `agents_list` shows who is idle or blocked, but not how a turn ended. So what is only counted stays, and 20 finished workers cost three wakes, not 20 and not one.
- **A wake about one worker has the first form**, whatever the number of its signals.

A steady stream of new failures from more than eight workers can keep completions waiting. Each wake counts them, and section 4 slows such workers down.

## 3. When a wake is not confirmed

| What happens | The wake | Its signals |
|---|---|---|
| `Delivered` or `taken` | closed | **each one settled if this session is still its reader** |
| `Busy`, or no answer | stays open, same text and ID | wait |
| `Busy { unconfirmed }`, `unresolved`, or a day without an answer, **the first time** | given up on, `release` sent to `onod` | told again, in a wake with only such signals |
| The same, **for a wake that tells again** | **stays in `unresolved`, no `release`** | wait for a person, all together |
| A late prompt of a wake that was given up on | forgotten. If a person was to decide about it, that is over | as for `Delivered` |
| The role moves, or its holder ends | stays with the old session until answered | those for the role go to the next holder. **Those for the session by name stay**, and its answer settles them |
| The role comes back | asked about first, if it had no answer; `onod` answers from its receipt | those still waiting are settled, at once if the answer had come before |

- **Never lost:** a signal leaves the mailbox only by being settled, or because it is no longer news: a block that is over, a turn that a receipt covers, or a completion of a deleted worker (section 5).
- **Never settled twice:** a wake only names signals, it does not own them. Giving up on it puts nothing back, so what the next holder has settled cannot return.
- **It can be told twice**, after a handover or a wake that was given up on. RFD 0002 has the same rule: one signal too many, never one too few.

**This is where RFD 0002 rejected "one digest of all workers"**: one unconfirmed delivery would hold up the news of every worker until a person answers. With the rule for prompts that would be so. But a prompt typed twice is work done twice, and a signal typed twice is a line read twice. So signals may be told again without a person.

**The reader is checked for each signal**, not for the wake: `recipient(state, signal.target) === key.session`. A wake can show a signal for the role next to one for the session by name. After a handover its answer settles the second and not the first.

### The second try

- **It is a new message.** It has a new ID and no `seen`, so `onod` does not compare it with the first try ("outrun" is about attempts at the same message). That is what allows it to be read twice.
- **It has only signals that were given up on once.** So a wake is either new or told again as a whole, and nobody has to decide about half of one. Its first line ends with "(again)".
- **Of the two wakes, the one with the more urgent signal goes first**, and if they are alike, the one that is told again. A new block does not wait behind old completions. The price is that a worker's order holds within each wake, and not always between the two.
- **Only once by itself**, because a prompt hook that never works would otherwise wake the orchestrator forever. The count is per signal and session, so a role that goes away and comes back does not start it again.

### When a person decides

The wake is then an entry in `unresolved` like any other, with its own message ID and text. `ono-web` shows it, and `onod` keeps the tab `unconfirmed`, as in RFD 0001. Its signals are in no other wake until then. New signals wait for the tab.

| | What it does |
|---|---|
| `read` | Settles its signals, each if this session is still its reader. `onod` frees the tab in the same step. This is why no `release` may be sent before: it makes the tab `dirty`, and a later `read` does not free that. |
| `resend` | **The same message ID and the same text, as a new attempt, with `seen`**: the last event on the person's screen. `onod` refuses it if a turn after that may have taken the text. If this attempt is not confirmed either, the person is asked again. |
| `release` | Its signals go back to their targets as if they had never been told, and come in a new wake with a new ID. |

- If the role moves, its signals go to the next holder, and the wake stays for those that are for the session by name. If there are none, it is released, as today.
- A block in it can end meanwhile. The wake stays even if nothing else is in it, since `read` still frees the tab.

After the first try, which is released, the tab is `dirty`. `onod` types nothing more into it until a turn has finished or a person clears it, as today. The second try waits for that.

## 4. A worker that keeps failing

A **run** is a series of turns of one session that fail with the same outcome (`errored`, `interrupted` or `unknown`). It ends with:

- a turn that completes, also a quiet one or one that nobody is told of;
- another outcome;
- **a turn that took a prompt, or may have.** Somebody waits for that one.

An attempt at a prompt **may have** been taken from the moment it is sent, until one of these:

- its link names the turn, and then it is that turn;
- `Busy` without `typing`: nothing was typed;
- **a turn that began after it has ended**, whatever the outcome. The `sequence` that is kept with an attempt tells which turns those are.

This is not the doubt of `superviseOnce`. That one is kept in `unplaced`, which only a link clears, and it stays as it is: there, a forgotten attempt would use up a supervision. Here it would end every run of a worker after one lost link, and nothing would be held any more.

A failure that is not the first of its run is **held** while a window is open for its run and the present reader. Then:

- **The first failure of a run is never held.** Nor is a block, the end of a session, or `subagents_ended { unknown }`.
- **The window opens when a failure of the run is settled**, not when it is stored or typed, and lasts 15 minutes. A repeat that is told opens it again.
- **It belongs to one reader.** A new orchestrator was told nothing, so nothing is held from it.
- **It belongs to one run.** The model found this one: a window left over from an earlier run held back a failure of the next, whose first one had not been told yet.
- **Held is not dropped.** Repeats fold into one line, `14 turns failed with an error, from turn 22 to turn 71`. The numbers have gaps, since `onod` counts all events of a session and not its turns. Completions that are merged keep each number, but of repeats only the first, the last and how many are told. The line comes along with any wake that has room, and an alarm tells it when the window ends, even if the worker has gone quiet.
- A repeat folds only into a line that no open or given-up wake names. Otherwise it starts a new one.

So a worker that fails by itself costs an orchestrator one wake at first and then at most one per 15 minutes.

**Since [RFD 0008](RFD0008-failure-causes.md) a failure can have a cause**, such as a usage limit. A repeat with a kind of cause that the reader has not been told in this window wakes it at once.

**Limits.** Two different errors in a row without a prompt look the same if their causes are not known or of the same kind, and the second can be 15 minutes late. A worker that alternates between failing and completing is not slowed down. `agents_wake` makes a new session, which starts a new run. If a link is lost and another turn began just before the prompt was typed, the failure of the prompted turn can count as a repeat, and be 15 minutes late.

## 5. With the rules that exist

| | |
|---|---|
| `superviseOnce` | Still used up when a completion that counts is stored. Batching and holding come later and do not touch it. Failures leave it, held or not. A signal that waits outlives its supervision. |
| `quiet` | Stores no signal, so it is in no wake and not in the count. It does end a run. |
| `superviseOn` | Decides what is stored. Runs are tracked per worker, whatever its supervisors asked for. |
| `blocked` before `completed` | Between workers, by rank. Within one, by sequence. A block is still replaced by a later event about its record. |
| Receipts | Strike single turns, also from what did not fit. They leave the lines of an open wake alone. |
| `agents_delete` | **Drops the worker's plain completions, and nothing else.** See below. |
| An orchestrator's own signals | Dropped on promotion, as today. A wake that names them has nothing left to settle there. |
| `mailboxLimit` | Counts messages in the mailbox, as today. |

**A deleted worker.** Whoever deletes a worker knows that it is done, and must not be woken to hear it. This holds for `archive` and `erase`:

- From the command on, its plain completions are in no new wake. Plain is what a receipt could strike too: no notes, and no prompt that somebody waits for.
- **They are dropped when the session has ended**, which is at once if it had before. The command can fail until then, and the worker stays. Then they are told after all.
- **Failures are kept**, also the one of a session that was cut off in a turn by the delete. A waiting block goes when the session ends, as today.
- **An open wake is left alone, and so is one that a person decides about.** If an open wake is given up on, the completions in it are dropped then and not told again.

**A signal keeps the name of its worker**: host, agentId, emoji and label, from when it was stored. A wake is put together later, when `erase` may have removed the session. Signals stored before this change have the same in the first line of their text.

## 6. What the model checks

`specs/wake-batching.spock` is separate: `ono-otp.spock` has 40 million states already, and `supervision-v2.spock` has one worker. It takes from them that signals arrive once and in order, and which turns signal.

All 43 expectations match, in 75 seconds on a busy laptop, with 5.3 GB at the peak. Twelve models are searched in full:

| Model | States | Scope |
|---|--:|---|
| `wake_batching` | 889,582 | two workers, one signal each, handovers, wakes given up on |
| `no_room_for_all` | 306,506 | the same with room for one worker |
| `three_workers_given_up` | 48,295 | three workers, room for two, no handover |
| `three_workers_handed_over` | 20,718 | the same with handovers and vacancies, and nothing given up on |
| `news_during_a_wake` | 858,006 | one worker with two signals, handovers, wakes given up on |
| `workers_keep_their_order` | 16,828 | two workers, three signals each, texts that stop early |
| `repeated_failures` | 299,584 | one worker, four turns, prompts that may be refused, handovers and vacancies |
| `repeated_failures_given_up` | 71,400 | one worker, three turns, wakes given up on |
| `repeated_failures_of_two` | 76,206 | two workers, three turns each |
| `named_supervisors` | 88,578 | one worker supervised by the role and one by a session, handovers, wakes given up on |
| `deleted_workers` | 5,283 | one worker with two signals, deletes that can fail, wakes given up on |
| `everything_is_told` | 18,837 | liveness: with a holder that stays and answers, everything is told in the end |

Twenty-seven more each drop one rule and must fail:

| Rule dropped | What breaks |
|---|---|
| A wake takes all workers it has room for | one worker is told at a time |
| Blocks first, then failures | a completion is told and a failure left out |
| A worker keeps its order | a failure overtakes the completion before it |
| A text reaches the signal that gave its rank | the failure is cut off |
| Being counted settles nothing | a line is settled unseen |
| An answer settles every line of the wake | the others are told again |
| Asking again keeps the text | a line is settled unseen |
| New signals stay out of an open wake | the same |
| Only the present reader settles | the next one never hears of it |
| The reader is checked for each signal | a signal for the session by name stays, although the session has confirmed it |
| A wake that was given up on is told again | its signals are lost |
| Giving up puts nothing back | settled signals return |
| Told again only once by itself | wakes without end |
| What is told again has a wake of its own | a person is asked about a signal that had only one try |
| Plain completions of a deleted worker are not told | the reader is woken about a worker it has deleted |
| Its failures are kept | a failure is lost |
| They are dropped when the session has ended, not before | the delete fails, and the completion is lost |
| Repeats are held | each failure wakes the orchestrator |
| Held is not dropped | a failure is lost |
| A clean turn ends a run | the first failure after it is held |
| A prompt ends a run | the failure somebody waits for is held |
| `Busy` without `typing` ends the doubt | the next failure wakes the orchestrator, although nothing was typed |
| So does a turn that ends | after one prompt, each failure wakes the orchestrator |
| The window opens when a failure is settled | held before anything was told |
| The window belongs to a reader | a new orchestrator is told nothing |
| The window belongs to a run | the first failures of the next run are not covered, but its repeats are held |
| Windows end by an alarm | a worker that goes quiet is never told of |

Four witnesses show that the interesting cases happen: a wake with all three kinds, a held failure that comes along, a late prompt that saves a wake, and a session that gets the role back and has the signal already.

**Not modeled:**

- **What `onod` does with the tab**: `unconfirmed`, `dirty`, `seen` and "outrun". `ono-otp.spock` has those for prompts, and an undecided wake follows the same rules. In this model a person's `resend` is never refused, and an undecided wake with no signal left is gone.
- **Prompts for the reader**, so not that they pass what is not due.
- Different outcomes of a failure, and failures that are never held. The model has one kind, and all of it can be held.
- A prompt that is sent while a turn is running. In the model the next turn that ends is the one that may have taken it.
- Folding, which the model has as single lines; receipts together with wakes; characters; and time, so a window just ends.
- All faults with three workers, and repeats with handovers and given-up wakes at once (each pair is). Vacancies are only in the two models that say so. Blocks together with repeats are only in the one for liveness, and that one has no wakes that are given up on, since those can wait for a person.

The shipped `transition` is driven through the first eleven of these models, by the `test` blocks at the end of the spec. Twenty-six more break one
rule each in the code and must be noticed.

## 7. What changed with it

Sentences:

- RFD 0001, "The mailbox": `failed` was never merged. Repeats of a run fold, with their number.
- RFD 0001, "Writing a prompt": an unconfirmed delivery waited for a person. A signal does so only the second time.
- RFD 0002, summary: `failed` and `blocked` were never merged. As above.
- RFD 0002, section 5: "One digest of all workers" points here.

Tests beyond the model, in `packages/ono-otp/test/wakes.test.mjs` and `upgrade.test.mjs`:

- A prompt behind a held failure and behind an undecided wake, which goes at once; one between signals that are due.
- A second try that is not confirmed: `onod` gets no `release`, `read` frees the tab, and `resend` has the same ID and text, with `seen`.
- A merge and a receipt while a wake shows the signal, and a handover with a wake over a role and a named session.
- `archive` and `erase` with completions and a failure waiting, for a session that has ended and one that has not, and a delete that fails.
- A lost link and a refused prompt, each before a run of failures.
- The limit with the longest IDs, and with 20 merged completions before a failure.
- State stored before the change: an open attempt at a single signal is a wake with one line, and an unresolved one still waits for its person.

## 8. Alternatives

- **Merge across workers in the mailbox.** Then one message has many workers, targets and outcomes. Striking, replacing a block and a handover would each have to take it apart.
- **Settle what was counted.** One wake instead of three for 20 workers, and the orchestrator has to find out by itself which turns it was never told of.
- **Leave an unconfirmed wake to a person the first time.** No line is ever read twice, and all workers' news waits overnight. This is what a reviewer should challenge first.
- **Tell again and new signals in one wake.** One wake less after a fault. But if that one is not confirmed, some of its signals are due for a person and some for another try, and `onod` has one tab and one attempt to settle for both.
- **Drop completions as soon as `agents_delete` is called.** Simpler, and wrong if the tab cannot be closed.
- **Wait a few seconds before waking an idle orchestrator.** Fewer wakes still, and every signal is late.
- **Drop repeated failures**, with only a count in `agents_get`. An orchestrator that never polls would not see it.
- **Slow down all failures of a worker, also of prompted turns.** The orchestrator would then wait up to 15 minutes for an answer to its own prompt.
