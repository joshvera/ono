# Phase 0 harness probes

Measured on 2026-12-22 with Claude Code 2.1.356, Codex 0.179.0 (`--no-daemon`), `agy` 1.6.2, Pi 1.10.0 and
Rex 1.0.1 on macOS. Continues [How each agent reports the end of a turn](2026-12-22-turn-endings.md) and
answers the open questions in Phase 0 of the
[checklist](../rfds/RFD0001-implementation-checklist.md).

**Result:** the delivery model's assumptions about ordering held in every run, after successful and after failed
turns. That is evidence, not proof: section 2 says what a counterexample would cost. Seven other findings
need a change or a decision in RFD 0001; they come first. **Still outstanding: ⌘W in the app**, which needs a
person.

## What the RFD should change

1. **`agy`'s hooks do carry the prompt**, as `lastUserInput`, in `SessionStart` and `PreInvocation`. `agy` can
   be confirmed by marker like the others, so "`agy` is a guess" no longer has to be true.
2. **A smaller `initialNumSteps` does not mark a compaction in `agy`.** It only ever grew. The transcript does
   mark it, with a `CHECKPOINT` step, and every hook carries the transcript's path.
3. **Codex reports `done` while its subagents still run.** Claude Code and `agy` stay `working`. A
   coordinator would hear `completed` for a Codex worker whose subagents are still busy.
4. **Codex's question never blocks.** The tool returns at once and the turn ends `done`, so a
   coordinator is told the worker finished when it is waiting for an answer. How to tell the coordinator is
   an open supervision decision.
5. **Claude Code can go `idle` with the prompt back in its composer.** This happens on Esc before any
   output, in 5 of 5 tries. The gate opens, and the next paste is appended to the old text and sent with it
   (4 of 4). `agy`, Codex and Pi leave the composer empty.
6. **Claude Code's prompt hook also fires for its own messages**, for example when a background subagent
   finishes (`<task-notification>…`). "A hook with no marker means a person typed something else" is wrong
   for these.
7. **A person can cause a `crashed` ending.** Ctrl+C twice in an idle Codex exits with
   `signal: interrupt`. A hangup gives exit 129 in Claude Code and `signal: hangup` in Codex, but exit 0 in
   `agy` and Pi.

Also, **the conversation id still has to come from hooks**: Rex has it for Codex and Pi only.

## Method

All four ran in tabs of isolated Rex servers with their own sockets and state directories, each with
its own `HOME`, `CLAUDE_CONFIG_DIR` or `CODEX_HOME`. All used one local fake model server that speaks the
Anthropic, OpenAI Responses and Gemini protocols, logs every request, and answers, stalls, fails or calls
a tool depending on a word in the prompt. `agy` reached it with `modelProvider: "gemini"`, a dummy
`GEMINI_API_KEY` and `GOOGLE_GEMINI_BASE_URL`, so no real account was used.

Hooks recorded their input and returned a unique text each time. Looking for those texts in the logged
requests shows what the model really received. Status comes from Rex's events and hook times from the
hooks, on the same clock.

There were about 140 tabs and 400 prompts. Counts are given where a case was repeated. Other cases ran once or
twice, so they show what happens, not how reliably.

## 1. Status in the remaining cases

| | Claude Code | Codex | `agy` | Pi |
|---|---|---|---|---|
| Resumed, no prompt yet | `idle` | `idle` | `idle` | `idle` |
| Turn over, subagent still running | stays `working`, `done` after the subagent and a follow-up turn | **`done` at once**, nothing when the subagent ends | stays `working`, `done` after the subagent and a follow-up turn | no built-in subagents |
| Manual compaction | `working`, `done` | `working`, `done` | `working`, `done` | `working`, `done`; `error` if there is nothing to compact |
| Question | `blocked:question` | **never blocked**: `working`, `done` | `blocked:question` | `blocked:question` (extension dialog) |
| Esc at the question | `idle` | not applicable | `working`, then `done`: the turn goes on | `working`, then `done`: the turn goes on |
| Clear or new conversation | `working`, `idle` | `idle` | `idle` | `idle` |

