# RFD 0008: why a turn failed

- Status: Implemented. One check is open: the first real usage limit
- Date: 2026-12-24
- Checklist: [RFD0008-implementation-checklist.md](RFD0008-implementation-checklist.md)
- Model: [`specs/failure-causes.spock`](../../specs/failure-causes.spock)
- Measurements: [Why a turn failed](../research/2026-12-24-failure-causes.md)
- Changes [RFD 0004](RFD0004-wake-batching.md): when a repeated failure is held, and the first point of its "Limits"

## Summary

A wake says "failed with an error". An orchestrator cannot tell a usage limit, where it should wait or use another harness, from a dropped connection, where it should just try again.

1. **A failure gets a cause from a closed set**: `usage_limit` with an optional reset time, `auth`, `overloaded`, `connection`, `other`. No text of a provider goes along.
2. **No failure waits for its cause.** The signal goes out when program status says `error`. A cause that is known by then goes with it. One that comes later is a second event about the same turn.
3. **A kind of cause that the reader has not been told ends the hold of RFD 0004.** The same kind stays held, also with another reset time.
4. **ono-sendai does nothing at the reset time.** The wake names it, and the orchestrator decides.

## 1. The cause

```rust
pub enum FailureCause {
    UsageLimit { resets_at: Option<ResetsAt> },
    Auth,
    Overloaded,
    Connection,
    Other,
}
```

`ResetsAt` is whole seconds since 1970, with `#[ts(type = "number")]`: `ts-rs` makes a `u64` a `bigint`, and JSON has a number. It is parsed from a field that is a number, and never from a sentence. It has to be in the future by `onod`'s clock and at most 32 days ahead. Otherwise it is left out, and the kind stays.

| | `usage_limit` | `auth` | `overloaded` | `connection` |
|---|---|---|---|---|
| Claude Code, transcript | `apiError: usage_limit_reached` | `apiErrorStatus: 401` | `apiErrorStatus: 429` or `529` | `apiError: connection_failed` |
| Codex, transcript | `usage_limit_exceeded` | `unauthorized`, or a status of 401 | `server_overloaded`, `rate_limit_exceeded`, or a status of 429 or 503 | `http_connection_failed` or `response_stream_*` without a status |
| `agy`, `Stop` hook | `Error 429` with `QUOTA_EXHAUSTED` | `Error 401` | `Error 429` or `Error 503` | `doRequest: error sending request` |
| Pi, extension, of the last attempt | 429 with `anthropic-ratelimit-unified-status: rejected` | 401 | 429, 503 or 529 | not recognized |

Everything else is `other`. The first match from the left counts. For Codex, `unauthorized`, `rate_limit_exceeded` and the whole column `connection` are from its source and were not captured.

- **A short rate limit is `overloaded`.** What to do is the same: try again soon. If it were a `usage_limit`, an orchestrator would move work away for nothing.
- **Reset time.** Claude Code: `quotaLimits.resetsAt`. Codex: of the windows in the turn's last `token_count`, the one that is used up, and the later one if both are. Pi: the header. `agy`: none.
- **Some limits are not recognized.** Claude Code with an API key reports one like any 429, so it is `overloaded`. A dropped connection in Codex is `other`.
- **`agy` has only text.** `onod` compares fixed words at fixed places in it and passes on the kind. A provider that writes such words into its message can cause a wrong kind, and nothing more.
- **Claude Code's rejected key** is a block (`blocked:auth`) and stays one.

### Why no text

A provider's message is text from outside. In a wake it would stand in the orchestrator's prompt, where it could give instructions. It is also long, and changes with each request ID, so it could not be compared.

So the text stops in `ono-harnesses`. The adapter returns a `FailureCause` or nothing, and there is no field in the event, the store or the log of `onod` that could hold more. Pi's extension sends the HTTP status and the parsed numbers, and not `errorMessage`.

## 2. When it is told

### `onod`

Program status alone ends a turn, as today.

