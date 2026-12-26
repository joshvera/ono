# RFD 0001: ono-sendai architecture

- Status: Draft
- Date: 2026-12-22
- Checklist: [RFD0001-implementation-checklist.md](RFD0001-implementation-checklist.md)
- Models: [`specs/ono-otp.spock`](../../specs/ono-otp.spock), [`specs/placement.spock`](../../specs/placement.spock),
  [`specs/assignment.spock`](../../specs/assignment.spock)

## Summary

Run and supervise coding agents with three pieces that deploy apart:

1. **`ono` / `onod`**, a CLI and LaunchAgent daemon. It opens agents in terminal tabs, reports their
   lifecycle and types prompts into them. It builds with `cargo` alone.
2. **`ono-worker`**, which owns projects, the orchestrator role, supervision and one durable mailbox.
3. **`ono-web` / `ono-ios`**, a transcript reader and approval inbox.

Four rules carry the design:

- A tab is a session. When the tab ends, the session ends, for a stated reason.
- Mail is addressed to a project's orchestrator role, not to a session.
- Which project a session belongs to and where its tab sits are separate facts.
- Prompts wait in one place, and `onod` types one only into an agent that is ready for it.

## Why

An agent in a terminal tab was made for the person in front of it. A program that starts, prompts and supervises several of them
can lose work or misdirect it in ways that nobody notices. This design has to rule these out:

| Problem | How it happens |
|---|---|
| **A signal is consumed before it is delivered.** | It is marked as sent, then the delivery fails or its reader has gone, and the result is ignored |
| **A project loses its orchestrator silently.** | Deleting the session checks for the role, but closing its tab does not |
| **A prompt is pasted into a starting agent.** | A session counts as ready from the moment it is created |
| **A prompt is pasted into an open permission dialog.** | Only "working" counts as busy, and the Enter after the paste answers the dialog |
| **Events vanish while the daemon is down.** | A hook cannot connect, exits and keeps nothing, so a turn that ends during a restart is never reported |
| **A crash looks like a closed tab.** | The exit code is thrown away, and both end the session in the same way |
| **"Completed" is inferred.** | The outcome is guessed from status changes and the last message in a copy of the transcript |
| **Prompts wait in several queues.** | The daemon and the worker each keep one, with limits and recovery rules of their own |

Most of these are the same mistake: state about an agent is guessed, or a message is held by
something that can go away.

## Scope

In: Claude Code, Codex, `agy` and Pi in Rex on macOS; projects, supervision and the MCP tools those
need; reading transcripts and answering approvals from web and phone.

Out: computer use, timers other than the role's ([RFD 0005](RFD0005-role-timer-and-silence.md)), apps and connectors, file uploads, session forking and sharing, raw
terminals over MCP, OpenCode, Windows. Other multiplexers get a seam in `ono-rex`
and no implementation yet (section 2, "Multiplexers").

## 1. Shape

```text
 your machine                                   Cloudflare
┌────────────────────────────────────┐         ┌──────────────────────────────┐
│ Rex tab ── claude │ codex │ agy │ pi│         │ ono-worker                   │
│    ▲            │ status, exit     │         │   ono-mcp   wire only        │
│    │ paste      ▼                  │ events  │      │                       │
│    └───────── onod ─► event log ───┼────────►│   ono-otp   projects, role,  │
│                 ▲                  │         │      │      supervision,     │
│       approvals │                  │◄────────┤      ▼      mailbox          │
│              ono hook              │ prompts │   Durable Object storage     │
│ onod: transcript, read on request ◄┼────────►│   passes a page on, keeps    │
└────────────────────────────────────┘  a page │   none of it                 │
                                               └──────┬───────────────────────┘
                                               ┌──────▼───────────────────────┐
                                               │ ono-web / ono-ios            │
                                               │   reader, approval inbox     │
                                               └──────────────────────────────┘
```

| Package | Job | May depend on |
|---|---|---|
| `crates/ono-rex` | The multiplexer driver: open, close, focus, paste, program status, exit reasons. Knows nothing about agents. | |
| `crates/ono-harnesses` | One small adapter per agent: launch arguments, approval hooks, conversation id, transcript location. Also defines the lifecycle event types. | |
| `crates/onod` | The daemon: event log, delivery, reconcile, connection to `ono-worker`. | both above |
| `crates/ono` | The CLI, including `ono hook`. | both above |
| `packages/ono-otp` | The state machine. Pure: `step(state, input) -> { state, effects }`, no I/O and no clock. | |
| `packages/ono-mcp` | Tool schemas and wire mapping. Holds no state. | `ono-otp` |
| `packages/ono-worker` | Durable Object, authentication, host connections. Runs `ono-otp`'s effects. | both above |

The Rust event types are the source of truth; `ts-rs` generates the TypeScript ones.

**Control and data are separate planes.** Lifecycle events drive supervision. Transcripts are only
for reading: `onod` reads a page when a person or an agent asks for it (`agents_history`), on a connection of its own, unless a person
has turned that off on the machine. If that breaks, supervision must not notice. [The design](../research/2026-12-23-agents-history.md).

It is on by default since v0.1.0, for `ono-web` and for MCP. **So any agent with the account's token can read the transcripts of the agents on every linked machine**, and secrets are taken out by their pattern only.

## 2. `ono` and `onod`: the host

### Lifecycle events

```text
ready                              onod may type into the tab now
working                            a turn started
blocked { on, record }             something in the tab waits for a person
unblocked { record }               it no longer does
continued { turn }                   the agent was ready beside its jobs, and goes on by itself
turn_ended { turn, outcome: completed | errored | interrupted | unknown, subagents, asked }
subagents_ended { turn, outcome: finished | unknown }
gap                                onod lost sight of a tab that may hold an unsent prompt
ended { reason: normal | crashed | host_rebooted, stranded: bool, evidence }
```

Each event carries an id, the session id and a per-session sequence number. `turn` is the id of the `working`
event that opened the turn. If `onod` saw no such event, an ending uses its own event id, which no stop can name. `evidence` is what Rex reported: the exit code, the signal, or none. `stranded` means a turn
was open when the tab ended, or `onod` was not running and cannot rule it out.

**Agents declare their own state.** Claude Code, Codex, `agy` and Pi all report it to the terminal with
the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status) (OSC 7501),
and Rex passes each report on. Hooks are not used for state: they report nothing when a Codex turn
fails or an `agy` turn is interrupted ([measurements](../research/2026-12-22-turn-endings.md)).

A tab can hold several status records: a main one, and others with an id. Codex reports its "Hooks
need review" question at startup under the id `startup/hooks`. Two things are derived from them, apart:

- **The turn follows only the main record.** Another record never starts or ends a turn.
- **The gate decides whether `onod` may type.** It is open only when the main record is `idle`, `done`
  or `error`, or says that only jobs of a finished turn still run ("A turn that rests beside its jobs", below), no record is `blocked`, no approval is waiting, the tab's delivery state is `free`
  ("Writing a prompt", below) and it has no hold ("Text that comes back").
  `ready` is sent each time the gate opens. `blocked { on: kind, record }` is sent each time a record
  becomes blocked, and `unblocked { record }` when it stops being blocked.

**Codex says `done` too early in two cases**, where Claude Code and `agy` stay `working` or report `blocked`
([measurements](../research/2026-12-22-phase0-harness-probes.md)). Hooks fill the gap, without changing the
turn or the gate:

- **Its subagents still run.** `onod` counts `SubagentStart` and `SubagentStop` by `agent_id`, for the turn that was open
  when the subagent started. `turn_ended` carries the number of that turn's subagents still running, and `onod` stores with it
  that a notice is owed. When the last one stops, `subagents_ended { turn, finished }` settles it, even if a
  later turn is running by then.
  - **What `onod` did not see is `unknown`, never `finished`.** After a restart or a gap in the event stream it settles
    every owed notice as `unknown`, and a turn that was open then ends with `subagents: unknown` and no notice. When a
    tab ends, owed notices are settled as `unknown` before `ended`, also on a normal close.
  - A subagent that starts after its turn ended is not counted. So `finished` speaks only for those `onod` counted.
- **It asked a question.** `request_user_input_async` returns at once and the turn ends. Its `PreToolUse` hook sets
  `asked` on the `turn_ended` of the turn it ran in. That says the tool was called, not that the question is still open. The gate
  opens as usual, so other waiting mail may reach the agent before an answer does.

So a turn that finishes while another record is blocked sends `turn_ended { completed }` at once, and
`ready` follows when the block clears. With no main record yet, the session is still starting.

A turn is open from `working` on the main record until it next reports `idle`, `done` or `error`:

| Main record reports | A turn is open | No turn is open |
|---|---|---|
| `working` | nothing new, or `working` if this turn has not had one | `working` |
| `blocked` | nothing new for the turn | nothing new, for example a folder-trust question |
| `done` | `turn_ended { completed }` | nothing |
| `error` | `turn_ended { errored }` | nothing |
| `idle` | `turn_ended { interrupted }` | nothing |
| removed, not by an exit | `turn_ended { unknown }` | nothing |

A removed main record closes the gate until the main record returns. A removal with the reason
`child_exited` is ignored, since the exit follows. Claude Code, Codex and Pi also remove it with the reason
`clear` just before most clean exits. In a turn, that gives `turn_ended { unknown }` before `ended`.

- `onod` is the only writer of the event log and assigns the ids and sequence numbers. It sends from
  the log and removes an entry when `ono-worker` acknowledges it. The log holds events only. Prompts
  never wait on the host.
- Rex sends a tab's reports and its exit on one stream, in order, so a last `done` is logged before
  `ended`.

**When `onod` starts, it asks Rex.** Next to the log, `onod` keeps a **last state** for each session:
its records with their times, whether a turn is open or possibly open, and the gate. It is written with
every report and removal, in the same transaction as any event, and stays after the event is
acknowledged.

On start, and after a dropped event stream, `onod` subscribes and holds the events, reads every tab's
current records, and applies them. Then it applies the held events that are newer than what it read and
drops the rest, so a `working` and `done` queued before the read cannot replay after it. It recomputes
the gate from all records, which clears a block removed while it was down, and compares each main
record with the stored one:

| Main record now | `onod` records |
|---|---|
| Same time as stored | nothing for the turn. If the agent rests beside its jobs, the gate opens |
| Newer, `working` or `blocked` | `working` if it is working, or rests beside its jobs; the turn is **possibly open**. It may be the turn from before or another, so it gets a new id and the old one is retired. If it is blocked, nobody has been told that id yet, so the turn's first `working` afterwards is logged with it. Until then no stop can name the turn, and Esc would answer the question anyway. |
| Newer, `done` or `error` | `turn_ended { completed }` or `turn_ended { errored }` |
| Newer, `idle` | `turn_ended { unknown }`. In Claude Code this also sets a hold, even if no `working` was seen ("Text that comes back"). |
| Missing from a live tab | `turn_ended { unknown }`; the gate stays closed until it returns |
| Tab missing | `closing` at first, then `ended`, stranded ("A closed tab can come back") |

A possibly open turn that later ends in `idle` gives `unknown`, not `interrupted`, because it may have
been only a startup question.

Each `unknown` may stand for a turn that never happened: a repeated report also looks newer, and so
does the first `idle` after a startup question answered while `onod` was down. An extra signal is
better than a missing one. For the same reason a missing tab always counts as stranded, so an idle
worker also signals `failed` when the machine reboots.

If the tab's delivery state is `typing`, `unconfirmed` or `dirty`, `onod` logs a `gap` first, whatever the table says. A turn may have come and
gone unseen, and a `resend` must not pass over it ("Writing a prompt"). `ono-web` shows it, and it signals nothing to the orchestrator.

So after a restart, every live session's latest turn is signaled, if only as `unknown`. No session
looks ready when its records say otherwise, and none stays blocked or working once its records say it
rests. The limits: a turn that ends while `onod` is down, followed by another that starts, is never
reported, and a tab whose main record is missing stays closed until it returns.

**Hooks have five jobs left:** answering approvals (section 5), adding the project context (below),
confirming that a prompt was taken ("Writing a prompt"), telling `onod` the harness's conversation id, which
every hook carries and Rex has only for Codex and Pi, and the two Codex cases above. `ono hook` keeps nothing. If `onod` is down it exits, and the agent asks in its own
tab.

**Status can be faked.** Rex names the tab's foreground program as the source, not the program that
wrote the report, so anything able to write to the tab's terminal can misreport a turn. `ended` comes
only from Rex. Section 6 states this boundary.

### A turn that rests beside its jobs

Claude Code keeps its main record at `working` while jobs that its turns started still run: shells such as a server or `gh run watch`, monitors, and MCP calls that it has moved to the background. It sits at an empty prompt meanwhile, and takes one at once. The record then
says how many there are, and `onod` reads it as **resting**. While a subagent, a workflow or a teammate works, the record does not say that, because Claude Code goes on by itself when it ends. So then nothing is typed.

| The record says | `onod` takes it for a rest |
|---|---|
| "2 shells still running", "1 monitor still running", "1 shell, 2 monitors still running", "1 MCP task still running" | yes |
| "3 background tasks still running", for MCP tasks together with shells or monitors | only while Rex has a record for at least that many tasks, and each one at work is of a known kind. The ID tells the kind: `b` and eight more characters for a shell or a monitor, `k` and eight for an MCP task |
| anything else, or nothing | no |

The second row does not name the kinds, and other versions of Claude Code could count something there that it waits for. So `onod` looks at the records of the tasks. If one is unknown or missing, `onod` types nothing, as during a turn. The turn is over all the same, so a person's prompt ends it, and a stop waits for the hook as below. A record of an unknown kind that comes later shuts the gate, and it opens when that is gone. Nothing is sent when it shuts, so `ono-worker` shows the agent as `idle` meanwhile, and a prompt gets `Busy`.
The words and IDs were measured with Claude Code 2.1.358, [for shells](../research/2026-12-25-claude-beside-its-shells.md) and [for the rest](../research/2026-12-25-claude-beside-other-jobs.md). Below, "job" means one of these three kinds.

The turn stays open, since a job that ends is no end of the work that waits for it ([RFD 0002](RFD0002-supervision-and-model-selection.md)). But the gate opens:

| While the turn rests | `onod` sends |
|---|---|
| it has just come to rest | `ready` |
| a prompt comes from outside | `turn_ended { completed }`, and `working` for the prompt's own turn |
| a job ends or a monitor has news, and the agent goes on by itself | `continued { turn }`. The gate is shut until it rests again |
| `idle`, from a `/clear` | `turn_ended { completed }` and `ready`. Nothing goes back to the composer, so there is no hold |

**A hook can come before the `working` of its prompt**, also of one that Claude Code gives itself. So each prompt hook puts the rest that `onod` knows in doubt, and only a newer report counts. `onod` first reads the tab and handles every report up
to that. If Rex does not answer, any rest is in doubt. After five seconds the turn would have shown, so `onod` reads the tab again and takes what it says. A lost event stream settles no doubt.
If the agent goes on meanwhile, the five seconds start anew, also if only that second read tells of it: the hook that says why can still be on its way.

**Another hook can refuse the prompt.** Claude Code then waits for no other one. Its record says `working` and at once `done`, although the jobs run on, and both can come before `onod`'s hook, or between two looks at the tab. So `onod` looks once for each hook. If the agent has
worked since the Enter, no hook has said why, and that is over when the prompt's own hook comes, it was the turn of this prompt. The tab is free again and the prompt has no link. Claude Code puts the text back into the composer, so nothing is typed until that is empty.

**Claude Code keeps a prompt that comes during a turn**, and its hook has the `prompt_id` of the one that runs. Such a prompt ends no turn and is linked to none.