- **Resume does not replay an old state.** No resumed tab reported `done` or `error` before its first turn.
- **Subagents.** The test subagent ran for 14 seconds. Codex announced it only through its `SubagentStart` and
  `SubagentStop` hooks, which carry an `agent_id`. Claude Code briefly showed a second status record named
  after the subagent, and removed it while the subagent was still running, so that record cannot be used
  to follow it.
- **`agy`'s `Stop` hook** says `fullyIdle: false` when it fires with a subagent still running. Its status was
  right without it.
- **`agy` subagents run the same hooks in the same tab**, including `SessionStart`. In their payloads
  `rootConversationId` differs from `conversationId`; in the main conversation the two are equal.
- **Codex's question** is the tool `request_user_input_async`. It behaved the same in plan mode. The
  question stays on screen as plain text, and only the `PreToolUse` hook shows that one was asked.
- **Claude Code's question also fires `PermissionRequest`**, so an approval hook must tell questions apart.
- **Claude Code's auto mode** can open its own dialog, when its safety check cannot run. That one is `blocked`
  with no kind.
- **`agy`'s first run** asks for a theme and for consent to data collection, both `blocked:question`, before the
  folder-trust question. It reports the main record for all of them.

### `agy` on an API error

| Failure | Status | Hook |
|---|---|---|
| Request refused (HTTP 400) | `working`, `error` at once | `Stop`, reason `ERROR` |
| Connection dropped every time | `working` for 138 seconds of retries, then `error` | `Stop`, reason `ERROR` |

So a lost connection looks like a long turn for over two minutes.

## 2. Hook and status order

**Does the harness wait for its prompt hook?** Yes, all four. With the hook delayed by 3 seconds, no model
request left before it returned, so no turn could finish before it.

| | First report after Enter | Hook runs | Esc while the hook runs |
|---|---|---|---|
| Claude Code | `working` | after `working` | `idle` at once; the prompt returns to the composer |
| Codex | `working` | after `working` | `idle` at once, `Interrupt` hook |
| `agy` | `working` | after `working` | `idle` at once, no hook |
| Pi | none until the hook returns | **before `working`** | no effect until the hook returns, then `working`, `idle` |

- The order was the same every time: `working` first for Claude Code (55 of 55 prompts), Codex (57 of 57) and
  `agy` (157 of 157), the hook first for Pi (47 of 47).
- **An interrupted hook is killed.** In Claude Code, Codex and `agy` the hook had read its input but never got to
  finish. `ono hook` must report the marker before it waits for anything, and the text it would return is
  lost.
- In Pi a slow hook leaves the old state showing. While it runs, the tab looks as if nothing was
  submitted, and a second Enter would come too early.

**Does Esc before any output put the prompt back in the composer?** Only in Claude Code. The model request was
held open with nothing shown, Esc was pressed, and then a second prompt was pasted and sent. The prompt hook
shows what the harness received:

| | Prompt back in the composer | Second prompt as received | Tries |
|---|---|---|---|
| Claude Code | **yes** | **both prompts joined** | 2 of 2 |
| Codex | no | the second one only | 2 of 2 |
| `agy` | no | the second one only | 8 of 8 |
| Pi | no | the second one only | 2 of 2 |

All four reported `idle` after Esc. `agy` was tried at 0.3, 1 and 3 seconds, on first and later turns. It prints the
interrupted prompt in the conversation above, with "Interrupted", which is not the composer.

In `agy`, Codex and Pi the interrupted prompt stays in the conversation, so the model still reads it on the next
turn. Sending the same message again after an interrupt would show it twice.

**Does any harness repeat an old `done` or `error` before `working`?** Not seen, after either state.

Each prompt was pasted as soon as the last turn had ended, with Enter 200 ms later:

| State before the prompt | Prompts per harness | `done` or `error` between Enter and `working` |
|---|---|---|
| `done` | 19 | 0 in all four |
| `error` (HTTP 400) | 14 | 0 in all four |