| What happens | What `onod` does |
|---|---|
| Evidence comes while the turn is open (`agy`, often Codex) | Keeps it until the turn ends. It is dropped if the turn completes or is interrupted |
| `error`, and evidence is there | `turn_ended` with `cause` |
| `error`, and none is there | `turn_ended` without `cause`, **at once**. The question stays open |
| Evidence comes while the question is open (Claude Code, Pi, some of Codex) | A new event, `failure_explained { turn, cause }`. The question is closed |
| Evidence for another turn, or a second one for the same | Nothing |
| The next turn begins, the session ends, `onod` restarts or loses sight of the tab | The question is closed. The cause stays unknown |

- **At `error`, `onod` reads the end of the transcript once**, as it does today for the model. The read is local and limited in size, and it waits for nothing. If it finds no evidence, it tries again after 50 ms, 200 ms, 1 s and 5 s, and then gives up. The latest line that was measured came after 0.3 s.
- **Evidence has to name its turn.** The prompt ID of a hook is for the turn that is open or the next one. It is dropped when a turn ends that nobody saw begin, at an adoption, and when a background job begins the next turn. Codex: `turn_id`. Claude Code: the error line follows the prompt with this turn's `promptId`, with no other prompt between them, and is not a subagent's. `agy` and Pi: the turn that is open when the hook comes, or else the one whose question is open. Their next prompt hook closes that question and drops what was noted, and a hook that comes while the tab is out of sight counts for no turn.
- **`onod` keeps the harness's ID for every turn.** Before, it stored `native` (`prompt_id`, `turn_id`) only in `located`, for turns that it links to a prompt of its own. A turn that a person starts in the tab, or that begins with the launch prompt, would never get a cause. So the ID is taken from `UserPromptSubmit` itself: for the open turn, or the next one if none is open. If a turn takes several prompts, the latest counts. A turn without such a hook, such as one that a background job starts, gets no cause.
- **An attempt that was tried again is forgotten.** Transcript lines and `agy`'s hook come only for the end of the turn. Pi's events come for each attempt, so its extension needs the rules below.
- **Claude Code's `StopFailure` hook is not installed.** It comes before the transcript line, but cannot tell a usage limit from a rate limit. With both, a turn would have two causes that contradict each other.

### Pi's extension

Pi reports a provider's answer in `after_provider_response`, and calls it for no dropped connection. Without care, a 429 of the first attempt would become the cause of a turn that ended with a dropped connection. The extension keeps one record, `response`:

| Pi's event | What the extension does |
|---|---|
| `before_provider_request` | Clears `response`. This comes before **every** request: each retry, and each further call of the model in a turn |
| `after_provider_response` | Sets `response` to the status and the parsed limit headers |
| `message_end` of the assistant | Keeps its `stopReason` |
| `agent_settled` | If the last `stopReason` is `error` and there is a `response`: runs `ono hook` with it, **and does not wait for it**. Then clears both |
| `before_agent_start` | Waits for a report that is still running, for at most 1 s, and then goes on as today |

- **Not `message_start`.** For the assistant it comes *after* `after_provider_response`. Clearing there would wipe the answer that is wanted.
- **Not before `agent_settled`.** After `message_end` and `agent_end` Pi can still try again. `onod` never hears of an attempt that did not end the turn.
- **Why it does not wait.** Pi sets its status to `error` only when the handler of `agent_settled` is done. Waiting for `ono hook` would hold back the failure itself. So the report usually arrives after the status, and Pi's cause is a late one, as Claude Code's is.
- **Why the next run waits.** Pi has no ID for a turn. The wait keeps a report from arriving in the next one. If it takes longer than 1 s, it is ended and the cause is lost.
- 429 and then a dropped connection: `response` is empty, nothing is sent, and the failure stays without a cause. A stream that is cut after its headers has the status 200, which is `other`.

### `ono-otp`

