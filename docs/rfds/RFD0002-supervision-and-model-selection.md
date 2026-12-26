# RFD 0002: quieter supervision, and choosing a model

- Status: Draft
- Date: 2026-12-23
- Checklist: [RFD0002-implementation-checklist.md](RFD0002-implementation-checklist.md)
- Model: [`specs/supervision-v2.spock`](../../specs/supervision-v2.spock)
- Measurements: [2026-12-23-model-effort-and-read-receipts.md](../research/2026-12-23-model-effort-and-read-receipts.md)
- Changes RFD 0001: "Supervision", "The mailbox", and what `Session` stores

## Summary

An orchestrator is woken for turns it does not care about, and for turns it has already read. It also cannot choose how hard a worker thinks.

1. **A prompt can say that nobody waits for it.** `agents_prompt { quiet: true }` silences the `completed` of the turn that took it, and nothing else.
2. **Waiting completions become one message**, and those the orchestrator has already read are struck from it.
3. **`agents_create` takes `effort`** next to `model`. Both are stored as requested and passed again on a wake.

The rule behind 1 and 2: **a completed turn signals unless there is a recorded reason that it need not.** Anything forgotten, late or lost causes one signal
too many, never one too few. `failed` and `blocked` are never silenced or struck, and only failures that repeat each other are merged
([RFD 0004](RFD0004-wake-batching.md)).

## 1. Which turns signal

Four causes of noise, and what handles each:

| Noise | Handled by |
|---|---|
| The worker acknowledges a message that needed no answer | `quiet` |
| The worker waits for its own background job | nothing new in Claude Code and `agy`: Rex keeps them at `working`, so the turn is still open |
| Several turns end while the orchestrator is busy | merging (section 2) |
| The orchestrator has read the result already | receipts (section 2) |

`onod` takes turns from Rex's status, not from the raw `Stop` hook, so the second case is solved by RFD 0001 already. Codex reports `done` with a job still
running and does not go on by itself afterwards, so there the signal is right: somebody has to prompt it.

### `quiet`

`agents_prompt` gets an optional `quiet`, `false` by default. It is stored with the submission. When a turn ends as `completed` and `ono-otp` knows that a
quiet submission started it, there is no signal. These still signal:

- a turn that failed, was interrupted or has an unknown outcome, a block, and a crash;
- a completed turn with more to say: subagents still run or may run, or it called the question tool;
- a turn whose link to its submission has not arrived when it ends;
- every turn that a person or the agent itself started.

`agents_submission` shows the outcome of a quiet prompt like any other. `quiet` is part of the digest, so repeating a `requestId` with another value is
`idempotencyConflict`. The first prompt of `agents_create` cannot be quiet: to not hear about a worker, do not supervise it. If a person types into a quiet
turn, it stays quiet. They have the tab in front of them.

**Signals name their request.** A signal about a turn that took a known submission says so: `turn 21 completed for …`. So an orchestrator with several requests
out can tell which one is done.

### `superviseOnce` lasts until a turn completes

Today the first signal of any kind uses up a `once` supervision, so a worker that asks for permission is no longer watched when it finishes. From now on, only a
`completed` signal with nothing more to say uses it up, or the end of the session, and only if `ono-otp` can tell that the turn was not a quiet one:

| The turn that completed | `once` |
|---|---|
| is linked to a submission that is not quiet | used up |
| has no link, and no attempt at a quiet prompt is in doubt: a person's turn, the agent's own, or the first prompt of `agents_create` | used up |
| has no link, and an attempt at a quiet prompt is in doubt, so this may be its turn | signals, and **stays** |
| is linked to a quiet submission | no signal, stays |

A block, a failure, a rest, or a turn whose subagents still run leaves it too.

**An attempt is in doubt** from the moment `ono-otp` sends it until it is known what became of it. The doubt is stored for the worker's session, by attempt, and apart from the submission and from
`inFlight` and `unresolved`, since those forget an attempt whose text may still start a turn:

| What happens to the attempt | The doubt |
|---|---|
| `turn_linked` names its turn | ends. That turn is quiet, even if the prompt has been sent again since |
| `Busy` with nothing typed, which closes the attempt for good (section 2) | ends. If that rule is not adopted, it stays |
| `Busy` while something is being typed, `Delivered` without a link, or no answer | stays |
| It becomes unconfirmed, and a person chooses `read`, `resend` or `release` | stays. None of these says that no turn took it |
| Its message goes to another session | stays with the first one |
| The worker's session ends | ends, with the supervision |