- **`agy` does repeat `done`**, with a new `updated_at`, usually 0.25 to 0.7 seconds after the first. It is
  publishing the title it generated for the conversation. In 42 tries at making the title arrive around the
  next Enter, none fell between Enter and `working`. All 42 followed a `done`; a title arriving after an `error`
  was not tried.
- Pasting turns `agy` and Codex to `idle` (67 of 68), so a repeat after a paste would most likely say `idle`, not
  `done`. This is an inference; no such repeat was caught.
- `working` came 30 to 143 ms after Enter in `agy`. A repeat in that time is not ruled out.

**What a repeat would do.** It matters only after a gap:

- **Live**, nothing. Only a `working` newer than `onod`'s read frees a `submitted` tab, so a repeated `done` or `error`
  is ignored there.
- **After a gap** in which `onod` or the event stream was down, the RFD also accepts a newer `done` or `error` as proof
  that the turn was seen. A repeat would then free the tab before its turn had started, and `onod` could paste a
  second prompt into it.

These runs support that assumption but cannot prove it. The stricter rule is to accept only `working` or
`blocked` after a gap as well. Its price is that a turn which started and finished during the gap leaves the
tab `submitted` until a person sends `clear`. The RFD should pick one knowingly.

## 3. Project context through hooks

Every harness passed the hook's text to the model, at the start and with each prompt, and the text was still in
the request on later turns and after a resume.

| | Reaches the model as | After compaction | After clear | On resume |
|---|---|---|---|---|
| Claude Code | a system message in the conversation | old text gone; `SessionStart` (`compact`) at once | `SessionStart` (`clear`) at once, new id | `SessionStart` (`resume`) at once |
| Codex | a developer message | old text gone; `SessionStart` (`compact`) **with the next prompt** | `SessionStart` (`clear`) with the next prompt, new id | `SessionStart` (`resume`) with the next prompt |
| `agy` | a user message marked as a system message | old text gone; **no hook** | `SessionStart` with the next prompt, new id | **no `SessionStart`** |
| Pi | a user message | summarized turns lose it, kept turns keep it; `session_compact` | `session_start` (`new`), new id | `session_start` (`startup`) |

- `agy` needs `PreInvocation` for resumed conversations, since `SessionStart` does not fire there.
- `agy` runs `/compact` as a turn: `PreInvocation` fires with `lastUserInput` set to `/compact`, and its text is
  summarized away with the rest. A naive hook would record the assignment as injected at that moment.
- Claude Code's compaction also fires `SubagentStop` with no matching `SubagentStart`.

### Finding a compaction in `agy`

| | `initialNumSteps` before, then after |
|---|---|
| `/compact` between turns | 8, then 11 |
| Automatic, inside a turn | 17, then 20 |

The count never fell in any of the 71 `agy` conversations recorded, subagents included, so `initialNumSteps`
cannot mark a compaction. An automatic one runs *after* that call's `PreInvocation`, and the model call that
follows had none of our text.

The transcript at `transcriptPath` gets a step of type `CHECKPOINT` in both cases. A `PreInvocation` hook can
look for a `CHECKPOINT` newer than the last one it saw and add the assignment again. That should limit the loss to
the one model call right after the compaction, instead of the rest of the turn. The marker was measured;
this use of it has not been built.

## 4. Conversation ids from Rex

| | `program_resume_records` | Same as the id in hooks |
|---|---|---|
| Claude Code | always empty | |
| Codex | `codex resume <id> --no-daemon`, from the first prompt on | yes |
| `agy` | always empty | |
| Pi | `pi --session <id>`, from the first prompt on | yes |

- Claude Code was tried by name, through a login shell and with `--session-id`. Neither the Claude Code nor the
  `agy` program contains the name of the variable the protocol needs (`OSC7577_TOKEN`).
- Codex and Pi remove the record on a clear, and report the new id with the next prompt.
- Rex marks Codex's command as untrusted, because no rule covers it. The id is still readable.
- **A Rex server started with `--restore=false` offers this to no one**, so every list is empty there. Test
  servers for `ono-rex` must leave restoring on.