`turn_ended` stores the signal and wakes the reader as today, with the cause in its words.

**It has to remember the failure.** Once a wake is confirmed, its signals leave the mailbox, and "was told" looks the same as "nobody supervised it". The request that the turn was for is gone too, since `origins` drops it when the turn ends. `endedTurns` does not help: `pruneTurns` drops a worker's entries in the same transition, unless a prompt still waits for its link. So the session gets a field of its own:

```ts
/** The last turn, if it failed and its cause is not known. */
unexplained?: { turn: string; eventId: string; run: string; requestId?: string } | null;
```

It is set by a `turn_ended` with `errored` and no `cause`. The first `failure_explained` for it, the next `working` or `turn_ended`, and `ended` remove it. There is at most one for each session.

**`failure_explained { turn, cause }`** is acknowledged always, and does something only if `unexplained.turn` is `turn`. That says that the turn is known, that it ended with `errored`, and that it has no cause yet. Then, in this order:

1. **Each waiting signal that has `eventId` in its lines, and that no wake has named, gets the cause in place.** Several supervisors can each have one. The words are made anew from `turn`, `requestId` and the cause, so "for `<requestId>`" stays. In a folded signal the cause goes into `run.causes`. Folding keeps the last line, and the failure in question is always the last.
2. **Each other supervisor that hears of `failed` gets a late signal**, unless the cause is `other`. This is decided for each one alone, with the rule of `store()` that a reader is told once if it supervises by role and by name. A reader that has a signal from step 1 gets none.

| For one supervisor, the failure's signal | What happens |
|---|---|
| Waits, and no wake has named it | Step 1. There is one wake |
| Is in a wake that is typed, unconfirmed or was given up on | Step 2. **The text of that wake is not changed** |
| Was told | Step 2 |
| Was told or typed, and the cause is `other` | Nothing. The first wake said as much |
| Never existed, since it does not supervise the worker or not for `failed` | Nothing |

- "Named by a wake" is the test that `merge()` has today: any open, undecided or past wake, of any reader. If two supervisors have the same failure and only one was typed to, the other gets two signals. They wait together and are told in one wake. The same goes if the one was told already: its wake is a past one for as long as the other's signal waits.
- A supervisor that is added between the failure and its cause gets the late signal alone. It names the turn, so it can be understood by itself.
- A late signal has the ID of the `failure_explained` event and the `run` of the failure, with `isLate: true`, `repeats: 0` and one cause. It is no further failed turn: it is not counted, and nothing is folded into it. It uses up no `superviseOnce`.

The text of a wake is fixed once it may have been typed (RFD 0004). If a cause were added to it, its answer would settle something that nobody read.

**The price is a second wake.** With Claude Code and Pi the cause is late, so an idle orchestrator hears of a failure twice: that it failed, and shortly after (about 0.1 s in Claude Code) why. There is at most one such wake for each failure, and section 3 limits them further. A grace period of half a second would save it, but then failures wait for their causes, which rule 2 forbids.

### The words

| | |
|---|---|
| With a time | `turn 4 failed: usage limit, resets 2026-12-24T18:56Z` |
| Without | `turn 4 failed: usage limit` |
| `auth` | `turn 4 failed: the provider rejected the login` |
| `overloaded` | `turn 4 failed: provider overloaded or rate limited` |
| `connection` | `turn 4 failed: no connection to the provider` |
| `other` or unknown | `turn 4 failed with an error`, as today |
| For a request | `turn 4 failed for req-7: usage limit` |
| Late | `turn 4 failed for req-7 because of a usage limit, resets 2026-12-24T18:56Z` |
| Repeated | `3 turns failed, from turn 4 to turn 6: usage limit, resets 2026-12-24T18:56Z; no connection to the provider` |
| Repeated, some of them `other` | `2 turns failed, from turn 5 to turn 6: no connection to the provider; another error` |

All words are ono-sendai's. The time is in UTC and rounded up to the minute, so that nobody who goes by it is early.