The limits:

- Claude Code counts monitors and MCP tasks of earlier turns too, but not shells. So beside a monitor that stays, each later turn rests as well, and ends only with the next prompt or with the monitor.
- A task of an unknown kind that is counted but has no record keeps the gate shut, unless a shell of an earlier turn still runs: that has a record, and is not counted. One that is neither counted nor has a record would not be noticed either. None was seen.
- If the main agent sends an idle teammate a message and rests beside a job, the record can say so for a moment before the teammate's work shows (about 280 ms in one run, about a second in another). A prompt can be typed in that time. The teammate has no record yet, so a look at those would not help.
- If a job ends between `onod`'s look and its Enter, Claude Code keeps the prompt and runs it after the turn that it has started by itself. The prompt counts as delivered and has no link. If its hook also comes before that of the job's end, it is linked to that turn.
- It is also linked to that turn if `onod` does not know the `prompt_id` of what runs: its hook was lost, `onod` has started again since, or Claude Code gives none. Then a cancel of that prompt stops the turn.
- If the agent goes on and no hook has said why, a prompt within the next five seconds counts as the one that set it going, and ends the turn. After that it does not.
- An `interrupt` that is sent at rest and finds the agent at work again asks for a stop of that turn, unless the message has gone to another session with the role. If `onod` cannot press Esc yet, because it has not heard both the hook of the job's end and its `working`, the message waits like a `followUp`.
- If Rex did not answer at a hook, the prompt can be counted to the turn before. So is one whose hook comes more than five seconds after its `working`, or after `onod` has started again in between. A stop of that turn then stops the prompt.
- A prompt that is refused counts as delivered, and its text stays in the composer until a person clears it. What waits behind it is reported as stuck. If Rex never says `working` for it, or does not answer at the hook, the tab stays `submitted`, and that is reported too. A refusal in a tab without jobs gives a hold, as before.
- An `onod` from before this took such a rest for work. The first read by a newer one opens the gate, although the report is still the same.
- An `ono-worker` from before `continued` gets an `unblocked` for a record that nobody knows in its place, as for `failure_explained` ([RFD 0008](RFD0008-failure-causes.md)). It then shows an agent that goes on by itself as `idle` until its next event, and does not notice if it hangs. Nothing is typed into it, since `onod` decides that. Deploying `ono-worker` first avoids this.

**A stop waits for the hook.** An agent that works again after a rest can do so for a person's prompt, and then Esc would stop that. So `onod` presses nothing until a hook has said why it goes on, or five seconds have passed since it did, and answers `unavailable`. It does the same for five seconds after a hook that came while Rex did not answer.

A stop at rest answers `unavailable` too, since Esc would do nothing, unless that turn got an Esc before. `ono-worker` says so itself, without asking `onod`, or `host_offline` if the machine is. `ono restart` still leaves the tab alone, because closing it would end the jobs.

### Why a tab ended

A probe against Rex on 2026-12-22, with throwaway tabs, gave:

| What happened | Rex event | `rex wait --json` |
|---|---|---|
| exit 0 | `child_exited {exit_code: 0}`, then `block_closed` | `{"exit_code":0}` |
| exit 7 | `child_exited {exit_code: 7}`, then `block_closed` | `{"exit_code":7,…}` |
| `kill -9` | `child_exited {exit_code: -1, error: "signal: killed"}`, then `block_closed` | `{"exit_code":-1,…}` |
| `rex block close` | `block_closed` only | `{"block_id":…}`, status 1 |

`rex wait`'s status alone cannot tell a closed tab from `exit 1`, so `onod` reads the events:

| Evidence | Reason |
|---|---|
| `child_exited` with 0, or a tab that was closed with no `child_exited` ("A closed tab can come back") | `normal` |
| `child_exited` with 129, `signal: hangup` or `signal: interrupt` | `normal` |
| `child_exited` with anything else | `crashed` |
| Tab missing when `onod` starts, and the machine has a different boot id (`kern.bootsessionuuid`) | `host_rebooted` |
| Tab missing when `onod` starts, same boot id | `crashed`, with the detail `exit not observed` |

The last row can report a crash for a tab the person closed while `onod` was down. That is the safe
direction: a supervisor looks at something fine instead of waiting on something dead.

A hangup and Ctrl+C are how people close these programs, so they count as `normal`. That is a classification. Another
process can send the same signals or exit with 129, so `evidence` keeps what was seen and no text claims that a
person did it. `stranded` still says whether a turn was cut off, so a hangup during one signals `failed`. In `agy` and Pi it
looks like Esc followed by a clean exit: `turn_ended { interrupted }`, then `normal` and not stranded. In Claude Code the
turn ends `unknown` first. Both turn endings signal `failed`, so the orchestrator hears of it either way.

⌘W in the app ends in `block_closed` with no `child_exited`, like `rex block close`, but only after about a minute.

### A closed tab can come back

When a person closes a tab in the app, Rex keeps its programs running, hidden, for about a minute, so that Undo can bring the tab
back ([measurements](../research/2026-12-22-closing-a-tab-in-rex.md)). In that time the tab is in no list and reading it fails with `not found`. Rex
sends none of its status reports, not even afterwards. If the program exits, its exit code is lost
and Undo no longer works. After an Undo it is the same tab, with the same id.

A tab can also move to another session. Its program and its block id stay the same, but Rex sends `block_closed` in the old session before it sends
`block_created` in the new one ([measurements](../research/2026-12-22-moving-a-tab-in-rex.md)). So **the block id names the tab**. The Rex session it is in is only where
to find it, and `onod` stores the new one when it changes. The tab's own session, project and mail stay as they are.

So a tab that has left Rex's lists is **`closing`**, not ended:

- **The event is the signal, not the list.** A person can close a tab and undo it before `onod` looks, and then the list shows
  nothing unusual. So any of these is a gap for the tabs it is about, even if the tab is there again: `window_closed`,
  `window_created`, `session_destroyed`, `session_created`, `block_closed`, and `block_owner_changed` with the reason `take`, the only event that names
  a pane that came back into a split. `session_view_changed` comes with every change of focus, so on that one `onod` only checks
  whether a tab is missing.
- **On such a gap the tab is `closing` until `onod` has read it**, looking for its block id in every Rex session, and is then compared with the last state, as on a start. If Rex does
  not answer, `onod` asks again every five seconds. No answer says nothing about the tab; `not found` does.
  - If the read finds the tab, it is open again, wherever it is now. A record with the same time as before changes nothing, and an open turn keeps its id. A
    newer one follows the table above. `onod` then sends `ready` if the gate is open, even if nothing changed, because a `Busy { closing }` may have
    been answered meanwhile.
  - If it finds no tab, `onod` applies the events it held back and goes on waiting.
- **Nothing new is typed into it.** A new attempt gets `Busy { closing }`. A retry gets the answer it would get
  anyway: `Delivered` if its attempt was taken, `Busy { unconfirmed }` if it was given up on. An attempt between its paste and its
  confirmation becomes `unconfirmed`, since nothing more can be typed there.
- **`block_closed` ends it if nothing follows for ten seconds**, with the reason `normal`. A tab whose last event is `block_closed` is either gone or on its way to another
  session. It is not hidden for Undo: Rex does not move a hidden tab, and one that is hidden after a move
  has arrived first, so `block_created` came later.
  - `onod` reads once a second, on the connection its events come on, and handles every event up to the `seq` of each answer. A read that is not answered before the next is
    due starts the ten seconds again. When they are over, `onod` sends one more read. If the tab is in no session and no other event about it has come up to that answer,
    it is `ended`.
  - A `block_created` ends the wait, and the tab is read in its new place. A `child_exited` ends the session at once, with its own reason.
  - **One list proves nothing.** While a tab moves, it is in no session's list, and `block_closed` is the last event about it.
  - **Neither does an ended process.** Rex keeps the tab of a program that failed at once, and such a tab can be moved too. And its `child_exited` may still be on its way, so
    `onod` would report a crash as `normal`.
  - This assumes that a moving tab arrives within ten seconds in which Rex keeps answering. Rex does not promise it. Under load a move took at most 0.09 seconds. If all of
    Rex stalls, the reads go unanswered and the wait starts again.
- **What it leaves behind:** the session is stranded if the last report Rex sent left a turn open. That turn may have
  finished unseen, but nobody can read the tab any more to find out. It is also stranded if the tab has not been
  read since a start or a reconnect, since a turn may have started in between.
- **After a start or a reconnect, `block_closed` may have been missed**, so a missing tab gets a wait of two minutes, in which it is in no session. When it is over,
  the tab is `ended` as the tables say. With a different boot id there is nothing to wait for. Without a gap there is no such
  wait until `block_closed` has come.
  - The wait covers one unbroken absence, seen over an unbroken event stream. If the tab returns or arrives in another session, `onod` restarts or the
    stream breaks, it starts again from zero. An old deadline is never stored, because the tab may have come back and been closed again unseen.
  - It counts on a clock that stops while the machine sleeps.
  - At its end, a fresh read must say that the tab is missing, and `onod` must have handled every event up to that read, since a `child_exited` among them gives the better reason. Rex numbers the
    events of a connection with a `seq` that has no gaps, and the answers to `session.attach` (one session's view) and `session.attach_all` (the list
    of sessions, for when the whole session is gone) carry the `seq` they include. So `onod` makes the read on the connection its events come on, and
    decides once it has handled every event up to that `seq`.
  - **Silence proves nothing.** A stalled stream can hide an Undo and a second close while reads still answer. If `onod` cannot catch up, the tab stays
    `closing`.

The price is time. An orchestrator hears of a closed worker about a minute late, or ten seconds late if the tab was closed without Undo, and a closed orchestrator keeps its role as long. Its
mail waits in the mailbox meanwhile. If `onod` never keeps its connection to Rex for two minutes, or never catches up with it, a tab that closed during a gap stays
`closing`, and `ono-web` shows it. A person can still promote another orchestrator.

Two minutes is a margin over Rex's "about a minute", not a measured limit. If it is too short, a tab can come back after
`ended`. It is then not taken back, since `ended` is final. `onod` logs it, and `ono-web` shows an open tab without a session.

### Writing a prompt

`onod` answers a delivery with what it knows right now and never holds a prompt for later:

- `Delivered`: the agent took this attempt, now or earlier. A retry of a taken attempt gets this
  whatever the tab is doing.
- `Busy { state }`: the gate was closed, or this attempt is still in progress. Nothing new was typed.
- `Busy { composer }`: the composer was not clearly empty. Nothing was typed ("`onod` looks before every paste").
- `Busy { unconfirmed }`: this attempt was abandoned without confirmation. Nothing more is typed into
  the tab until it is free again ("A held tab frees itself").
- An error if the session has ended. The `ended` event is already on its way.

A delivery is `{ message, session, attempt, text, seen? }`. `seen` is there if a person has decided to send the message again ("A `resend` counts only for the turns that the person was shown"). `ono-worker` repeats the same `attempt` while it
has no final answer for it, for example after a lost reply. A `turn` is repeated only once `onod` has answered the last copy, or on a new connection. Otherwise `onod` could refuse the first copy and type the second, after the caller was told `busy`
([`specs/one-copy.spock`](../../specs/one-copy.spock)). Until that answer the tab gets no other prompt either. `taken` is final. `unconfirmed` ends the attempt, which is never typed
again, but a late prompt can still turn it into `taken`. Any
later delivery of the message, after `resend` or `release`, gets a new attempt, even to the same
session. Right before the paste, `onod` puts
a marker for the attempt in front of the text, and the session's assignment as it
knows it then (see "Project context"). A second marker with the same tag goes behind the text: `[ono 7f3a9c12b4e0]` and `[/ono 7f3a9c12b4e0]`, each on
a line of its own. The receipt records that assignment's revision.

The tag is the first 12 hex digits of the SHA-256 of the JSON `["message","attempt"]`. The model reads both markers
with every prompt, so they are short. `onod` never needs the ids back from a tag: it compares the tag with those of the attempts it has on record.
Before 2026-12-24 the markers held that JSON itself. `onod` still accepts them, in a hook and in a transcript, but both markers of a pair must have the same form.

**Each tab has one delivery state**, kept in `onod`'s last state, so a single attempt owns the tab
from the paste until its turn has been seen:

| State | Means | Leaves for |
|---|---|---|
| `free` | No delivery in progress; the composer holds nothing of ours | `typing(a)` when a delivery passes the gate |
| `typing(a)` | Paste and Enter in one write, then up to one more Enter. That one waits while the agent works or asks. | `submitted(a)` when the agent takes it; `unconfirmed(a)` as listed under "When `onod` gives up" |
| `submitted(a)` | Taken; its turn has not been seen yet | `free` when its turn has been seen, or on a person's `clear` |
| `unconfirmed(a)` | Abandoned. The text may be in the composer, sent or lost, or never pasted. | `free` when it frees itself, or on `settle read` if the composer is empty; otherwise `dirty(a)` on any `settle` for `a`; as from `typing(a)` if its prompt comes late |
| `dirty(a)` | The same, and the message is settled | `free` when it frees itself, or on a person's `clear`, once `onod` has emptied the composer; as from `typing(a)` if its prompt comes late |

A tab that is `unconfirmed` or `dirty` is called **held** below.

Beside this state, a Claude Code tab can have a **hold** of its own: an interrupted prompt may be back in the composer. It is
set whatever the delivery state is, and closes the gate too ("Text that comes back"). Nothing below about held tabs lifts it.