Hooks give the id for all four, so they remain the source. For Claude Code, `onod` can also choose the id with
`--session-id`.

## 5. Exit reasons

| | Claude Code | Codex | `agy` | Pi |
|---|---|---|---|---|
| Quit command, idle | 0 | 0 | 0 | 0 |
| Ctrl+C twice, idle | 0 | **-1, `signal: interrupt`** | 0 | 0 |
| Ctrl+C twice, in a turn | keeps running, `idle` | 0 | keeps running, `idle` | 0 |
| SIGHUP, idle | **129** | **-1, `signal: hangup`** | 0 | 0 |
| SIGHUP, in a turn | **129** | **-1, `signal: hangup`** | `idle`, then 0 | `idle`, then 0 |
| `kill -9` | -1, `signal: killed` | -1, `signal: killed` | -1, `signal: killed` | -1, `signal: killed` |
| `rex block close` | no `child_exited` | no `child_exited` | no `child_exited` | no `child_exited` |

Numbers are the code in `child_exited`. `block_closed` followed in every case where the program ended, and
`rex block close` gave only `block_closed`, idle or in a turn. Bold cells are the ones the RFD's
reason table would call `crashed`, although the harness was told to stop and did not fail by itself.

- **Codex quits on the first Ctrl+C when idle**, with 0 (3 of 3). A second one within a quarter of
  a second hits it while it shuts down and changes the result to `signal: interrupt` (5 of 5, one of them
  without the npm wrapper).
- A closed tab is `normal` for all four, also in a turn. `stranded` has to carry the bad news there.
- **A hangup during a turn in `agy` and Pi looks like a person's Esc followed by a clean quit.** The turn ends
  `interrupted`, and the session ends `normal` and not stranded.
- On most clean exits, Claude Code, Codex and Pi remove their main record with the reason `clear` just before
  `child_exited`. The RFD ignores only removals with the reason `child_exited`. In a turn, a hangup in Claude Code
  therefore gives `turn_ended { unknown }` before `ended`.

The SIGHUP rows sent the signal to the program's process group with the tab still open.

**⌘W in the app: outstanding, not measured.** The checklist item stays open until it is. It needs a person, because these servers had no app attached. Add a test server to the
app, open an agent in it, press ⌘W during a turn, and read `rex -S SERVER events -s SESSION --json`. If only
`block_closed` arrives, it matches `rex block close`.

## Suggested decisions

None of these has been built or modeled.

| Finding | Suggestion |
|---|---|
| Prompt left in Claude Code's composer | After an `idle` that follows a delivery with no output, treat the tab as `dirty`. Or clear the composer before every paste, if a key that does so safely is found. |
| Claude Code's own prompts | Ignore prompt hooks whose text starts with `<task-notification>`, instead of making an attempt `unconfirmed` |
| Codex subagents | Count `SubagentStart` and `SubagentStop` and tell the coordinator that work is still running |
| Codex questions | **Unresolved supervision decision**, see below |
| Exits by signal | **Unresolved**, see below |

**Codex questions should not become `blocked`.** The tool returns at once and the turn goes on to `done`. On the main
record, the end of the turn would replace the block, and `completed` would go out anyway. On a record of our
own, nothing would ever send `unblocked`, so the gate could stay closed for good. If the coordinator
should know, a separate advisory notice ("asked a question", from the `PreToolUse` hook) that touches neither
Rex's records nor the gate fits better. Whether to add one is for the RFD to decide.

**A signal shows how a program ended, not why.** `signal: interrupt`, `signal: hangup` and exit 129 can come from a person,
a closed terminal or another program. Mapping them all to `normal` could hide a failure: in Claude Code a hangup
during a turn first removes the main record, which ends the turn as `unknown`, so `stranded` may already be
false when `ended` arrives. Keeping `crashed` errs on the loud side. A better choice would record the signal
as its own detail and count a turn that ended `unknown` just before the exit as cut off.

## Not covered

Real model services, Linux, Codex with its shared daemon, automatic compaction in Claude Code, Codex and Pi,
Pi's subagent extension, hooks that time out, and ⌘W.