## 3. The hold of RFD 0004

Today a run is turns that failed with the same `outcome`, and for 15 minutes after a reader was told of one, more of them wake nobody. **Runs stay as they are.** A run gets `causes`, the known causes of the failures that a signal stands for. The window gets `told`, the kinds that its reader was told.

| A repeated failure, window open | |
|---|---|
| Its kind is in `told` | Held |
| Its kind is not in `told` | **Wakes at once** |
| No cause yet | Held. If its cause comes and is new, it wakes then |
| Late cause, by the same two rules | Held or not |

In `isHeld`, for the window of this reader, worker and run:

```ts
(run.isLate || run.repeats > 0) && run.causes.every(({ type }) => window.told.includes(type))
```

- **`isLate`** is needed because `repeats > 0` is how the first failure of a run is recognized today. A late signal has `repeats: 0` and must be holdable all the same.
- **All kinds have to be told, not only the last.** Turn 5 `connection` (told), turn 6 `usage_limit` (new) and turn 7 `connection` are folded into one signal. It has news and is not held.
- An unknown cause adds nothing to `causes`. A signal with none is held, as today. `other` is in `causes` and can end a hold, so a folded signal names it: "another error".
- When a wake is confirmed, the kinds of each of its signals are added to `told`, and `other` for a signal without any.
- **Only the kind is compared.** Reset times can differ by a second from one failure to the next, and each would wake.
- **`told` has every kind since the window first opened, not only the last.** Otherwise a worker that alternates between `connection` and `overloaded` wakes its reader each time, which is what RFD 0004 stopped. With `told` there are at most five wakes in a window that goes on, one for each kind. The rare second try of a wake that was given up on comes on top.
- A failure without a cause counts as `other`. So `other` after it is no news, and each of the four other kinds is.
- The window still belongs to a reader, a worker and a run. A successor in the role has been told nothing. When the window ends, `told` ends with it, and what was held is told, as today.
- The rest stands: the first failure of a run is never held, a turn with a prompt begins a run, and held failures come along with other news.

**A new cause does not begin a new run.** That would be simpler, but the first failure of a run is never held, so two alternating causes would wake every time.

Held failures are folded into one signal that keeps only its first and last line. So `run.causes` has one entry for each kind, with the latest time, and folding joins the entries of both. Else the kind of a turn in the middle is lost, and its reader never hears of it.

## 4. The reset time is only shown

ono-sendai sets no timer, sends no prompt and types no "continue" at `resetsAt`. It cannot know whether the work is still wanted, whether it has moved elsewhere, or whether the time is right. The orchestrator has what it needs:

- `projects_timer_set` (RFD 0005) with the minutes until then, to come back to it.
- `agents_create` with another harness, to go on now.

`ORCHESTRATOR_CONTRACT` gets one sentence that names both.

## 5. Stored state and older versions