- **Only `free` lets a delivery start**, so a retry can never race its own Enter.
- **Taken** means the agent's prompt hook reported a prompt with both of this attempt's markers, in order:
  `UserPromptSubmit` in Claude Code and Codex, `before_agent_start` in Pi, and `PreInvocation` with
  `invocationNum` 0 in `agy`, whose `lastUserInput` is the prompt. It also cancels any
  Enter still to come.
  - **They count anywhere in the prompt**, since a letter that a person typed between the look and the paste can come before them.
  - **Every attempt found counts**, should two texts be sent as one prompt after all.
  - **An opening marker alone is a quote** and confirms nothing, for example when a person asks why that message is stuck. Nor does a marker of an attempt that `onod` did not type in this tab.
  - The text between them is not compared. All four agents change tabs, line endings or control characters
    in it, but both markers arrived in 124 of 124 prompts ([measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#what-a-hook-shows-of-the-paste)).
  - A prompt in which no attempt is found means a person sent something else, and makes an attempt in `typing` `unconfirmed`.
- **A late prompt still counts.** If `onod` finds an attempt that it gave up on, that attempt is `taken`, also after a restart, and its tab goes on as if the prompt had come in time.
  `onod` reports `taken { message, session, attempt }` until `ono-worker` acknowledges it. "A late prompt and a new attempt" below has the rest.
- **Claude Code also prompts itself**, for example when a background subagent finishes. A prompt that starts with
  `<task-notification>` is nobody's: it confirms nothing, abandons nothing and frees nothing.
- **`ono hook` passes the prompt on before it waits for anything**, because Esc kills a hook that is running.
- **The turn has been seen** once the main record reports `working` after the prompt was taken. Hooks and
  Rex's events travel separately, so a report that arrives after the hook can still be about an earlier
  turn. So when the hook confirms the attempt, `onod` reads the tab's record from Rex, **before it answers
  the hook**. All four agents wait for the answer, so the turn cannot finish first and even a very short one
  is seen. The exception is a prompt that another hook of Claude Code's refuses: it does not wait for `onod`'s then ("A turn that rests beside its jobs"). The read has half a second; then the hook gets its answer anyway. Pi reports `working` only after its hook,
  so there the read says that it rests, and the next `working` frees the tab.
  - If it says `working`, the turn has started and the tab is `free`.
  - Otherwise the tab is `submitted` until a `working` with a newer `updated_at` than that read. Older
    reports still on their way go to the event log as usual, but do not count here.
  - If Rex does not answer, the tab stays `submitted` and `onod` asks again. The first answer takes the
    place of that read. Until then no report counts, and an earlier time such as the paste is never used
    instead, because an old `working` could be newer than it. A person's `clear` still works.
- **After a gap** in which `onod` or the event stream was down, a `working`, `blocked`, `done` or `error`
  newer than that read proves the turn too. A newer `idle` does not, since typing alone or an interrupted
  turn can cause it. This assumes that no agent repeats an old `done` or `error` between taking a
  prompt and starting on it. None did in 132 tries, 76 after `done` and 56 after `error`. That is evidence, not proof. Accepting
  only `working` or `blocked` would be stricter, but then every turn that ends while `onod` restarts leaves a tab that a person
  has to clear. `agy` does repeat `done`, up to 0.7 seconds after the first,
  but never in that gap.
- **A `submitted` tab that shows no turn for a minute** is shown in `ono-web` as stuck. A person looks
  at it and sends `clear`. The message was taken, so it stays delivered and is not typed again.
- **Before the paste and before the second Enter, `onod` reads the tab's records from Rex**, not its own last
  state, and types only if the gate is open apart from this attempt. If Rex does not answer or the event
  stream is down, it does not type. Otherwise the text or the Enter could answer a dialog.
  - **No answer is not a no.** Before the second Enter, a read without an answer, or events that have not caught up with it, only mean that `onod` cannot tell yet. It checks again, for up to ten seconds, and presses
    nothing until a check is good. Reads of two seconds have been seen on a busy machine, and a late one also delays the next. Before the paste nothing is lost, so there one failed check is `Busy`.
  - **A close does not hold up these reads.** Rex answers a close only when the program has ended, or after about a second, and a connection has one call at a time. So `onod` closes tabs over a connection of its own.
    A tab whose close has begun gets no prompt, because the close could reach Rex between the read and the paste ([`specs/slow-close.spock`](../../specs/slow-close.spock)). A text that was pasted just before can still be lost, and its attempt ends as unconfirmed.
    Nor does the tab say `ready`, unless the close fails. `onod.log` has a line with the reason for each refused delivery.
  - **An agent that works or asks is waited for**, without a deadline, because the text stays in the composer meanwhile. This happens when an agent starts a turn by itself. The ten seconds start again when it rests.
    `ono-web` shows a tab that has waited for a minute.
  - **The second Enter needs our text on the screen.** Left of the cursor, the row must end with at least eight characters that end our closing marker, or with the agent's sign for a paste of that size, such as `[Pasted text #1 +41 lines]`.
    That held for 60 of 60 unsent deliveries of 1 to 450 lines, and for none after a person had typed behind them ([measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#what-an-unsent-delivery-looks-like)). If the composer is empty, the first Enter worked and
    only the hook is late, so `onod` presses nothing and waits. If it shows anything else, a person has changed the text, and `onod` gives up. A change in another row goes unseen.
  - **It first handles every event up to that read**, then decides again from the new state, holds included. `typing`
    and the receipt `typed` are written in one transaction before the read, and are provisional until the paste. A hold set in that time cancels both in the same
    transaction and stays; so does any other failed check before the paste, the look at the composer included. Then the tab is `free`, the attempt has no receipt, the answer is `Busy`, and the same attempt can be typed later. The stream has caught up when, for
    each record in the read, it has delivered a report with the same time or a newer one, and `onod` knows of no record that the read lacks. A removal has no
    time of its own, so a record missing from the read means that its removal is still on the way. A record that `onod` read and applied after a gap
    counts as delivered, since Rex never sends the reports of a hidden tab later. If that takes longer than half a second, the check has failed.
    Otherwise a turn that started and was interrupted a moment ago looks like a tab at rest.
  - What changes between the last read and the write can still be hit: a dialog or menu that opens, a letter that a person types, or a turn they
    start. That gap is one call to Rex, with no disk write and nothing else in it.
- **`onod` looks before every paste.** An agent reports that it rests while a person's draft is in its composer, while a menu such as `/model` is open, and in the `!` mode, where a prompt runs as a shell command. So the last thing before the paste
  is one `format` call with `format: "vt"`, `extra_style` and `extra_cursor`, which gives the screen, its styles and the cursor.
  - **Only a composer that is clearly empty lets a paste through:** the row with the cursor holds the agent's own sign and nothing else, or that sign and the agent's own hint with the cursor at its start: dim text, in Claude Code's light themes [gray text](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#the-suggestion-of-claude-code), or in `agy` its mode in [a colour of its own](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#the-hint-of-agy) ([the rows](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#seeing-that-it-is-empty)). Freeing a tab and `clear` use the same reading.
  - **The whole composer counts, not just that row**, since a draft of several lines can have the cursor on an empty first one. In Claude Code, `agy` and Pi, the composer is everything between its two rules, and has to be exactly one row. Codex draws no rules, but shows its dim placeholder only while the
    whole composer is empty. So there a bare `›` is never empty, and the row below must be blank. With this, none of 96 such drafts passed, except those of nothing but spaces, which do no harm.
  - **Anything else is `Busy { composer }`**, also a row that `onod` does not recognize. The tab goes back to `free` and the receipt `typed` is taken back, since nothing was typed, and the message stays in the mailbox under the usual rules.
  - **`onod` then looks again every two seconds**, because no event says that a composer has become empty. Once it is, and the gate is open, it sends `ready`. It remembers only that it refused, not the prompt, and keeps that with the tab's last state, so it goes on after a restart. A turn that starts ends the refusal too, and its end brings the usual `ready`.
  - **A refusal is not silent.** `onod` tells `ono-worker` when one starts and ends, and lists them after a reconnect, as it does for holds. After a minute, and only while mail waits for that tab, `ono-web` shows it as a state of its own: the message waits because
    the composer of that agent is not empty, or `onod` cannot read it. If an update changes how an agent draws its composer, every delivery to it stops and shows up this way.
  - There is no way around it from `ono-web`. The person sends or deletes their draft or closes the menu. For a changed agent, `onod` needs an update.
- **The paste and the first Enter are one `input` call.** So no turn, restart or failed check can come between them and leave the text unsent, and a person's typing cannot split it. All four agents took 96 of 96 such prompts, with 1 to 1500 lines
  ([measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#how-long-pasted-text-can-wait)).
- **Two Enters at most.** The second comes five seconds after the first, and only if the text is still there. It is for an Enter that the agent swallowed. Codex did that when the Enter came as a call of its own within 120 ms of the paste, and never in one call.
- **That Rex's paste or key call returned proves nothing.** The call can return after the hook, or after the
  whole turn, and it can fail although the key arrived. So its result never changes the delivery state. Only
  hooks, reads, status reports, deadlines and a person do.
- **When `onod` gives up**, the attempt is `unconfirmed` and its Enter work is cancelled. That is so:
  - five seconds after the second Enter;
  - five seconds after the check that found the composer empty, when the second Enter was due. Codex once took 4.8 seconds to show a prompt sent right after a `clear`, and in that time its composer was empty;
  - when no check before the second Enter was good for ten seconds;
  - when a person has changed the text, or a person's own prompt was sent;
  - when the tab gets a hold or is closing;
  - when `onod` restarts or its event stream breaks.
- **`ono-worker` need not know these times.** It asks again every 11 seconds and gets `Busy { typing }`, which only makes it ask once more. Without a turn in between, `typing` lasts
  20 seconds at most (5 + 10 + 5). `onod` reports the end by itself, so the repeated question is only for a lost report.
- When the tab ends, its delivery state goes with it.

Receipts are on disk, keyed by message, session and attempt: `typed` before the paste, `taken` when the
agent took it, `abandoned` when `onod` gave up. One that was typed also has `last_turn`: the sequence number of the last `working`, `turn_ended` or `gap`
that `onod` logged for the session while the tab was `typing`, `unconfirmed` or `dirty` with this attempt. It is written in the same transaction as that event, and stays as it is once the tab is free.

**An unconfirmed delivery is never resolved by guessing.**

- On every connection `onod` reports each `unconfirmed` attempt as `unresolved { message, session,
  attempt }` until `ono-worker` acknowledges it. Attempts still in `typing` are not reported; a retry
  of one gets `Busy`.
- **A wake is released the first time**, and its signals are told once more in a new message. Reading a signal twice costs a line, and
  acting on a prompt twice costs the work. Only if that wake is unconfirmed too does a person decide, as below
  ([RFD 0004](RFD0004-wake-batching.md)).
- `ono-worker` keeps unresolved deliveries apart from the mailbox, and the message goes to no one else
  while one is open.
- `ono-web` lists them and asks about the message. Only if the tab is still held after that, or its turn was never seen, does it also ask about the tab. The person's answer sends
  `clear { session, attempt, state }`. For an attempt it can only set the delivery state to `free`, and only if that is still the named `submitted` or `dirty` with the same attempt, so a
  delayed copy cannot free a later one. A hold stays unless the `clear` also names it ("Text that comes back").
- The answer for the message is `settle { message, session, attempt, read | resend | release }`:
  - `read` says that the agent has the message. It settles the message and frees the tab.
  - `resend` delivers it again to the same session, as a new attempt, once the tab is free.
  - `release` returns it to the mailbox for whoever is its target now. `ono-worker` sends it by itself
    when the session ends or stops being that target, for example after a handover.
- **A held tab frees itself**, so that nobody has to answer for the message and then clear the tab as well. `onod` frees it without a `clear` in two cases:
  - **A turn has run in it.** `onod` saw it work while it was held, or when it gave up, and has now seen the turn end with `done` and handled every event. It does not matter who started the turn. One that ends with `error` or `idle` frees nothing, and the next one can.
  - **A person answered `read`.** That needs no turn. If the tab cannot be freed at that moment, it becomes `dirty`, `onod` remembers the answer, and frees it as soon as it can.
  - **Both are on disk**, with the tab's last state: that a turn has ended in the held tab, and that `read` was given for this attempt. So a restart in between needs no second turn and no second answer.
- **Both times `onod` looks first.** It reads the tab and the composer, and once more a second later. Both times it first handles every event up to the read, also for a `read`, and then the agent must rest and the composer must be empty, as after a `clear`.
  - If the composer is not empty, or a read fails, `onod` looks again every two seconds, since no event says that a composer has become empty. It stops while the agent works or asks, and starts again when it rests, also after a restart.
  - A finished turn does not prove an empty composer. Text that waits there outlasts a turn that the agent starts by itself ([measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#how-long-pasted-text-can-wait)).
  - The second look is for a prompt that was taken but does not show yet. In 80 tries that took 0.25 seconds at most.
  - `onod` only looks. It deletes nothing without a `clear`, since the text can be a person's draft. Until that is gone, the tab stays held, and `ono-web` says why and offers the `clear`.
  - An answer for one attempt does nothing to a tab that another one has by then.
- **Freeing the tab says nothing about the message.** `onod` does not know if that turn took it. After a turn, the message stays `unresolved` and `ono-web` goes on asking about it, while the tab takes other mail. Only its prompt or a person settles it.
- **A `resend` counts only for the turns that the person was shown.** Between the click and the paste, a turn can end that had taken the first attempt, with its prompt hook late or lost. The tab then frees itself, and
  the message would be typed twice without anyone having decided that. So:
  - **The page sends `seen` with the answer:** the sequence number of the last event of that session that it showed when the person clicked, not the newest that `ono-worker` has. `ono-worker` stores it with the message and puts it on every delivery of the new attempt to that session. The numbers
    go on across turns, gaps and restarts, so one number is enough.
  - **`onod` compares when the new attempt arrives.** If the receipt of an earlier abandoned attempt at the same message in this session has a `last_turn` above `seen`, it does not type the new one. A gap has a number too, so it counts like a turn.
  - **It needs no `settle` for that.** The receipt and the delivery have all it takes. So the answer is the same if the delivery overtakes the `settle`, or comes after the tab has freed itself, after a `release`, or after a restart.
  - **Without `seen`, nothing was shown.** That is so when `ono-worker` released the message by itself. Then any `last_turn` makes `onod` ask.
  - It reports that attempt as `unresolved`, never typed. `ono-web` asks again and shows that a turn has run in the tab since. The new answer has a newer `seen`, which covers all earlier attempts, and the attempt that was never typed has no `last_turn`. So once the tab is free, a second `resend` is typed at once.
  - A `taken` for the first attempt ends the question at any time, as below.
  - Turns after the tab was freed do not count, because its composer was seen empty: the first attempt can no longer be sent.
  - The same goes for a new attempt after a `release`, if the role comes back to this session. An abandoned receipt therefore stays until the message is settled for good, or the session ends.
- **A late prompt and a new attempt.** The prompt of attempt `a` can come after a person has chosen `resend`, which makes attempt `b`. Nothing is typed twice if `onod` knows better by then:
  - `ono-worker` marks the message delivered on `taken`, whether it is unresolved, waits for its new attempt or has it out. After `release` it stays with the other session, and both may read it, as after any handover.
    If the role comes back before the other one has taken it, it is delivered. After `read` nothing changes.
  - `onod` does not paste `b` if an earlier attempt at the same message in this session is `taken`. It answers `Delivered`.
  - If `b` is pasted already, `onod` presses no more Enters and gives up on it. `ono-worker` settles `b` by itself, since its message is delivered. The text of `b` is still in the composer, so the tab is held until it is gone.
  - If `b` was entered already, the agent has the message twice. That cannot be prevented, only seen: both attempts are `taken`. It takes a person who chose `resend` although `ono-web` showed the turn.
- **There is no `ono clear`** or other local command for a held tab. The worker keeps `mcp`, which agents have, apart from `viewer`, which a person gets by signing in to `ono-web` through Cloudflare Access. Any agent on the host could run a local
  command, and so answer for the person. For an unresolved message there is `ono settle`, which needs an administrator for each decision ([section 6](#6-what-only-a-person-may-do)). With the single write, `unconfirmed` is left for rare cases such as a crash of `onod` in the middle of a delivery, and the tab then frees itself or on one `read`.
- **`clear` is for text that is still there.** `onod` then empties the composer of a `dirty` tab, and frees it only if that worked. A person who only says so can be wrong, and the next prompt then joins the old one.
  1. The agent must rest, with every event up to the read handled.
  2. `onod` sends Ctrl+K 64 times, Ctrl+U 64 times and Backspace in one call. These only delete. In no agent do they stop a turn, quit or send anything, as Ctrl+C and Esc can
     ([measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#one-recipe-for-all)).
  3. It reads the composer until it is empty twice in a row, and otherwise starts again, up to 12 times. A hint that an agent shows in an empty composer, such as Claude Code's suggestions, counts as empty, so the
     reading needs the styles too.
  4. It reads the tab again. If the agent still rests as before, the tab is `free`.
  5. If any step fails, it stays `dirty`, and `ono-web` says so. A person can then empty the composer and send `clear` again.
  - This deletes a person's draft too, so `onod` does it only on a `clear`, and `ono-web` says so beside the button.
- **A clear names the state it was given for.** One for a `dirty` tab does nothing if a late prompt has made the tab `submitted` since, or the next prompt could be pasted before that turn starts.
- **One part of a clear `onod` cannot check.** An agent that has taken a prompt but not
  started on it still reports that it rests, with an empty composer. So `ono-web` asks the person to
  confirm that no turn is about to start. If they are wrong about a `submitted` tab, the next prompt can be pasted into a turn that is just starting. In a `dirty` one, emptying takes longer
  than any of the four took to show a turn (0.7 seconds against 0.25 at most, in 80 tries).
- **A settle moves the message at once, and only `read` can free the tab.** `onod` never types an `unconfirmed` attempt again, so `ono-worker`
  moves the message at once, even if the host is offline or the session has ended. It then sends the
  settle to `onod` until that is acknowledged. If the attempt matches, `onod` moves the tab from `unconfirmed` to `dirty`, or to `free` in the same transaction if the answer is `read` and both looks were good.
  It only acknowledges if the attempt is already settled or the session is gone. So after a
  handover the new orchestrator gets the message at once, while the old tab, if it is still open, takes
  nothing until it is free.
- `onod` reports the gate with each acknowledgement, with `clear` and when a tab frees itself, so `ono-worker` tries the next
  delivery to that tab at once if it is open.

`ono-worker` confirms after storing a `Delivered`, and `onod` then deletes the receipts of that message in this session. Each
leaves `{ message, session, attempt, taken }` behind for seven days. A delayed copy of the same attempt is answered
from it and is not typed again. Nor is a delayed copy of a newer attempt: `onod` looks for an earlier taken attempt by message and session, finds it here too, and
answers `Delivered`. The attempt id alone would not do. `ono-worker` gives up on an attempt that is a day old, by asking a
person as above.

The session is part of the key because the role can change hands while a reply is lost. The new
orchestrator has not seen the message, so it gets its own delivery. Both orchestrators may then have
read it, which is better than neither acting on it.

**An older `ono-worker`** closes the connection on a message, an event or a `Busy` state that it does not know. So `onod` says what is new here only after a `hello` that names `recovery`, and an `onod` can be updated first. Until then:

- `taken`, refusals and failed clears wait. The next `hello` with `recovery` brings the first two as they stand. A failed clear is answered as `cleared`, followed by the hold that is still there, so that a person can ask again.
- `Busy { composer }` is said as `Busy { working }`, which has the same effect there.
- A gap has a number, and the worker refuses all events behind one that is missing. It is sent as an `unblocked` for a record that no program has, which changes nothing. Nobody is shown that gap, also not after the worker is updated. `onod` holds it back, and what follows it in that session, until the
  worker has said something: its `hello`, or anything else, a pong included, which means that there is none. That takes 30 seconds at most, plus the answer.
- Without `seen`, `onod` asks again after every `resend` if a turn has run since the first attempt. `read` and `release` work as before.

### Stopping a turn

`agents_cancel`, and `agents_prompt` with `interrupt`, send `stop { session, turn }`. `turn` is the id of
the `working` event that opened it, so a request that arrives late cannot stop the next turn.

1. **It writes the stop down** as reserved, unless this turn already has one.
2. **It reads the tab from Rex and handles every event up to that read**, as before a paste. Otherwise it could take a new
   turn for the old one.
3. **It presses Esc once**, only if that turn is still open, the main record says `working`, no record is `blocked` and
   it is clear [whose work runs](#a-turn-that-rests-beside-its-jobs). If a check fails, it takes the reservation back
   and presses nothing.
4. **It writes down whether Rex confirmed the key.** If the reply is lost, or `onod` restarts while the stop is reserved,
   the stop is `uncertain`: Esc may or may not have been sent. Neither a confirmed nor an uncertain one is ever repeated
   for the same turn id.

It answers with what it knows, and a repeated request gets the same answer until the turn is over:

| Answer | Means |
|---|---|
| `sent` | Rex confirmed the key. This does not say that the turn stopped. |
| `uncertain` | Esc may have been sent. It is not sent again. |
| `already_over` | That turn has ended |
| `lost` | `onod` lost sight of that turn in a gap, before any Esc for it. It may still run under a new id. Nothing was pressed. |
| `blocked` | The agent is asking something. Esc would answer it, so a person has to. Nothing was pressed. |
| `unavailable` | Rex did not answer, its events did not catch up, the agent rests, or it is not clear yet whose work runs. Nothing was pressed, and a later request may try again. |

**Only the turn's own ending shows that it stopped.** `turn_ended` may just as well say `completed`, if the turn was
faster. If it is still open ten seconds later, `ono-web` shows that the stop did not work, and nothing is
pressed again.

**After a gap, one turn can have two ids**, since `onod` cannot tell a repeated `working` from a new turn. A stop for the old id presses
nothing. A new request that names the new id may press Esc again, even if the same turn already got one. That needs a fresh request
and a read that still says `working`. Refusing it instead could leave a new turn that nobody can stop.

**The turn is checked at the read, not at the key.** Between the two, a question can open, which Esc then declines. The turn can
also end and a person can start another, which Esc then stops. Both need that to happen within the moment between
the read and the key.

### Which turn took a message

To cancel a delivered message, `ono-worker` has to know its turn. The turn that is open when the cancel arrives may be
another one. So `onod` reports `{ message, session, attempt, turn }` once it knows, and again after a reconnect. It knows only in these cases:

- The prompt hook confirmed the attempt, and the read during that hook says `working`. It is the turn that is open once `onod` has
  caught up with that read.
- That read says that the tab rests. Then it is the turn of the next `working`.

In all others there is no link, and none is guessed later:

- Claude Code keeps the prompt until a turn is over that it has started by itself.
- The read was not answered while the hook waited. By the time it is, another turn may be running.
- `onod` restarted or the event stream broke before the `working`.
- Another prompt's hook came before the `working`: the person pressed Esc and typed something else.

A cancel without a link answers `not_linked` and presses nothing; a later one may find the link. With a link it is a `stop` for that turn, with
the answers above. If a gap has retired the id since, that is `lost`. A person can always press Esc in the tab, and
`agents_cancel` without a submission stops the turn that is open.

### Text that comes back

If Claude Code is interrupted before it has shown any output, it puts the prompt back in its composer and reports
`idle`. The next paste is then added to the old text, and both are sent. `onod` cannot see whether that
happened, so in Claude Code every turn that ends in `idle` sets a **hold** on the tab, and so does every newer `idle`
found after a restart or a gap. It is kept beside the delivery state, so nothing `onod` is doing at that moment can hide
it. Its id is that of the `turn_ended` event, always a new one, so an old `clear` never lifts a later hold. Codex, `agy` and Pi
leave the composer empty.

- **After its own stop, `onod` empties the composer** with one Ctrl+C, which lifts the hold. In tests this
  removed all of a text of several lines and did nothing to an empty composer
  ([measurements](../research/2026-12-22-turn-endings.md#emptying-claude-codes-composer)). All of this must hold:
  - Rex confirmed the Esc. After an `uncertain` one, the hold stays.
  - `onod` has run without a restart or a gap in the event stream since that Esc. The record that stops a second
    Esc survives a restart; the permission to press Ctrl+C does not.
  - The interruption is that turn's, and the tab had no hold before it.
  - Two seconds have passed since `onod` saw the `idle`. Claude Code reports it first and puts the text back up to 0.4 seconds later
    ([measurements](../research/2026-12-23-agents-started-by-hand.md#when-the-text-comes-back)). An earlier Ctrl+C empties nothing, and the stopped prompt is sent with the next one.
    The hold stays until then, and for a person to lift if `onod` restarts or loses the event stream in that time.
  - A fresh read, with every event up to it handled, still shows this same `idle`, and no record `blocked`. If any
    turn has started since, even one that is over, the hold stays. Ctrl+C during a turn would stop that turn.
- **It is never pressed twice**, because a second one quits Claude Code. If Rex does not confirm it, the hold stays.
- **After a person's Esc it does not press it**, since they may be editing that text. The hold waits for the person:
  their next prompt lifts it, or a `clear` in `ono-web`, which names the hold and, if there is one, the attempt. An orchestrator gets `Busy { held }`.
- **A person's prompt lifts a hold only if it really started a turn:** when its hook arrives, a fresh read says `working`, newer
  than the interruption, and the hook is still waiting for its answer when the hold is lifted. Esc during the hook kills it, and the text may be back.
- **A turn that Claude Code starts by itself lifts nothing**, since it leaves the composer as it was.
- **`/clear` is not a turn, and its hook excuses nothing.** At rest it turns `done` into `idle` with no `working` between them, so no turn ends and no
  hold is set. During a turn it only waits in Claude Code's queue. Its `SessionStart` hook can still be running when the next turn has started and been
  interrupted, with that turn's text back in the composer ([measurements](../research/2026-12-22-turn-endings.md#clear-in-claude-code)). So an
  `idle` that ends an open turn always sets a hold, whatever that hook says. The hook only brings back the project context.
  A `/clear` while `onod` was down looks like an interruption and sets a hold that is not needed; the person's next prompt lifts it.
  So does a `/clear` at rest if the person has a `SessionEnd` hook of their own: Claude Code 2.1.356 then reports `working` first (3 of 3 tries, and 0 of 3 without
  that hook). `onod` installs no such hook, and keeps the safe rule rather than guess which `idle` it was.

Three limits. The person can start or stop a turn between the read and a key, as above. If `onod`
stops before it hears of an interruption, and Claude Code then starts a turn by itself, the newer report hides it and the next prompt can join the old text. The prompt hook then shows text in front of
our marker. The delivery counts, and `ono-web` reports it. And if the person and `onod` stop the same turn, or the person had typed a
draft during a turn `onod` stops, that text is emptied too. The Up key brings it back.

**`onod` tells `ono-worker` about every hold**, whether or not a message is waiting, so that `ono-web` can show it and a `clear` can name it.
`Busy { held }` has no id and only comes when there is mail. The same goes for a `submitted` or `dirty` tab.

- It reports when a hold is set, with its id, and when it is lifted, whatever lifted it.
- After every reconnect and restart it reports all that there are now. **That list replaces what `ono-worker` had**, even if it is empty.
  Otherwise a hold that was lifted in the meantime would be shown forever.

### Long pastes

Claude Code 2.1.357 puts `<pasted_content id="…">` before a paste of four lines or more, or of several hundred characters, and gives the prompt hook the text with that tag.
They can be around our text, around several texts, or between two. `onod` looks for its markers anywhere, so the tags need not be taken off for that. The adapter still takes off a pair around the whole prompt, for whoever reads it. The model sees them.
The tags prove nothing about who pasted: only both markers of an attempt that `onod` typed confirm a delivery.

### Readiness

**The first `idle` is the ready signal, for all four agents.** Text typed before it is lost: 12 of 12
attempts right after launch. Prompts typed after it arrived.

Launching with the prompt is still better, because nothing has to be pasted at startup:

| Harness (installed) | Launch with a prompt | Resume |
|---|---|---|
| Claude Code 2.1.356 | `claude --session-id <id> <prompt>` | `--resume <id>` |
| Codex 0.179.0 | `codex --no-daemon <prompt>` | `codex --no-daemon resume <id> [prompt]` |
| `agy` 1.6.2 | `agy --prompt-interactive <prompt>` | `--conversation <id>` |
| Pi 1.10.0 | `pi <prompt>` | `--session <file>` |

**A question at startup is `blocked`, so a person hears about it.** Claude Code, `agy` and Pi report
their folder-trust question that way, and Codex its hook review. Until the first `idle`, every delivery
is `Busy`.

Launch arguments are visible to other processes of the same user and Rex saves them with the tab, so
prompts must not carry secrets. That is already true of transcripts.

### An open without an answer

If Rex opens a tab but its answer is lost, `onod` must not say `failed`: to `ono-otp` that means no tab exists, and it
opens a second one while the first agent keeps running. Nor does a missing tab prove anything. Rex can carry out a request after its connection is
gone, and a closed tab stays hidden for a minute ([measurements](../research/2026-12-22-opens-without-an-answer.md)).

**`failed` is said at once in two cases only:** the request that opens the tab was never sent, or Rex itself answered it with an error. A new
group is created first, empty, by a request of its own. Launching the agent together with `session.create` would put it out of the key's reach, since each method has its own keys.
If its answer is lost, no agent can be running. At worst two groups then have the same name, and `onod` takes the first.

`onod` writes the open down before it sends the request for the tab, with the time, a random key, the method (new tab or split) and Rex's `instance_id`. After any other failure, or a restart of `onod`, the open
is **unanswered**. No `host_result` is sent, a repeated command opens nothing, and a delete of that session waits.

**Rex's `idempotency_key` settles it.** The first request that uses a key gets a new block, and every later one gets that same block as its answer.
So `onod` sends the same method with the same key again, this time to open a placeholder. The placeholder is `ono` itself: it adds its
own `REX_BLOCK` to a file for this open and exits after five seconds, since a tab that is gone at once breaks the event stream. Either the open had the key, and its tab is the answer, or the placeholder has it now, and the open
can no longer get a tab.

| The block in the answer | `onod` |
|---|---|
| has its id in the file | `failed`, if the key could be trusted: it is the placeholder |
| is listed, and runs a program that is neither `ono` nor still `rex` | `ok`: it is the tab, under whatever name and in whatever session it is now |
| is gone for good | `failed`, if the key could be trusted: whichever it was, no tab is left |
| anything else, such as hidden | asks again later |

- **Gone for good** means the same as for any tab ("A closed tab can come back"): `block_closed` came and nothing followed for ten seconds, or the block was missing for the
  whole two-minute wait. Rex gives the same answer for a hidden block and for one that is gone, so the answer alone does not tell.
- **Another id in the file proves nothing.** Rex can start a placeholder and then fail the request, which leaves the key unused. Two placeholders can then
  run at once, so each adds a line and none overwrites the other's. The file is deleted only once the outcome is stored.
- **Names prove nothing.** A person can rename the tab, even to the placeholder's name, rename the placeholder, or give another tab the
  same label. The label is only there for people. Rex shows `rex` as the program for the first moments of every tab, so `onod` waits until that has changed.
- **The list is `session.list_blocks` of every session.** `session.view` leaves out a tab that was detached from its window. A block counts as missing only
  if every session answered and no `block_created` or `window_created` arrived meanwhile. Otherwise it may have moved into a session already read, and `onod` lists again.
- **The key can be trusted** if the answer came within four minutes of sending the open, counting time asleep, and `instance_id` was still the same then. That is
  decided once, when the answer arrives. `onod` may act on it later, since a placeholder that got the key in time has already ruled the tab out. An answer lost in a restart of `onod` is asked for again. Rex
  forgets keys after a while, and all of them when it restarts, but a restart can bring the tab back.
- **After that, `onod` never says `failed` by itself.** It still says `ok` if the answer is the tab. Otherwise the open stays unanswered, `ono ls` shows it, and a
  person settles it with `ono settle <session> --no-tab`. If the tab is still there, they close it for good first. The command lists every tab that
  belongs to no session, detached ones too, and lists again after two minutes, in case one was hidden for Undo. It answers `failed` only after the person has confirmed
  that none of them is the agent. **`onod` cannot check this.** If the person is wrong, a retry starts a second agent beside the first.

Three assumptions about Rex remain. It promises only the last:

- It remembers a key for more than four minutes (measured: about ten; documented: "a short time"), counted from the key's first use.
- It carries out no request later than four minutes after it was sent. Otherwise a tab can still open after `failed`. No upper bound was measured.
- If it answers an open with an error, no agent is left running. Rex documents that it closes whatever it had started.

Two limits: an agent that ended before `onod` found its tab counts as `failed`, so its work may be done twice. And a tab whose
program failed at once names no program, so it stays unanswered until someone closes it.

### Which tab a hook belongs to

A hook belongs to the tab whose root process it descends from. Three kinds of hook need more care:

- **Codex runs turns in a daemon that all tabs share**, unless told not to. The hooks of every tab then descend from
  the daemon. That is a child of the tab that started it, with that tab's environment, and goes to `launchd` when that Codex ends. So neither its ancestors nor
  `REX_BLOCK` say which tab a hook is about, and `onod` believes neither from a Codex that is not the tab's own. Rex's status events stay correct for each tab
  ([measurements](../research/2026-12-22-turn-endings.md#codexs-shared-daemon)). So `onod` starts Codex
  with `--no-daemon`, where hooks descend from the tab.
- **A Codex tab a person opened** may use the daemon. There, only a prompt hook with the marker of an
  attempt in progress says which tab it is, and ties that Codex conversation to the tab. The words of
  a prompt or the folder never do, since two tabs can share both. Until it is tied, `onod` leaves approvals to the keyboard and adds no context beyond what a typed prompt
  carries.
  - A hook without a marker from an untied conversation names no tab, so it changes no delivery. An
    attempt in progress then ends by its deadline.
  - The tie ends when the tab ends or another conversation is tied to the tab. If two tabs could own a
    conversation, for example after it was resumed in a second one, it belongs to neither until a
    marker decides again. The same goes for a marker that two tabs are being sent at once, which takes the same message and attempt for both.
- **Claude Code moves a session to the background** by going on with a copy of it in a process of a daemon that all tabs share. The tab's own process only shows it
  ([measurements and rules](../research/2026-12-24-claude-in-the-background.md), [`specs/background.spock`](../../specs/background.spock)). Its hooks are refused until one of a prompt has the marker of an attempt for which `onod` pressed Enter at most 5 s before.
  That ties the process, not the conversation, so an agent below it is still another agent. Ancestry proves nothing here. It only leaves out what does not look like a session of the daemon, such as `claude -p` in a tool.
  - The tie ends when the tab ends, its own agent goes on, or another process proves itself. It survives a restart of `onod`.
  - `onod` notes the copy when it is made, but only a resume goes by that, and only if the copy has a transcript.
  - An agent that outlives its tab this way is not followed. The session has ended for `onod`.

**`onod` finds agents that a person started** by the status they report, and gives each a session of its own ([measurements](../research/2026-12-23-agents-started-by-hand.md)).
`ono-worker` gets only a list of them, until `agents_adopt` or `ono adopt` takes one over ([RFD 0003](RFD0003-tab-adoption-and-rename-sync.md)). All of this is true before and after that:

- **Such a session is untied**, whatever the harness, until a prompt with the marker of an attempt in progress is confirmed. Until then approvals stay at the
  keyboard and no hook adds context. Its turns and holds are followed like any other's, as far as its hooks descend from the agent itself.
- **Its root is the agent, not the tab.** The tab's root is a shell, and other agents can run in that later. When the agent has gone and the shell is still there, the
  session ends: `normal` if the agent took back its status, `crashed` if it left it, which is what a killed agent does. `agy` leaves it even when it quits at rest, so
  there that is `normal`. Rex does not tell the exit code of a program inside a shell.
- **Only the agent's own reports count for its session.** Rex names the process behind each one. Another agent in the same shell replaces the record of one that was killed, with
  no removal in between, so without that check its turns would be taken for the first one's. `onod` leaves such a report out, live or read, and so the removal of it. Then the other agent gets its own session.
- **Only a `clear` says that the agent took its status back.** Rex itself removes a `working` or `blocked`, with the reason `foreground`, when another program has the foreground, such as the shell
  after `kill -9` or Ctrl+Z. After that, or once another agent's report is in its place, the session keeps the agent's last status and its open turn, and takes no input. That lasts, over
  restarts of `onod` too, until the agent reports again or has gone, and then it is `crashed`.
  - The main record decides. Rex's own removal leaves those of the agent's others that are at rest. A `clear` takes all of them.
    A read without it says that an agent last seen at rest has quit, since Rex keeps that status. Of one last seen at work it says nothing.
    So one that quits cleanly during a turn while `onod` is down counts as `crashed`. And one that was at rest, began a turn while `onod` was down and was then killed counts as `normal`, after a `turn_ended { unknown }`.
- **`onod` types only while the agent is in the foreground.** After Ctrl+Z or `kill -9` Rex still says `idle`, and the shell would run the prompt as a command.
  This check comes just before each paste and each Enter. As with every key, the agent can still leave in between.
- **A tie to a conversation of Codex's daemon does not survive a restart of `onod`**, since the conversation can move to another tab meanwhile. The next delivery ties it again.
- `onod` looks for none while one of its own opens has no answer yet, so it never takes its own tab for a person's.

A hook also counts only if it comes from the tab's own agent. One from a subagent, or from another
agent that the tab's agent started, such as `claude -p`, is ignored. A tab's root process can be
`login`, which belongs to root, so its parent and start time are read in a way that works for another user's
process. `onod` logs every hook it refuses, with the reason.

### Multiplexers

`onod` supports a multiplexer only if it can:

1. send each program status report as an event, including the kind and the record id;
2. return the current reports of a tab on request;
3. tell a program's exit code from a closed tab, in order with its reports;
4. paste text and press Enter in one call; press Enter, Esc and Ctrl+C, each as a call of its own, and say whether it was confirmed; press many keys in one call; and show the screen around the cursor, with its styles;
5. open only one tab for requests with the same key, answer each of them with that tab, tell which program a tab runs, and tell when it has restarted.

It never learns an agent's state from the screen. The composer can only hold `onod` back, from a paste, an Enter or from freeing a tab. It confirms nothing. `ono open` refuses a multiplexer without a driver.

| | Program status on 2026-12-22 | Verdict |
|---|---|---|
| **Rex** 1.0.1 | Events, and a call for the current state | Supported. Tested with 1.1.0-preview.2. The look at the composer needs API revision 37: with an older one Rex returns the scrollback too. Whether 1.0.1 has it was not checked. |
| **Herdr**, `herdr-core` | Its documentation describes all of 1 to 3, with a snapshot on subscribing | Best second driver. Labeled a preview; not tested. |
| **Herdr**, the terminal app | Not in 0.9.5, the latest release. On `master` it is read, beside Herdr's own screen detection. | Wait for a release, then check that a client can tell a report from a guess |
| **tmux** | Not in 3.8a, the latest release. Announced for 3.9 as formats such as `pane_program_state`. | Possible later. Its change notifications come at most once a second, so short states can be missed. |

`herdr-core` and Rex both offer servers for Linux, so headless Linux may not need tmux at all.

### Project context

An agent has to know its role, its project and the project's instructions. Telling it to read a file
at the start of every turn would cost a tool call each time and depend on the agent remembering. So `onod` adds
the text through a hook, and only when it has changed.

`ono-otp` gives each session an **assignment**: `{ role, projectId, projectName, instructions, revision }`.
The revision rises whenever any of it changes, and only then: `projects_update`, `projects_move`, `projects_orchestrate`,
or losing the role. `ono-worker` sends it to `onod`, always ahead of any prompt for that session, so a
new orchestrator learns its role with its first signal. `onod` stores the assignment and the session's
`last_injected_revision`.

`onod` forgets `last_injected_revision` whenever it cannot be sure the conversation still holds the
text: when the harness's conversation id changes, at every start hook, and when a Codex
conversation is resumed in another tab. It does so before it answers the hook, since the answer may never arrive. A restart of
`onod` alone is no such reason, so `last_injected_revision` is on file, or each restart would repeat the assignment in every tab.
Only for a Codex that a person started is it forgotten then: `onod` no longer knows which conversation of the shared daemon is in that tab. After a
restart, `ono-worker` sends the assignments of the host's sessions before any delivery.

**A project has three texts**, and a session is told at most two of them. `projects_create` and `projects_update` set them, and
`projects_get` and `projects_list` show them:

| Field | Who is told |
|---|---|
| `instructions` | everybody in the project |
| `orchestratorInstructions` | only the session that has the role |
| `workerInstructions` | only the others |

- **`ono-otp` puts them together**: the shared text, a line such as "For this project's orchestrator only:", and the text for the role. The
  result is the `instructions` of the assignment, so `onod` gets one text as before, and one from before this needs no update. Without a text
  for the role, the shared one is sent as it is.
- **A session's text always follows its role.** Whatever changes the role sends the text for the new one with it: a handover, a move, an
  adoption, `agents_wake` and `ono restart`. So a former orchestrator gets a new revision without the orchestrator's text, even if there is
  nothing to put in its place. The old block stays in the conversation, where nobody can delete it. The new one says that it replaces it, and comes ahead of
  the next prompt.
- **One step sends a session at most one assignment, for the role it ends up with**, and ahead of the command that opens its tab. `ono restart` wakes a
  conversation and gives it the role in one step, and `projects_orchestrate` can take a session into the project first. `onod` acts on each message at
  once, so an assignment as a worker in between could be what the new tab begins with.
- **An edit reaches only those whose own text it changes.** A new text for the workers is no new revision for the orchestrator, and the other way round.
  A new shared text or name is one for everybody. An edit that changes nothing reaches nobody. No edit wakes an agent: it is told with its next prompt.
- **They are no secret.** The fields decide what is put in front of an agent. Every agent with the MCP tools can read all three.
- **A caller that does not know the two new fields leaves them alone**, and a project stored before them has none.

`specs/role-instructions.spock` checks these rules, and its drive test replays them against `ono-otp`.

| Moment | `onod` adds |
|---|---|
| The conversation starts, resumes, is cleared or is compacted | the assignment, always |
| `onod` types a prompt, `last_injected_revision` is current | nothing, and the text does not have it either |
| `onod` types a prompt, otherwise, or in Claude Code and Codex after fifty confirmed prompts without it | nothing; the text has it |
| A person submits a prompt, `last_injected_revision` is current | nothing |
| A person submits a prompt, otherwise | the assignment, saying it replaces any earlier one |

- **It is never part of the system prompt.** It is added at the end of the conversation, so what the
  provider has cached before it stays valid.
- **Compaction and clearing count as a start**, because they can remove the text while the revision
  stays the same.
- **A prompt that `onod` types has the assignment in it only if the conversation may lack it.** Each signal to an
  orchestrator is such a prompt, so repeating it every time would fill the conversation with copies. Otherwise nothing of
  the block is typed, not even its tag, which `agy`'s transcript check looks for.
- **In Claude Code and Codex, after fifty confirmed prompts without it, the next one has it again.** Claude Code and Codex keep the
  conversation's id when they compact it, so if `onod` never hears of that start hook, nothing else tells that the text is gone.
  The same goes for a compaction in Claude Code while `onod` is down. Codex runs its start hook only with the next prompt, so there that prompt
  has to come while `onod` is down too.
  Up to fifty typed prompts then run without it, and so do those a person types in between. The count is on file too, and starts again
  only when a hook confirms a prompt that had it, not at the paste, which may never be taken. A person who rewinds the
  conversation to before the assignment has the same effect. `specs/assignment.spock` checks these rules.
- **Pi and `agy` need no such count.** Pi's extension asks again until a hook has had an answer, and `agy`'s transcript shows a
  compaction at every hook. A hook from a tab that `onod` does not know yet, as
  just after a restart, waits up to 0.3 s for Rex to list the tab. After that it gets an error instead of an empty answer, so Pi asks again after it too. A rewind is the exception: in Pi `onod` does not hear of it, and the
  assignment comes back only with the next start or revision. Whether `agy`'s transcript shows a rewind was not checked.
- **An Esc can go unseen** if it took the text back out of the conversation while `onod` was down, and another turn was completed before `onod`
  came back. In Claude Code and Codex the count makes up for that. Pi kept the text after an Esc when it was tried.
- **The cutoff is the paste**: the prompt goes by the newest revision `onod` knew at that moment. A handover or
  update after it does not recall the prompt, which runs under the old assignment, and the next prompt
  brings the new one. For that one turn, a replaced orchestrator may still act like one. A prompt a
  person types relies on the hooks.
- **Hooks keep to the same cutoff.** From the paste until the turn it starts has ended, hooks use the
  revision that was pasted, not a newer one. `onod` keeps that assignment until then, even if the
  receipt is deleted sooner. If the text has the assignment, the prompt hook adds nothing,
  and `last_injected_revision` becomes the pasted one. If not, the hook proves nothing about the assignment and works as for a person's
  prompt: it adds the pasted one if that was lost after the paste. A start hook in that time, for example after a
  compaction, adds the pasted assignment again. If the prompt hook shows no marker, a
  person typed the prompt and it gets the newest assignment.
- `last_injected_revision` is set after the hook has its answer. A crash in between adds the text
  twice, which is harmless. It is not set if `onod` had a reason to forget it in the meantime. `onod` forgets it when a turn ends `interrupted` or `unknown`, because Esc kills a
  running hook and its text with it. It also does when a person clears a prompt that was taken but whose turn was never seen to start.
- **Offline, nothing is added.** A turn a person starts while `onod` is down, including one right after
  a resume, runs with whatever the conversation still holds. The next prompt with `onod` up brings a new revision, but a
  compaction missed in Claude Code or Codex shows only as above.
- A session that leaves its project is told so. One that never had a project gets nothing.
- A change made during a turn is seen at the next prompt.
- The project's name and instructions are marked as text from the user, not system rules.
- Only the session's own conversation gets it, not a subagent running in the same tab.
- `onod` passes the role on as text and decides one thing from it: the orchestrator of a project also gets `ono`'s
  contract. These few lines say how to run any project with `ono`, and stand between the project's name and its
  instructions, which win where they differ.

| Harness | At the start | With a prompt | Returned as |
|---|---|---|---|
| Claude Code | `SessionStart`, also after `clear` and `compact` | `UserPromptSubmit` | `additionalContext`, at most 10,000 characters |
| Codex | the same; it runs with the first prompt | `UserPromptSubmit` | `additionalContext`; long text is moved to a file |
| `agy` | `SessionStart`, but not on a resume | `PreInvocation`, see below | `injectSteps` with a `systemMessage` step. `additionalContext` would make the whole answer invalid. |
| Pi | `before_agent_start`, after `session_start` or `session_compact` | `before_agent_start` | a `message`, not `systemPrompt` |

**`agy` has no compaction hook.** Its transcript gets a `CHECKPOINT` step instead, and every hook carries the
transcript's path. So its `PreInvocation` hook looks for a `CHECKPOINT` newer than the last one it saw, at every
call and not only the first, and then adds the assignment again. The one call right after an automatic compaction still runs
without it. A `PreInvocation` for `/compact` itself adds nothing, since its text would be summarized away. On a resume,
the first `PreInvocation` counts as the start.

In tests, all four passed the hook's text to the model, and it stayed in the conversation on later turns. The
`CHECKPOINT` was measured too, but not yet this use of it. A project's name and the instructions of one assignment, with the line between the shared
text and the one for the role, may have 8,000 characters as JSON. `projects_create` and `projects_update` check that for both roles, whoever has them, so no handover can fail
or be cut off because of it. Blank texts count too, although nobody is told of them. The rest of Claude Code's limit is for what `onod` puts around them, the contract included.

### Ending and reopening

There is no detached state. `closing` is short and ends by itself. `ended` is final. Reopening old work opens a **new session on the same
conversation**: a new session id, the harness's own resume argument, and a `resumedFrom` link. The
new session keeps the project. It does not inherit the orchestrator role; someone promotes it.

Restarting `onod` touches no tab. On start it compares its records with Rex and reports what ended, a missing tab after two minutes.

## 3. `ono-otp`: projects, the role, the mailbox

One state machine per account, in one Durable Object, so moving, promoting and deleting are single
transactions.

### The orchestrator is a role

A project has an orchestrator or is `vacant`.

- `agents_delete` refuses the current orchestrator. Promote another session first. It also refuses an adopted agent that is still
  open, since closing its tab would close the person's shell ([RFD 0003](RFD0003-tab-adoption-and-rename-sync.md)).
- `agents_adopt` can fill the role in the same step, if it is vacant.
- If the orchestrator's tab closes, crashes or is lost to a reboot, the project becomes `vacant`.
  So does one whose orchestrator is moved to another project. Its unresolved deliveries are released, as
  for any session that ends or loses the role (section 2).
- `projects_orchestrate` fills the role or hands it over. The new orchestrator receives what is
  waiting, oldest first. If it is in the middle of a turn, that waits for the turn to end.
- `ono-web` shows vacancy as something that needs a person, with the reason the last one ended.
- **An orchestrator does not supervise itself.** Signals about the session holding the role are
  acknowledged and dropped, and promoting a worker drops waiting mail about its own turns. Otherwise
  each turn a promoted worker finished would prompt it to start another. `ono-otp` applies this
  rule, since `onod` makes no decisions about roles.
- Mail dropped this way does not come back if the role changes hands again. The person who moved the
  role can read the session.
- An orchestrator that is replaced while its tab is open becomes an ordinary supervised session.

### Supervision

`agents_create` in a project registers supervision by the project's orchestrator **role**, atomically
with the session (`spawn_monitor`). An explicit `supervisor` still names one session; if that
session ends, its mail moves to the role, or if it has no project, is kept readable for 7 days.

| Event | Signal |
|---|---|
| `turn_ended { completed }` | `[Supervision: completed]`, saying so if subagents still run, if that is unknown, or if it called the question tool |
| `subagents_ended { finished }` | `[Supervision: completed]`, naming the turn and saying that its counted subagents have finished |
| `subagents_ended { unknown }` | `[Supervision: failed]`, naming the turn and saying that `onod` lost track of its subagents |
| `turn_ended { errored }` or `turn_ended { interrupted }` | `[Supervision: failed]` |
| `turn_ended { unknown }` | `[Supervision: failed]`, saying the outcome was not seen |
| `blocked` | `[Supervision: blocked]` |
| `ended`, `crashed` | `[Supervision: failed]` |
| `ended`, any reason, `stranded` | `[Supervision: failed]`, with the reason |
| `ended`, `normal`, seen by `onod` between turns | none; the session shows as ended |

The `stranded` row goes beyond the original brief, which signals only on a crash. Without it, a person
closing a worker's tab mid-turn leaves the orchestrator waiting for a result that will never come.
This extends the original brief and was confirmed on 2026-12-22.

[RFD 0002](RFD0002-supervision-and-model-selection.md) adds a signal for an agent that rests while its background jobs run on, and says which
completed turns do not signal. [RFD 0005](RFD0005-role-timer-and-silence.md) adds one for a worker that has been silent for 30 minutes, and [RFD 0007](RFD0007-stuck-prompts.md) one for a prompt that waits for somebody and not for a turn. [RFD 0012](RFD0012-waiting-prompts.md) adds one for prompts that have waited behind a turn for 20 minutes.

A signal is stored before the session is shown as ended, so nobody sees a dead worker with no
explanation.

### The mailbox

One per project, and the only place a prompt waits. It holds signals, timers of the role that are due ([RFD 0005](RFD0005-role-timer-and-silence.md))
and `agents_prompt` messages when the target is `Busy`, its host is offline or the role is vacant.

- **Order:** a session's events are taken in sequence, so `blocked` cannot arrive after the outcome
  of its turn.
- **Dedup** by event id when a signal arrives. A resent event is acknowledged and not stored again.
- **Coalesce** only `blocked`, which a later event about the same record replaces: its `unblocked`, a
  new block on it, or, for the main record, the end of the turn. A block on another record stays until
  the session ends, which replaces all its blocks. An unresolved prompt is not in the mailbox and is
  never coalesced. `failed` is never dropped. Failures of one worker that repeat each other fold into one line with their number
  ([RFD 0004](RFD0004-wake-batching.md)). Waiting `completed` signals of one worker are merged, and
  those the reader has read are struck ([RFD 0002](RFD0002-supervision-and-model-selection.md)).
- **Wake:** a ready orchestrator gets all waiting signals in one message, up to a limit ([RFD 0004](RFD0004-wake-batching.md)).
  The message only names them. They stay in the mailbox until it is `Delivered`, also while a person decides about it.
- **Settle** only on `Delivered`. `Busy` leaves the message where it is.
- **A signal that is over is not told again.** A `blocked` whose record has been unblocked, or whose session has ended,
  leaves the mailbox at once, whatever becomes of a wake that named it.
- **Retry** on the target's next `ready`, not on a timer. `onod` also sends one when a composer that held a prompt back is empty. When a settle reports the gate open, retry at once. An unconfirmed prompt waits for `read`, `resend` or `release` (section 2), and so does a wake whose signals were told twice.
- **When full**, refuse new `agents_prompt` messages with an error. Signals are always stored. Only
  messages still in the mailbox count. A delivered or settled one frees its place in the same
  transaction, so there is no second list that can disagree. With one, an idle orchestrator whose queue is empty
  could be refused every message.

## 4. Ownership and placement

`project` says who a session works for. `placement` says where its tab goes: `group`, a Rex session,
or `splitWith`, beside another session's pane. A spawn picks the first that is set:

1. an explicit `placement`
2. the project's default placement
3. a Rex session named after the project, created if missing

After that they never affect each other. Moving a session to another project leaves its tab alone,
and dragging a tab elsewhere leaves its project alone. The worker stores placement as given; only
`onod` knows what a Rex session is.

## 5. `ono-mcp` and the viewers

`ono-mcp` serves `hosts_list`, `agents_*`, `projects_*` and `elicitation_create`. `agents_create` takes a `prompt` and a
`placement`. `agents_adoptable` and `agents_adopt` are for agents that a person started, and `agents_update` also renames the tab
([RFD 0003](RFD0003-tab-adoption-and-rename-sync.md)). `projects_orchestrate` fills the role with mode `assign` and hands it over with
`promote`. Project results show the role as `orchestrator`, which can be `vacant`.

The viewers read transcripts and answer approvals. An approval is a blocking hook: `ono hook` waits,
the person answers, and the hook returns the decision. If anything fails, the hook prints nothing and
the agent asks in its own tab. Nothing is ever approved by default, and no screen is scraped. Claude Code's
questions also arrive as `PermissionRequest`; they are not approvals, and stay in the tab.

### Fields omitted or deferred

- `Host.name`, `Host.label` and `Host.kind` have no separate stored values. `host.id` is the stable
  address prefix. The compatibility field `hosts_list.name` echoes it.
- `Submission.reply` is omitted. Use `agents_history` for the conversation.
- `projects_usage` omits cost, cache and message breakdowns. Each session's `tokens` counts tokens
  used in that session, excluding the resumed prefix.
- `agents_models` keeps `harness` and the available models. Current selection is deferred. The requested
  model and effort are stored ([RFD 0002](RFD0002-supervision-and-model-selection.md)).
- `agents_wake.wakeRequested`, `Host.lastSeenAt` and `lastActivityAt` are omitted.

Project reads return the account revision alongside the project or list. Each project's members and
orchestrator come from that same snapshot. Pass the revision on a write to reject intervening changes.

### Ways to deliver a prompt

`agents_prompt` has four values for `delivery`. `onod` sees no difference between them: it gets a
delivery, and for `interrupt` a stop before it.

| `delivery` | What happens |
|---|---|
| `followUp`, the default | It waits in the mailbox until the gate opens |
| `turn` | Delivered now, or refused as `Busy`. It never waits. |
| `steer` | The same as `followUp`. Agents have their own ways to take text during a turn, but `onod` could not confirm which turn took it. |
| `interrupt` | The current turn is asked to stop. The prompt waits like any other, but ahead of the session's other mail, so it is never typed into a turn that did not stop. |

A prompt's `requestId` belongs to the addressed agent. Retrying it after a handover still finds the same
submission. Reusing a key with different arguments returns `idempotencyConflict`. Poll with the original
address. The winning delivery's session determines the outcome. `completed` means that turn ended normally.
The task and its subagents may still need work. Without a link, an unrelated turn ending proves nothing.

`agents_cancel` with a submission removes it if it is still in the mailbox. If it was delivered, it stops the
turn that took it, and no other ("Which turn took a message"). If it is unconfirmed, it says so and leaves the decision to a person.
Without a submission it stops the turn that is open when `ono-worker` handles the call.

### Adding a tool

`ono-mcp` coordinates agents. It is not a general toolbox. A tool belongs in it only if both hold:

1. **Coordination needs it:** it acts on sessions, projects, the role or the mailbox.
2. **The agent cannot do it well itself**, with its own tools, the shell or Rex.

| Tool | Verdict | Why |
|---|---|---|
| Timers | Built, in a narrower form | An agent's own timer belongs to its session; this one must outlive a change of orchestrator. So: a message to the role with a due time, in the same mailbox: `projects_timer_set` and `projects_timer_cancel` ([RFD 0005](RFD0005-role-timer-and-silence.md)). |
| Files | Not yet | Git moves code. The possible gap is screenshots and logs between machines. |
| Terminals | No | `rex -S HOST` reaches other machines. A remote shell over MCP adds much more risk than use. |
| Computer use | No | It acts on an application, not on agents. Claude Code and Codex bring their own. |

## 6. What only a person may do

### Without an app to ask

Some decisions are the person's own: answering an approval, linking the machine to an account, and saying who may sign in. A signed
desktop app could prove that a person made them. There is none, and a CLI cannot take its place by itself, because an agent can run
a CLI.

- **Approvals:** answered in the agent's own tab, or by the signed-in account through `ono-web`.
  `ono` has no approve command.
- **Linking:** an agent running `ono link` could attach the machine to someone else's account. So
  linking needs administrator authorization: `ono link` runs one step under `sudo -k`, which ignores
  a cached password, and writes the worker's address, the host's name and the token's SHA-256 to
  `/etc/ono-sendai/<uid>.json`. Both the file and its directory must belong to root, and nobody else may
  write to them. The hash stands for the account, which only the token
  names. `onod` connects nowhere else. The token itself is in `worker.json` in `onod`'s state directory,
  which only its owner can read. `ono link` takes it on stdin and shows it nowhere.
- **Signing in on one machine:** with [`ono local`](../research/2026-12-23-local-stack.md) there is no account, so an administrator also says which
  passkeys and tokens the local worker accepts. The list is `/etc/ono-sendai/<uid>.local.json`, under the same rules.
- **Settling an unresolved message:** in `ono-web`, or with `ono settle SESSION --read|--retry|--release`, which are `read`, `resend` and `release`.
  An agent can run that command too, so by itself it decides nothing:
  1. `ono` asks `onod`, and `onod` asks `ono-worker` over the host's connection, what there is to decide about the session (`ask_unresolved`). `ono` shows the
     prompt. If there are several, it takes none without `--attempt`.
  2. One step under `sudo -k` writes the decision to `/etc/ono-sendai/<uid>.settle.json`, under the same rules: the message, the session, the attempt, the
     answer, and `seen`. The password is the confirmation. There is no question on stdin, which an agent could answer, and no `--yes`.
     Without a terminal, `--no-sudo` prints the step for a person to run in another one, and exits with 2 since nothing is settled.
     An agent may have written the prompt, so `ono` quotes each row of it, fits it to the terminal and shows invisible characters by number.
  3. `onod` reads the file itself and sends `decide` only if it names exactly this decision. It sends the `seen` of the file, which is what the person was shown.
  4. `ono-worker` takes it only for a session of that host, and then does what it does for `ono-web`.

  An attempt is settled once, and a `resend` makes a new one. So an approval cannot be used for anything else, and nothing has to delete it. One that was
  not used yet stays good until that attempt is settled or another approval takes its place.
  The `mcp` token gets no new tool or route, and neither it nor the `host` token can use `/api/settle`. The `host` token can send `decide` over its connection, for its own sessions
  only. Whoever takes that token from `onod`'s files needs no approval. They could already report a prompt as taken. It works the same with `ono local` and on Cloudflare, since `onod` speaks the
  same protocol to both. `onod` sends these messages only to a worker whose `hello` has `settle`, so either side can be updated first.
  Where `sudo` asks for no password, `ono settle` refuses and points to `ono-web`, also if there is an approval already. `onod` does not check this, so it is a warning to the person and no protection (see below).
  These rules are checked in [`specs/settle.spock`](../../specs/settle.spock), also against the code (section 7).

**What this does not stop.** `onod`, its plist and its files belong to the user, and so does every
agent. An agent that sets out to replace the binary, edit the plist or fake its status can. So
could any program the user runs. These rules stop an agent from approving its own request or
re-linking the machine through the tools it is given. They are not a sandbox. On a machine where
`sudo` asks for no password, `ono link`, `ono local` and `ono settle` protect nothing: an agent can use `sudo`
itself to write any of these files, and `onod` cannot tell who did. The same is true if `sudo` has such a rule only for
a program that can write files. `ono local` and `ono settle` refuse if it is the shell that they use, and cannot
know of others. A signed app would be stronger here, which is the real price of not having one.

For everything else, `onod` trusts process ancestry from the tab's
root process, never `REX_BLOCK` or another environment variable.

### A Mac app later, as a client

An app that contains the daemon, installs it and updates it would tie the two together. A small app can come later under
three rules:

- `onod` works fully without it, and it never contains, installs or updates `onod`.
- `onod` has one check for "a person asked for this". `sudo` is the first way to pass it. The app's
  signature is a second, on macOS only.
- It earns its place by answering approvals, which happen many times a day and for which `sudo` is
  wrong. Linking happens about once per machine and does not justify an app. Quick Open,
  notifications and a vacancy alert would live there too.

A signature proves which program asked, not that a person clicked. An agent with computer use might
click it, so the app must refuse synthetic input or ask for Touch ID.

### The LaunchAgent

`ono daemon install` writes `~/Library/LaunchAgents/dev.ono-sendai.onod.plist` with an absolute path and loads it
with `launchctl bootstrap`. The agents are Rex's children and not `onod`'s, so a restart of `onod` leaves them alone.

## 7. What the models check

`node tools/spock/check.mjs` runs 625 models with Spock v0.18.0. Twenty-nine of them belong to
[RFD 0002](RFD0002-supervision-and-model-selection.md), sixty to [RFD 0003](RFD0003-tab-adoption-and-rename-sync.md), forty-three to [RFD 0004](RFD0004-wake-batching.md), sixty-four to [RFD 0005](RFD0005-role-timer-and-silence.md), forty-six to [RFD 0007](RFD0007-stuck-prompts.md), thirty to [RFD 0008](RFD0008-failure-causes.md)
and forty to [`agents_history`](../research/2026-12-23-agents-history.md), and are described there. Forty-four are about `ono settle`, see [below](#ono-settle), twenty-nine about [a turn that rests beside its jobs](#what-the-models-check-about-a-rest), twenty-two about [sessions in the background](../research/2026-12-24-claude-in-the-background.md) and seventeen about [`ono restart`](RFD0010-restart.md). Of the other 201, twenty-six are searched in full and hold:

| Model | States | Shows |
|---|--:|---|
| `ono_otp` | 39,762,664 | Every invariant below, for two sessions and one supervised turn each, with crashes, reboots, `onod` restarts and lost replies |
| `orchestrator_succession` | 1,997,637 | The same with three sessions and at most one supervised turn among them, so an orchestrator can end or hand over, with replies lost, and a successor inherit its mail; the host stays up |
| `turns_while_onod_is_down` | 10,911,797 | One session with up to two supervised turns, and an orchestrator's own turns, with `onod` stopping and starting: whenever `onod` runs, a live session with a supervised turn that is resting has a logged end for its current turn, completed or unknown, and one that is blocked has a logged block. Logged includes already ingested. |
| `signals_arrive` | 156 | Without faults or blocks, if turns end and starting, promotion, ingestion and delivery keep getting their chance, every owed signal is eventually settled. A signal about the orchestrator's own turn is dropped instead and is no longer owed. |
| `delivery` | 4,376,830 | One tab with a person at it, two messages and up to three attempts, with swallowed Enters, late hooks, status events that lag behind them, turns the agent starts by itself, lost replies, repeated clears, tabs that free themselves, settling and `resend`: the composer never holds two of our texts, no prompt is pasted while the agent is about to start on the last one, nothing is typed into a dialog that was already open, a tab that takes the next prompt has nothing of ours in its composer, `Delivered` is true, an attempt whose prompt `onod` was handed is `taken`, and `onod` neither pastes nor enters a message again while it knows that the agent has it or may still take it. Nor does it paste a message again that a turn has taken, unless the person who decided so had been shown that turn, on a page that can lag behind. It takes for granted that a person clears a tab only when nothing is about to start in it, and that a prompt taken just before shows as `working` before the composer is emptied or looked at a second time. Reading the row and pressing the key are one step. `onod` does not restart here: with restarts the model held once, with 23,210,886 states, but needs 30 GB of memory |
| `delivery_behind_events` | 3,095,174 | The same with two attempts, `onod` restarts, `release` and a role that leaves and returns, and status events that lag further behind |
| `delivery_of_three` | 2,191,768 | The same as `delivery` with three messages and one attempt each |
| `delivery_among_drafts` | 4,297,992 | One message and two attempts, with `onod` restarts and a person who also types drafts, opens menus, rewrites our text and quotes our markers: `onod` types into no menu, and never sends anything of the person's except a letter typed between the look and the write |
| `a_prompt_is_sent_at_once` | 1,297,462 | The same if no Enter is swallowed: an attempt that `onod` gave up on is never still in the composer, whatever the person, the agent or a restart does |
| `a_refused_message_goes_on` | 12 | After `Busy { composer }`, the message is typed once the composer is empty and stays so, without any event and also if `onod` restarts, and a refusal that lasts is shown |
| `stacked_texts_all_count` | 5,829,394 | If emptying went wrong, nobody noticed and the look was wrong too, two texts sent as one prompt are both `taken` |
| `pasted_text_is_taken` | 421 | If nobody interferes, `onod` keeps running, at most two checks in a row fail and only the first Enter is swallowed, a pasted prompt is taken in the end, even if the agent asks something or starts turns of its own |
| `a_clear_frees_the_tab` | 34,250 | A person's `clear` frees a `dirty` tab in the end, if `onod` keeps running and handles each event before the next, turns end, questions are answered, menus are closed and the keys work at some point |
| `a_turn_frees_the_tab` | 1,848 | A held tab is freed in the end without a `clear`, if a person goes on sending prompts in it, each after `onod` has heard that the last turn is over, `onod` keeps running and turns end |
| `a_read_frees_the_tab` | 5,382 | The same after a `read` for a message that the agent has, without any later turn, and also if `onod` restarts. It takes for granted that nobody prompts while `onod` is down |
| `stop` | 1,097,131 | Up to three turns, with late events, repeated requests, lost replies and `onod` restarts: Esc reaches only the turn that was named, never a question that was already open, and at most once for each turn id, and the stored result is true. A turn that is working always has an id that `ono-worker` was told. After a gap `onod` does not know which turn it sees. Reading the tab and pressing the key are one step |
| `composer` | 627,924 | Up to four turns in Claude Code, started by a person, `onod` or the agent itself, with late events, uncertain keys and restarts: no prompt joins an interrupted one, a person's text is not emptied unless `onod` stopped the same turn, Ctrl+C never hits a turn, and it follows only a confirmed Esc with no gap since. Here too, a read and its key are one step. It leaves out drafts, and takes for granted that no interruption is hidden as described in section 2 |
| `subagents` | 142,212 | Up to three Codex turns and three subagents, with restarts and a closing tab: each turn that ended with subagents running gets at most one notice, `finished` and "none running" are true, and an ended tab owes nothing. If `onod` misses a stop hook without a gap, the notice waits until the tab ends or `onod` restarts |
| `cancel` | 1,747 | One message and up to four turns, for agents that report `working` before their prompt hook or after it, with Esc, other prompts, late reads and gaps: a message is only ever linked to the turn it started, a cancel stops that turn or nothing, and without a gap or a late read a running message is linked. It leaves out how the link reaches `ono-worker` |
| `holds` | 82 | Up to four holds in one tab, with broken connections: whenever `ono-worker` is connected and has heard everything, it shows the hold there is, or none |
| `closing` | 787,999 | One tab with up to four turns that a person closes, brings back and moves between two Rex sessions, and whose program can end between turns, with late events, `onod` restarts and broken streams: an ended session has no open tab, except one that Rex keeps after its program exited; once `onod` has caught up, it knows where every open tab is and its current turn, and a resting one can take a prompt and has said `ready`; a turn that began in view and was cut off is stranded, and a tab at rest that was watched throughout is not; a program whose exit Rex sent since the last gap is not reported as a closed tab; and a tab that is gone is always noticed. A tab moves again only once `onod` has handled the last move, and what its agent reports during a move counts as lost until `onod` reads it, although Rex lost none. It takes for granted that `onod` waits longer than Rex keeps a tab or takes to move it, that a moving tab arrives within ten seconds in which Rex keeps answering, that it can tell when it has caught up, which is what `seq` is for, and that Rex's status events arrive in order with its others |
| `open_without_answer` | 278,932 | One open whose answer can be lost, while a person renames, moves, closes and brings back its tab, another tab has its label, and `onod` and Rex restart: after `failed` its tab is not there, not even hidden, and none appears later; `onod` follows no other tab and no placeholder; and an outcome never changes. It does not open the second tab itself: `failed` stands for it. It takes for granted the three assumptions named in section 2, that a person who settles an open is right, that Rex names a tab's program correctly and never uses a block id twice, that no line in the file is lost, and that `onod` can tell when a block is gone for good |
| `lost_answers_are_settled` | 6,094 | The same in time and without restarts: every lost answer is settled. That needs a repeated request to be answered at some point, each placeholder to write its id or go away, and `onod` to look at a tab while it is shown, even if a person keeps hiding it |
| `assignment` | 3,621,666 | One conversation with two revisions of the assignment, compactions, clears, lost hooks, lost and late answers, failed attempts, Esc, use in another tab and `onod` restarts: at most fifty confirmed prompts run after the conversation has lost the assignment, however many hooks are lost; none does unless `onod` never heard of a compaction or the prompt's own hook got no answer; and after a hook that got no answer the next prompt has it, unless there was a compaction before that `onod` never heard of. A rewind counts as such a compaction. It leaves out how `agy` finds the assignment in its transcript |
| `a_repeated_start_needs_no_refresh` | 3,579 | The same for Pi and `agy`, whose compactions `onod` always hears of in the end: without a count, at most one confirmed prompt in a row runs without the assignment |
| `placement` | 35 | Ownership and placement change independently; an explicit placement is honored, then the project's default, then its name |

A hundred and forty-nine more each remove one rule, or one assumption about the agents or the person, and must fail in the stated way:

| Rule removed | What breaks |
|---|---|
| `onod` asks Rex when it starts | a block or outcome that happened while `onod` was down is never logged |
| A newer `idle` counts as a turn that ended | an outcome is never logged |
| Starting is `Busy` | a prompt is reported delivered that the agent never took |
| Working and blocked are `Busy` | the same |
| Settle only on `Delivered` | the same |
| `onod` remembers what it delivered | a prompt is received twice |
| A receipt names the session | a signal is settled that the new orchestrator never saw |
| `blocked` is reported | an owed signal is lost |
| A session's events are taken in order | `blocked` arrives after the outcome |
| An orchestrator does not supervise itself | it is prompted about its own turn |
| Dedup by event id | a prompt is received twice |
| A stranded turn signals, even on a normal close | an owed signal is lost |
| Signals are stored before `ended` is shown | a worker is shown as ended with no explanation |
| Coalesce only `blocked` | an outcome is lost |
| Buffer while vacant | an owed signal is lost |
| An ended orchestrator leaves the role vacant | the role names a dead session |
| Compare boot ids | a reboot is reported as a crash |
| `agents_delete` refuses the orchestrator | a delete vacates the role |
| `ended` is final | an ended session comes back |
| A taken prompt keeps the tab until its turn is seen | the next prompt is pasted before the agent starts on it |
| Confirming reads the tab from Rex instead of trusting the last report | the same |
| A newer `idle` proves no turn | the same |
| A person clears only when nothing is about to start (assumed) | the same |
| No agent repeats an old `done` before `working` (assumed) | the same |
| A clear names its attempt | the same |
| `onod` gives up on a half-typed prompt when it restarts | the same |
| Settling alone does not free the tab | a tab is free with our text still in its composer |
| `onod` looks at the composer before a tab frees itself | the same |
| It looks a second time, after a prompt taken just before would show | the next prompt is pasted before the agent starts on the last one |
| A tab that frees itself confirms no message | a message is reported delivered that the agent never took |
| A `read` names its attempt | it frees the tab under a newer attempt, whose prompt then confirms nothing |
| A `resend` counts only for the turns the person was shown | a message is typed again after a turn took it, and nobody knew |
| The receipt keeps its last turn once the tab is free | the same |
| A gap counts as a turn | the same |
| Events up to the read are handled before a tab frees itself | the same |
| A turn frees a held tab | it stays held until a person clears it |
| A `read` frees the tab | the same |
| A `read` that could not free the tab yet survives a restart | the same |
| A clear names the state it was given for | the next prompt is pasted before the agent starts on the last one |
| A prompt taken just before shows before the composer is emptied (assumed) | the same |
| `onod` empties the composer on a clear | a tab is free with our text still in its composer; if it only looks, the tab is never free (two models) |
| It checks that the composer is empty | a tab is free with our text still in its composer |
| `onod` looks before every paste | a person's draft is sent; the paste goes into an open menu (two models) |
| The paste and the first Enter are one write | a turn, a restart or a deadline leaves our text unsent |
| It looks again after a refusal | the message waits although the composer is empty |
| A refusal survives a restart | the same |
| A refusal takes the receipt back | the same |
| A refusal that lasts is shown | an agent that draws its composer differently gets no mail, and nobody knows |
| A failed check before the second Enter is repeated | a pasted prompt is never sent |
| `onod` waits while the agent runs a turn of its own | the same |
| Enter only after a good check | it goes into a dialog |
| Enter only if the row still shows our text | a person's draft is sent |
| A late prompt counts | an attempt stays `unconfirmed` although the agent took it |
| Our text counts behind a draft | the same |
| Every text in a prompt counts | the same, for the second one |
| An opening marker alone is a quote | a message is reported delivered that the agent never took |
| `onod` looks for an earlier taken attempt before a paste | a message that the agent has is typed again |
| A deleted receipt still names its message | the same |
| A late prompt stops the new attempt | the same, with its Enter |
| A hook confirms only its own attempt | a message is reported delivered that the agent never took |
| Every delivery after a final answer is a new attempt | one attempt is taken twice |
| `onod` remembers a taken attempt | the same |
| `onod` reads the tab before it types | text or Enter goes into a dialog |
| A stop names its turn | Esc stops the next turn |
| Events up to the read are handled before Esc | the same |
| Esc only while the agent works | it answers a question |
| A stop is written down before the key | Esc is pressed twice |
| A gap retires the turn's id | Esc stops another turn |
| A lost reply is `uncertain` | the log says that nothing was sent |
| An interrupted turn sets a hold | the next prompt joins the old one |
| The same for one found after a restart | the same |
| Only a person's prompt lifts it | the same |
| A clear names its hold | the same |
| Each hold gets a new id, also after a turn `onod` did not see | the same |
| A hold cancels a delivery that is not pasted yet | the same |
| The hook of a `/clear` excuses no `idle` | the same, if the hook is late and the next turn is interrupted |
| No interruption is hidden by a later turn (assumed) | the same |
| `onod` empties the composer only after its own stop | a person's text is emptied |
| It leaves a tab alone that already had a hold | the same |
| Events up to the read are handled before a paste | the next prompt joins the old one |
| Events up to the read are handled before Ctrl+C | a person's text is emptied |
| Ctrl+C only if no turn has started since | it stops a turn |
| Only a confirmed Esc allows Ctrl+C | it is pressed after an uncertain one |
| A gap ends that permission | it is pressed long after the stop |
| A restart settles owed notices as `unknown` | subagents that still run are called finished |
| An ending tab settles them | a notice never comes |
| A gap makes the count unknown | a turn ends with "none running" while one is |
| The first `working` after a question in a gap is logged | nobody can stop that turn |
| A cancel names the turn that took the message | it stops another turn |
| Another prompt, a gap or a late read ends the search for the turn (three models) | the message is linked to another turn |
| A hold is reported without mail | `ono-web` cannot show it, and no `clear` can name it |
| Lifting a hold is reported | `ono-web` shows a hold that is gone |
| Holds are reported again after a reconnect | a hold stays hidden |
| That report replaces the old ones | `ono-web` shows a hold that is gone |
| A hidden tab is not ended | a session is ended and its tab comes back |
| After a start, `onod` waits for an Undo | the same |
| A tab that comes back is read | `onod` misses a turn |
| A turn open at the close is stranded | nobody hears that it was cut off |
| A tab missing after a gap is stranded | the same, for a turn that started in the gap |
| Closing is a gap even if the tab is back | what the agent did while hidden is lost |
| A reconnect starts a wait too | a tab that is gone stays `closing` forever |
| A return stops the wait | a session is ended and its tab comes back |
| A gap stops the wait | the same |
| The wait ends only once `onod` has caught up | the same |
| A read after a gap counts as the latest report | nothing is ever typed into the tab again |
| A tab that opens again says `ready` | its mail waits although it rests |
| `block_closed` alone does not end a session | a tab moves, and its session is ended while the agent runs |
| Nor does a list that lacks the tab after it | the same |
| The block id names the tab, not the Rex session it is in | the same |
| Nor does an ended process | the same, for a tab that Rex keeps |
| The same | a crash is reported as a closed tab |
| The two-minute wait ends only once `onod` has handled an exit that has come | a crash is reported as a closed tab |
| A tab that arrives ends the ten seconds | a session is ended and its tab comes back |
| They end only once `onod` has caught up | a tab moves, and its session is ended while the agent runs |
| A moving tab arrives within ten seconds in which Rex answers (assumed) | the same |
| An open that got no answer is not `failed` | a second tab opens beside the first |
| It is written down before it is sent | the same, if `onod` restarts |
| Its key is used again, not just its label looked for | the same, if Rex is late or the tab was renamed |
| The placeholder uses the same method | the same, since Rex keeps keys apart by method |
| A tab with the placeholder's name can be the real one | the same |
| A missing tab is not gone | the same, once a person undoes the close |
| A tab that was moved is not gone | the same |
| Only the id in the answer counts, not just any in the file | the same |
| An old key proves nothing | the same |
| A key from before a restart of Rex proves nothing | the same |
| Rex remembers a key for as long as `onod` trusts it (assumed) | the same |
| Rex carries out no request later than that (assumed) | the same |
| An open that Rex answers with an error leaves no agent (assumed) | the same |
| A person who settles an open is right (assumed) | the same |
| A label proves nothing | `onod` follows someone else's tab |
| `onod` checks the program before it follows a tab | it follows a placeholder |
| A prompt without the assignment does not count as one that had it | a prompt runs without the assignment, although no hook was lost |
| Its hook adds the assignment if that was lost | the same |
| Its hook shows that the conversation is another one | the same |
| `onod` forgets at a start hook, before it answers | a prompt without the assignment follows a hook that got no answer |
| An answer from before that proves nothing | the same |
| `onod` forgets when the conversation is used in another tab | a prompt runs without the assignment, although no hook was lost |
| It forgets when a turn is interrupted | the same |
| After fifty prompts without the assignment, one has it | more than fifty in a row run without it |
| Only a confirmed prompt starts the count again | the same |
| Comparing revisions is not enough: most of the rules above at once | a prompt runs without the assignment, although no hook was lost |
| Refiling leaves the tab alone | the tab moves |
| Moving a tab leaves the project alone | the project changes |
| Explicit placement wins | the request is ignored |
| The project's default comes before its name | the default is ignored |

The last twenty-six are witnesses. Twenty show that the case is reached at all: a prompt is typed without the assignment, a tab frees itself while its message still waits for a person, a `read` frees the tab at once, a person is asked again after a `resend`, a `resend` is taken without a `clear`, a late prompt settles a message that waits for a person, a late prompt stops a `resend` that is not typed yet, a request that Rex carries out after `failed` opens nothing, a trusted answer is used after the four minutes, a hidden tab is followed once it is back, a message is cancelled, a second hold is shown, a closed tab comes back, a moved one goes on, an Esc is sent, a notice names an
earlier turn while another runs, a tab `onod` emptied is
prompted again, an orchestrator does end
with mail waiting, a session spawned, readied and then promoted does receive it, and a message that
was given up on and released is delivered after the role comes back. The other six show limits: fifty prompts in a row can run without the assignment, a message can be taken twice if its first prompt comes after the second attempt was entered, one turn can
get two Escs after a gap, and, as section 2 says, a turn can pass unseen while `onod` is down, an agent that has ended can be reported as `failed`,
and an open can be left for a person to settle.

**Not modeled:** that only a turn ending with `done` frees a held tab (in the model any end does, which allows more), the sequence numbers behind `seen` and `last_turn` (only which of the two is newer), a person's `release` with a `seen`, in which order `onod` reads the sessions when it looks for a moved tab, how `onod` tells that a block is gone while it moves between sessions, a tab whose program fails at once, a hidden tab together with a delivery, whether Esc works, a stop together with a delivery, when a hook is answered, explicit supervisors, mailbox limits and ordering, launch prompts, more than one
project or host, questions in Codex, subagents that start others, how a person's prompt hook lifts a hold, the hold together with the delivery states, a dialog that opens between the read and the key, a person's edit that the row with the cursor does not show, a question in the middle of a managed turn and
`blocked` as proof after a gap, a queue of more than two late status events, whether a `submitted` tab
is ever freed, delivery and the mailbox in one model, which tab a hook belongs to, several status records in one tab, a question before the first turn, repeated or faked reports and the extra
signals they cause, failed and interrupted turns as separate outcomes, and time. The models replace a
waiting `blocked` by worker, not by record, and have no `unblocked`.
A turn that blocks twice counts as one event.
Delivery to a session that has ended is never tried, so its error reply is not exercised. The models check these rules, not
the code, and there is no code yet. In Phase 1 models drive it: Spock picks steps, runs them
against the real `onod` delivery code and the real `ono-otp`, and compares what they show after each
(`mode = drive`, see the checklist). That covers the runs it tried, not every run.

### `ono settle`

[`specs/settle.spock`](../../specs/settle.spock) has one prompt in each of two sessions, a person, an agent that also asks `onod` by itself, `ono-web`, a connection that breaks, and workers of three ages.
Eight models with all rules are searched in full, the largest with 1,243,662 states, and nine smaller ones are for the drive. All 44 together take seconds. Eighteen controls drop one rule each, and nine witnesses show that a case is reached.

| Rule | Without it |
|---|---|
| `onod` wants an approval that only an administrator can have written (two models) | an agent settles a prompt |
| The approval is for this attempt and this answer (two models) | an old approval settles the next attempt; an approved `read` becomes a `resend` |
| It is for this message and this session (two models) | `onod` passes on what nobody approved. The worker would refuse it, since an attempt belongs to one message in one session |
| The worker takes an answer for the attempt that it names | an approval is used twice |
| `onod` sends the `seen` of the approval | a turn that came after it is hidden, and the prompt can be typed twice |
| An `mcp` token settles nothing | an agent settles a prompt |
| `ono settle` refuses where `sudo` asks for no password, and before it looks for an approval (two models) | it settles what an agent approved |
| `onod` asks only a worker that knows the question, and forgets that with the connection (two models) | an older worker is asked, and closes the connection |
| `onod` waits for the `hello` | a new worker is called too old |
| A lost connection is neither a yes nor a no (two models) | `ono settle` says something false |
| A question ends with its connection | the next worker is asked, which can be an older one |
| An answer names its question | `ono settle` takes the agent's answer for its own |

A limit that the witnesses show: until an approval is used, an agent can use it. That does what the person decided, and nothing else.

The same file drives the real `ono settle`, `onod` and `ono-worker` (`crates/ono/drive/settle.mjs`). The driver holds every message between `onod` and the worker until the model lets it through.
The administrator is played: no `sudo` runs, and a temporary directory stands for `/etc/ono-sendai`. Nineteen mutants each break one rule in the shipped code.

**Not modeled or not driven:** `sudo` itself and root as the owner of the file, sessions of another host and two prompts in one session (both tested directly), a `hello` of a new worker that comes after two seconds and an answer that takes more than ten (in the model, not in the drive),
and an agent that replaces `onod` or takes its token, which section 6 does not stop.

### What the models check about a rest

[`specs/resting.spock`](../../specs/resting.spock) has one tab with up to four turns and two queued prompts, a person who types, clears and is refused, shells and subagents that end, hooks before and after their records, reads that fail, lost streams and restarts of `onod`.
`resting` is searched in full (384,202 states): nothing is typed into a turn that a hook or Rex has told of, a turn has one prompt, a job that ends is no end of a turn, a stop never reaches the next prompt before its hook, a turn that runs can be stopped once its hook has come or five seconds have passed, no prompt waits for a turn that is over, and once all is heard a worker is `idle` if and only if it can take a prompt.
`queued_prompts_are_delivered` (98,508) shows that a prompt does not wait for shells, and `one_that_was_stuck_is_freed` (1,402) that a newer `onod` frees a worker that an older one took for busy. Twenty-three drop one rule each. "Shells" stands for all three kinds of job there:

| Rule removed | What breaks |
|---|---|
| Shells alone are a rest | a prompt waits until they end |
| A subagent is none | a prompt is typed into a turn |
| Nor is a number of tasks, if one of them is of an unknown kind | the same |
| Its turn is over all the same | Esc stops a person's prompt |
| A `Stop` hook alone is no rest | a prompt is typed into a turn |
| The end of a job puts the rest in doubt | the same |
| Any rest is in doubt if the tab could not be read at the hook | the same |
| That outlives a lost stream | the same |
| The end of a job says why the agent goes on | a prompt that Claude Code keeps ends the running turn |
| A read settles the doubt after five seconds | a prompt waits for ever |
| Five seconds after the agent went on, a prompt no longer ends its turn | a turn ends while it runs, if a hook was lost |
| A prompt ends the turn at rest | two prompts share a turn |
| The end of a job does not | a turn ends while its work goes on |
| A prompt with the ID of the one before is kept | it is linked to a turn that is not its own |
| `continued` is sent | a worker that works is shown as `idle` |
| `ready` is sent again after the end of a turn | a worker that rests is shown as busy |
| The same report is read anew after a restart | a worker that was stuck stays so |
| A stop waits until a hook has said why the agent goes on | Esc stops a prompt that nobody meant |
| It also waits after a hook that came while Rex did not answer | the same |
| The five seconds start anew when the agent goes on | the same |
| Also if only the read after five seconds tells of that | the same |
| Work between the Enter and the hook is remembered | a tab waits for the turn of a refused prompt, and the next turn counts as that prompt's |
| `onod` looks at the tab once for each hook | the same |

Three are witnesses. It takes for granted that the `working` of a prompt and its hook come within five seconds of each other, and both before an `onod` that starts again has read the tab; that the hook of a kept prompt comes after the one of the prompt that runs; that nobody types within five seconds of a hook that was lost; and that no notice of Claude Code's own is refused. Of the hooks, only those of Claude Code's own prompts get lost in it.
`crates/onod/drive/resting.spock` and `packages/ono-otp/drive/resting.spock` replay the halves of `onod` and `ono-otp` against the shipped code. What Claude Code does is tested with the real one in `crates/ono/tests/resting.rs`, on macOS.

## 8. How others draw these lines

Read on 2026-12-22 from each project's documentation, and for Codex from its source.

| | Daemon | Mac app | Who gets a worker's result | How it knows an agent's state |
|---|---|---|---|---|
| **OpenClaw** | One Gateway owns sessions, queues, schedules and channels | A client that can also host the Gateway | The session that asked | It runs most agents itself |
| **Codex** | `app-server`, one process per user; the daemon wrapper is experimental | A client of the same protocol | The client | It is the agent |
| **Claude Code agent teams** | None; experimental | None needed | The lead session | It is the agent |
| **Happy** | A per-user daemon that starts sessions and talks to a relay | Phone and web clients | A person | It wraps the agent |
| **Herdr** | A server that owns the terminals | None needed | Whoever is waiting | Reads the screen; hooks for some agents |
| **Tailscale** | A system extension in the Mac app; `tailscaled` in the CLI-only build | Recommended; the CLI-only build is for unattended machines | | |
| **ono** | `onod` reports and types; `ono-worker` decides | Optional client, later | The project's orchestrator role | The agent's own status reports, and exit codes |

**What they agree on.** The daemon is the product and every interface is a client of it. Installing
as a user LaunchAgent and running without the app are normal.

**OpenClaw has moved the app and daemon boundary more than once.** Its 2026.2.25 documentation says the app "no
longer bundles" the Gateway and expects a separate CLI install. By 2026.7.1 the app installed that
CLI itself. The current app bundles the Gateway again, and still attaches to one the user manages.
We did not find a stated reason. The direction suggests that a separate install was hard on people
who are not developers. Our users already run Rex and coding agents, so a separate `onod` is right
for now. If that changes, the app may offer to install `onod`, which would revisit the first rule in
section 6.

**OpenClaw is one trusted process; we have two.** Its Gateway both runs agents and decides what
happens next, on one machine. Its documentation says approvals reduce accidents and are not a
security boundary, which matches section 6, and it refuses by default when nobody can answer. We split
because the orchestrator and its workers can be on different machines and a project must outlive any
of them. The price is a network between the two halves, which is why receipts, dedup and ordering
exist here at all.

**Nobody else here addresses results to a role.** In OpenClaw a result goes back to the session that
asked, survives a restart and is retried. In Claude Code's agent teams the lead is fixed for its
lifetime and cannot be handed over. The role is what we add, and it has the least prior art, so it is
the part we modeled.

**Two warnings to act on:**

- **Hooks have gaps.** Herdr used hooks for Claude and Codex state, then went back to reading the
  screen in 0.6.7, and for Codex again in 0.9.5. We measured gaps too, and use program status instead.
  Reading the screen has its own cost: Herdr's documentation warns that a mistaken idle state can lead
  automation to type into an approval dialog.
- **Silence needs an answer.** OpenClaw stops counting a run as active after two hours without an end.
  We report a worker that has been silent for 30 minutes, and give the role a timer ([RFD 0005](RFD0005-role-timer-and-silence.md)).

Sources: OpenClaw [Gateway on macOS](https://docs.openclaw.ai/platforms/mac/bundled-gateway)
([2026.2.25](https://cdn.jsdelivr.net/npm/openclaw@2026.2.25/docs/platforms/mac/bundled-gateway.md),
[2026.7.1](https://cdn.jsdelivr.net/npm/openclaw@2026.7.1-2/docs/platforms/mac/bundled-gateway.md)),
[approvals](https://docs.openclaw.ai/tools/exec-approvals),
[announce](https://docs.openclaw.ai/tools/subagents/announce) and
[recovery](https://docs.openclaw.ai/tools/subagents/operations);
[Codex app-server](https://developers.openai.com/codex/app-server) and `codex-rs/app-server-daemon/README.md`
at `4dff574449`; Claude Code [agent teams](https://code.claude.com/docs/en/agent-teams) and
[hooks](https://code.claude.com/docs/en/hooks);
[Happy](https://github.com/slopus/happy/blob/main/docs/cli-architecture.md);
Herdr [agents](https://herdr.dev/docs/agents/) and
[changelog](https://github.com/herdrdev/herdr/blob/master/CHANGELOG.md);
[Tailscale on macOS](https://tailscale.com/kb/1065/macos-variants).

## Drawbacks

- **Rex is required** until a second driver exists, and few multiplexers can have one today.
- **An agent that does not report program status cannot be supported.** All four in scope do.
- **The screen can hold back every delivery.** `onod` types only into a composer that it recognizes as empty, so an agent update that draws it differently stops deliveries to that agent until `onod` is updated. A draft that a person leaves behind stops them for that tab. `ono-web` shows both after a minute.
  Without the look, a delivery during a person's typing spoiled their prompt in 80 of 80 tries, and one into an open `/model` menu changed a default model ([measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md#a-person-who-is-typing)).
- **Typing into a tab can still mix with a person's.** Rex 1.1.0-preview.2 does not say when a person last typed, and cannot check and write in one step. A letter typed between the look and the write is sent with our text, and the delivery counts.
- **No native approval panel or global shortcut.**

## Alternatives

- **A `Detached` state.** It preserves a session id across a closed tab, but every reader then has to
  handle sessions that are neither running nor over, and an orchestrator can hold its role with nobody
  there.
- **A queue in `onod` as well.** Lower latency when the worker is unreachable, at the price of two
  owners for one message, which is one of the problems above.
- **Supervise sessions, not the role.** Simpler links, but each succession has to rewrite all of them
  and anything in flight goes to the old id.

- **Hooks for state, with a spool for when `onod` is down.** The first version of this RFD. It would
  report every turn that ends in a hook, even during a restart, but it misses the endings that have no
  hook at all.

## Decisions

Decided on 2026-12-22:

1. **A normal close in mid-turn signals `failed`**, with the reason `tab closed`.
2. **`ono link` uses `sudo` at first**, on macOS and Linux. An optional signed Mac app may become a
   second way to prove a person asked (section 6).
3. **Computer use, files and terminals stay out of `ono-mcp` for now, and so do timers other than the role's.** Section 5 has the
   rule for adding one.
4. **Agent state comes from Rex's program status events, not from hooks.** This replaces the original
   brief's "hooks and exit codes". The intent stays: the agent declares its state, and nothing is
   guessed from a transcript or the screen. The composer's row is read only as a reason not to type or not to free a tab (decision 7, and section 2, "Writing a prompt").
5. **Only multiplexers that pass on program status are supported.** Rex now; section 2 has the others.
6. **Project context is added by a hook when its revision changes.** The agent is not told to read a
   file every turn (section 2, "Project context").

Decided on 2026-12-23 (section 2, "Writing a prompt"):

7. **`onod` looks at the composer before every paste**, and refuses unless it is clearly empty. `ono-web` shows a refusal after a minute.
8. **The paste and the first Enter are one write.**
9. **Our markers count anywhere in a prompt**, for a letter typed between the look and the write.
10. **No local `ono clear`.** Tabs free themselves, `read` frees them at once, and `ono-web` has the rest.