A new attempt at the same prompt is in doubt for itself, and its link clears only itself. If a link never comes, `once` lasts until a turn that is linked to another submission completes. That is
more signals than asked for, not fewer.

With `superviseOnce`, a supervision covers one assignment: the worker is watched through blocks and failures up to the first completion that is known to count.

### A job that never ends

The other side of trusting Rex: an agent that leaves a development server running stays `working` for good, and its orchestrator hears nothing. So `onod` reports that
an agent is resting:

- Claude Code's `Stop` hook lists running `background_tasks`, and `agy`'s says `fullyIdle: false`. If ten minutes pass after such a hook with the turn still open
  and no later prompt or model-call hook, `onod` sends `resting { turn }`, once per turn.
- `ono-otp` makes it `[Supervision: completed]`, saying that the agent has stopped but its background jobs still run. It does not end the turn or use up `once`,
  and `quiet` does not silence it.
- **The gate does not wait for such jobs** (changed on 2026-12-25). It used to stay closed with the turn, so a `followUp` could wait for hours at an empty prompt. If only shells, monitors or MCP tasks of Claude Code run, a prompt is typed at once. It ends the turn
  as `completed` and gets one of its own, so the supervisor hears of the old turn then, and of the new one at its end ([RFD 0001](RFD0001-ono-sendai-architecture.md#a-turn-that-rests-beside-its-jobs)). A job that ends by itself still ends no turn.
- While a subagent runs, and in `agy`, the gate stays closed. The orchestrator can read the session, or stop the turn.
- If the `Stop` hook of Claude Code is lost, the ten minutes begin when `onod` sees from Rex that the turn rests.

For `agy` this is a hint from a hook, not state. If the hook is lost, nothing else changes. Ten minutes is a guess, to be adjusted with use.

## 2. Waiting completions

### Merging

When a `completed` signal is stored and the last waiting message about the same worker, under the same supervision, is about completed turns too, the turn joins
that message. The message keeps its place and names every turn and request, up to twenty. Then a new one begins.

- **Only into the last one.** With `completed 1, failed 2` waiting, turn 3 gets a message of its own. Otherwise the orchestrator would hear of 3 before 2.
- **Only without an open attempt.** `onod` may have typed the text already, and a turn added now would count as delivered without being in it. This
  includes attempts on an earlier orchestrator and unconfirmed ones.

`Busy` with nothing typed leaves the attempt open today, to be repeated under the same id. A message that met a busy orchestrator once could then never
merge. So `Busy`, unless it means "still typing", closes the attempt, and the next one gets a new id. The checklist has this rule modeled in `delivery.spock` before it is built.

### Receipts

A read counts only if the orchestrator's own conversation has it. `ono-worker` cannot know that: MCP callers share the account's token, so it does not see who asks, and
an answer can be lost on the way. The hook in the reader's tab can tell both.

1. An answer that shows how a turn ended closes with a **record**, on a line of its own and at most 512 bytes long. It names the worker, the turn, the outcome, the request if there is
   one, and a random token: `[ono record] worker=… turn=… outcome=completed request=… token=4f1c…`. `ono-worker` keeps what it issued for a day.
2. A hook after the tool call looks at the result of the outermost tool, and only for `ono`'s own tools or the script tool that wraps them. If the last line is a record, `onod` sends the whole line in
   `received { session, record }`. It knows the session from the calling process, as for every hook.
3. `ono-otp` compares the line with what was issued, byte for byte. If it matches and that session is now the recipient of a waiting message, the named turn is struck from it. When none
   is left, the message is settled.

The details matter:

- **The record says all that the signal would have.** So the token alone is worth nothing: a script that returns only the token, or a record cut short, does not match.
- **Only the last line of the tool's own result counts.** A record that turns up inside a transcript, a file or another command's output is text like any other.
- **What the hook sees is not always what the model gets.** Codex's hook sees the middle of a long answer that the model never gets. The end did arrive in the measurement, but that is one version and one
  length. Receipts therefore stay off for a harness until the tests below pass for it.
- **It strikes exactly the turn named**, not all earlier ones. Reading turn 5 says nothing about turn 3.
- **It strikes only plain completions.** Not a failure, a block, a rest, or a turn with a question or running subagents.
- **It counts for whoever holds the role when it is handled.** If the role changes hands before that, the new orchestrator still gets the signal. If the turn was struck before, it is settled, like a
  signal that was delivered before a handover, and is not sent again.
- **A subagent's read does not count**, since its parent may never hear of it.
- **Messages with an open attempt stay as they are.**
- Anything missing, different or uncertain leaves the signal in place.

**What a harness has to pass**, with the installed version, before its receipts count. `onod` names the tested versions, and another version gets none:

- The last line reaches the model unchanged for answers of every size `ono` sends, with the harness's own wrapping and cutting, and with a lower limit set in its configuration. Where it does not, the hook does not report it.
- If the turn is stopped after the hook ran and before the next model call, the next request to the model still has the answer.
- The hook tells a subagent's call from the session's own.

`agents_submission` carries receipts. `agents_history` does not yet.

| Reader | Receipts |
|---|---|
| Claude Code, Codex | the hook after a tool call, once tested |
| Pi | the extension's `tool_result`, only for the outermost tool: a `codemode` script can drop an answer. Once tested |
| `agy` | none: its hook does not show the answer. An `agy` orchestrator gets merging only. |

## 3. Model and effort

`agents_create` gets one field:

```ts
effort?: "low" | "medium" | "high" | "xhigh" | "max"
```

These are the levels that all four agents know. The others (`off`, `none`, `minimal`, `ultra`, `persistent`) belong to single agents and are left out.

| | Model | Effort |
|---|---|---|
| Claude Code | `--model M` | `--effort E` |
| Codex | `--model M` | `-c model_reasoning_effort="E"` |
| `agy` | `--model M` | `--effort E` |
| Pi | `--model M` (`provider/id`) | `--thinking E` |

**The path.** `agents_create` args, then `Opening::AgentsCreate { prompt, model, effort }`, `OpenTab.effort`, `LaunchRequest.effort: Option<Effort>`. `Effort` is an enum in
`ono-harnesses`, and each adapter maps it, for a start and a resume.

**What is refused.** Another value is refused before anything opens. The codes in this section are those of `ono-otp`. `agents_create` shows `invalid_argument` as `unsupported`, as most `agents_*` tools do. `agents_wake` shows `unsupported` as it is. That check has to be ours: in an interactive tab none of the four refuses a bad effort. They
warn and use their default, or pass it on.

**What is not refused.** Whether this model has this level. `ono` has no catalog yet, and copying one would age badly. `gemini-4-neon` has no `max`, for example, and `agy` then
warns in its tab and uses the default. The descriptions of the tool say so. When `agents_models` is served, `agents_create` can check against it. An unknown model behaves as the agent
decides: a failed turn, a failed open, or a default with a warning.

**What is stored.** `Session` gets `requested: { model: string | null, effort: Effort | null }`, and `agents_get` and `agents_list` show it under that name. It is what was asked for,
not what runs: the agent can fall back, and a person can switch in the tab. `null` means that the agent's own configuration decides. This replaces the deferral of `Session.model` in RFD 0001.

**A wake passes both again.** Claude Code and `agy` forget the effort on resume, and Codex forgets the *model* if it gets only an effort. So `ono-otp` copies `requested` to the new session, and
`Opening::AgentsWake { model, effort }` carries it.

**An effort alone changes only the effort.** That has to hold for an old conversation too, on a wake and for `agents_create` with a `sessionId`. Codex writes the model into its transcript for each turn
and each change, so its adapter reads the last one there and passes it with the effort. `onod` keeps no copy: the model belongs to the conversation, which other sessions, or a person outside `ono`, can go on with and change.
`requested.model` stays `null`, since nobody asked for it. The transcript has to be this conversation's, by its first line, and in the Codex home that the agent gets.
Codex does not promise the format, so a line after the last model that is damaged or not as expected makes the open fail and say to give a model. An older model is never taken instead. A new conversation gets the configured one.

**Not included.** `agents_configure` stays refused, since `onod` cannot change an open agent. Its `thinkingLevel` keeps its name. Defaults per project can follow if orchestrators keep repeating themselves.

**Old daemons.** `onod` ignores fields it does not know, so one from before this change would open the agent without the effort and say nothing. `onod` therefore says when it connects that it knows `effort`, and
without that `ono-worker` answers `unsupported`, for a create with an effort and for a wake that has a model or an effort to pass, since such an `onod` ignores both on a wake. An open that was sent and has no answer is not repeated to such an `onod` either.
It waits, with its request ID, for one that knows `effort`: the machine may have been downgraded meanwhile, and the answer may only have been lost. `onod` says so in a header of the handshake, `ono-features: effort`, because the worker repeats its open commands before
`onod` has said anything.

## 4. What the model checks

`specs/supervision-v2.spock` is separate from `ono-otp.spock`, which already has 40 million states. It has one worker with two turns, or three where stated, and two sessions that take the orchestrator role in turn. It takes from
`ono-otp.spock` that events arrive once and in order. Section 3 has no concurrency and is not modeled.

Four models are searched in full and hold:

| Model | States | Shows |
|---|--:|---|
| `supervision_v2` | 860,160 | Every line a supervisor is owed waits or is settled; whoever holds the role when a line is settled has it in its own conversation; a quiet turn whose link came in time leaves nothing waiting; failures and blocks are never put together with anything; messages keep the order of turns |
| `supervised_once` | 3,963,386 | The same with `superviseOnce`, except that a quiet turn with a late link may cost more signals: the supervision outlasts such a turn, and does end with the first completion that is known to count |
| `three_turns_in_order` | 1,745,882 | The same with three turns, which is what it takes to get messages out of order. Nobody reads in this one |
| `long_rests_are_noticed` | 860,160 | An agent that rests while its jobs run is reported in the end, or goes on |

Nineteen more each drop one rule and must fail:

| Rule dropped | What breaks |
|---|---|
| Quiet turns are silent | one wakes the orchestrator |
| Quiet covers only plain completions (two models) | a failure, or a question, is lost |
| Turns that nobody asked for signal | a turn that a person started is lost |
| A merged message keeps the older turns | the older turn is lost |
| Only completions merge | a failure ends up in a message about completions |
| Merge only into the last message | a turn is told before an earlier failure |
| Do not merge into an open attempt | a turn is settled that was never typed |
| An answer sent is not yet read | a turn is settled whose answer was lost |
| A receipt states the fact | a bare token settles a turn that the reader knows nothing of |
| The reader has to hold the role | another session reads it away |
| A subagent is not its parent | the parent never hears of the turn |
| A read covers only the turns it names | an older, unread turn is settled |
| A read covers only plain completions | the report of a rest is settled unread |
| A read strikes turns, not messages | another turn in the same message is lost |
| `once` outlasts a block | the completion after it is lost |
| `once` outlasts a turn that may be a quiet one | the requested completion after it is lost |
| The doubt about a quiet attempt outlasts a resend or a release | the same |
| Long rests are reported | the orchestrator never hears of the agent |

Three show that the interesting cases happen: three turns in one message, a read that saves a message, and a failure that keeps its place between two completions.

**Not modeled:** reading together with a third turn; two attempts at one message at the same time, as after a handover (merging and striking leave such a message alone); how `Busy` closes an attempt; a quiet prompt that was typed and never started a turn, which only makes `once` last longer; the limit of twenty; `subagents_ended`; more than one worker;
explicit supervisors; crashes; how a record is compared, and that the hook and the model see the same last line, which is what the tests per harness are for; and time, so ten minutes is only "in the end".

## 5. Alternatives

- **Signal only turns that answer a request.** Drops turns that a person or the agent started, and any whose link is late. The control for it fails after one turn.
- **Signal only when the worker says it is finished**, with a tool like `agents_report`. A worker that forgets leaves its orchestrator waiting forever, and one that reports too early silences the real end. It can be added on top later, as more detail in a signal.
- **A cursor: everything up to the last read turn is read.** Simpler to store, and loses the unread turn before it.
- **Count a read when the answer is sent.** Needs no hooks, and loses the turn if the answer is lost or somebody else asked.
- **Hold signals back for a while, to merge more.** Delays every signal for the sake of a few. An orchestrator that is ready gets its message at once, as today.
- **One digest of all workers.** Fewer prompts still, but one unconfirmed delivery would then hold up news of every worker. [RFD 0004](RFD0004-wake-batching.md) does it after all, without that: its signals are told again without a person.