- `cause` in `turn_ended` can be missing, and so can `causes` and `isLate` in a stored run, `unexplained` in a stored session and `told` in a stored window.
- **A window without `told` counts as `{ other }`.** Each wake from before the change said "failed with an error", which is what `other` says. So `other` does not wake again right after the update, and each of the four other kinds does, once.
- **A kind that `ono-worker` does not know becomes `other`.** `protocol.ts` must not answer `Malformed`, because that closes the connection of the whole host. The same goes for a `resets_at` that is not a number: it is left out. So a later `onod` can add a kind, such as `billing`.
- **An older `ono-worker`, or one that was rolled back, gets no `failure_explained`.** It would refuse the type as `Malformed` and close the connection of the host, again and again, since the event stays on file until it is acknowledged. So `ono-worker` names `causes` in its `hello`, and without that `onod` sends an `unblocked` for a record that nobody knows in its place, as it does for a `gap`. Nothing behind it is sent before the `hello`. That worker never hears the cause. It ignores `cause` in `turn_ended`. The order of the deploys only decides from when on causes are told.
- **An older `onod` does not start while a `failure_explained` is on file**, for any of its agents: it cannot read that session and stops with "unknown variant `failure_explained`". Tried with the `onod` before this one. The same goes for `gap`, for `continued` ([RFD 0001](RFD0001-ono-sendai-architecture.md#a-turn-that-rests-beside-its-shells)), and an `onod` from before that. The event is gone once a worker has acknowledged it, so let `onod` connect before going back. If it is too late, start the newer one again and let it connect. A `cause` in `turn_ended` does no harm. For an agent that a person started and nobody has adopted, no `failure_explained` is stored, because nobody would acknowledge it.
- **Pi's extension has to be installed again** with `ono hooks install --harness pi`. Until then failures in Pi have no cause.
- An older `onod` sends neither, and everything is as today.
- `failure_explained` is an event in the session's order and is acknowledged like any other. It is not the beginning or end of a turn, and changes neither the clock of `silent` nor whether the session is ready.

## 6. The model

`specs/failure-causes.spock` has one worker with up to three failing turns, two sessions that can hold the role, evidence that comes before the status, after it, in a later turn, twice or never. Before a turn ends, any number of attempts can fail, each with an answer that is noted or, like a dropped connection, without one. `auth` and `overloaded` follow the same rules as `connection`, so three kinds stand for five.

| Property | Broken without the rule (control) |
|---|---|
| A failure is known as soon as status fires | `a_failure_waits_for_its_cause` |
| A cause that is told is the one that ended that turn | `a_cause_goes_to_the_next_turn`, `an_attempt_counts_as_the_end` |
| Late evidence reaches `ono-otp` if the next turn has not begun | `a_late_cause_is_dropped` |
| What `ono-otp` knows waits until a reader was shown it | `a_cause_joins_a_typed_text`, `a_told_failure_stays_unexplained` |
| Nothing is told anew once it is settled | `evidence_counts_twice` |
| Only a kind that the reader was told is held | `a_new_cause_is_held` |
| A failure that says nothing new wakes nobody | `an_unknown_cause_is_news`, `every_failure_wakes` |
| At most one wake for each kind while a window goes on | `only_the_last_cause_is_remembered`, `another_time_is_news` |
| A late signal never says only "an error" | `other_is_told_late` |
| A reset starts no turn | `a_reset_starts_a_turn` |
| Everything is told in the end (liveness) | none |

| Model | States | |
|---|---|---|
| `failure_causes` | 718,433 | Three turns, all orders of evidence |
| `causes_with_times` | 3,160,901 | The same with reset times |
| `causes_and_handovers` | 110,786 | Two turns, the role changes hands |
| `causes_and_giving_up` | 93,081 | Two turns, wakes that are given up on and answered late |
| `all_of_it` | 4,920,706 | Two turns, with all of these |
| `causes_are_told` | 15,065 | Liveness, if wakes are taken and windows end |

Five more models are witnesses. They show that these can happen at all: a cause with its failure, a cause after the wake, a new cause that ends a hold, an equal one that is held, and a noted attempt that is forgotten before the turn fails without evidence.

**The review found a rule that was not tested.** In the first version a failed attempt left no trace while the rule was on, so nothing had to be forgotten. Now an attempt is noted and the next one clears it. The control `an_attempt_counts_as_the_end` fails with the case from the review: a usage limit, then a dropped connection that is reported as a usage limit.

**One property was too strong.** The limit of one wake for each kind did not hold when wakes are given up on: a second try is a wake too. RFD 0004 allows that second try, so the property is not asked of those two models, and section 3 says so.

**The shipped `ono-otp` runs against it**, with 512 random runs of 40 steps for each of five models:

| Drive | What it adds |
|---|---|
| `causes_drive` | Three turns, with evidence of older turns and second evidence, which `ono-otp` has to ignore |
| `handovers_drive` | The role changes hands |
| `times_drive` | Reset times |
| `held_drive`, `held_times_drive` | Only the short ways to a failure that is held, or that ends a hold |

Thirteen more each break one rule in the shipped code, and the drive has to notice. Three things are left out: failed attempts, of which `ono-otp` never hears, wakes that are given up on, and a handover while a wake is open. The tests of `ono-otp` and the drives of `wake-batching.spock` have those.

One difference is allowed for. If a folded signal stands for a failure with a known cause and one without, `ono-otp` adds only the known kind to `told` (section 3), and the model adds `other` too. The wake did not say "an error", so an `other` that follows is told and not held.

**What it does not cover:**

- **`onod` does not run against it.** The driver plays its part. Its rules have tests (`crates/onod/tests/causes.rs`), and so has Pi's extension.
- Folding, and room for only some workers in a wake. The model keeps each failure as a line and opens a wake if any of them is not held. The rule for `run.causes` in section 3 is meant to give the same answer for a folded signal, but the loss of a cause in the middle cannot show up in the model. The drive below runs into it, and there are tests for it.
- Two supervisors of one worker at the same time. The model has one reader after another. The two steps for `failure_explained`, and the rule for a reader with two supervisions, only have tests.
- How `ono-otp` remembers the failure. In the model the event is always about the last turn.
- What is told again and what is new share a wake here. In RFD 0004 they do not.
- How evidence is found and parsed, and the tries after 50 ms to 5 s. In the model evidence just comes, or does not.
- Time. A window can end at any moment, and only one can be open for each reader.
- "A reset starts no turn" says little: the model has no such step unless the control adds it. It is written down so that nobody adds one unnoticed.

## 7. Limits

- The formats were captured with made-up answers of a provider, and the transcripts are not a documented interface. If one changes, the cause goes missing and the failure is told as today.
- A cause that is found after the next turn has begun is dropped.
- Pi has no ID for a run. Its extension stops a report after 1 s, before the next run, but cannot take back one that `onod` has received and not handled yet. If `onod` is stuck for that long just then, the next turn can get the cause.
- To look for a cause, `onod` reads the transcript that the hook names, wherever it is. Reading transcripts for others (`agents_history`) also asks that it is in the harness's directory. Here only one of five kinds and a time come out of it.
- A second usage limit with a much later reset, say weekly after five-hour, is held like a repeat, for 15 minutes at most.
- A late cause that is held is told when its window ends, though its failure was told before. This is one wake too many, not one too few.
- Failures that repeat for hours are still told every 15 minutes, also if the reset is known to be later.

## 8. Questions, and what the review answered

1. **Billing.** A quota or credit that is used up does not reset by itself. Codex reports some of these as `usage_limit_exceeded`, so they become `usage_limit` without a time. Claude Code's `billing_error` was not captured and is `other` here. *Answer: five kinds for now. `billing` can come once it was captured, and section 5 keeps that possible.*
2. **`agy`.** Comparing fixed words in its text. *Answer: acceptable, since only a kind comes out of it.*
3. **The second wake** for a first failure. *Answer: worth its cost, for Claude Code.* The measurement of Pi came after the review and makes it the usual case there too.
4. **A rate limit as `overloaded`.** With an API key in Claude Code this hides real usage limits. *Answer: right, since both call for trying again soon.*

## Rejected

- **Waiting briefly for the cause.** Section 2.
- **`endedTurns` to recognize the failure.** The review proposed it. As section 2 explains, it is almost always empty by the time a late cause comes, so nearly every late cause would be dropped.
- **The raw message, shortened or quoted.** Section 1. Quoting does not stop an agent from following it.
- **Reading the reset time from text**, such as "resets 12:55pm (America/Mexico_City)". It depends on language, time zone and version, and a wrong time is worse than none.
- **Rex's `msg`.** It comes with the status, but it is the same raw text.
- **A hold until `resetsAt`.** The time can be wrong or missing, and RFD 0004 promises a word every 15 minutes.
