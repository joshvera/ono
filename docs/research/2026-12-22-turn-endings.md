# How each agent reports the end of a turn

Measured on 2026-12-22 with Claude Code 2.1.356, Codex 0.179.0, `agy` 1.6.2, Pi 1.10.0 and Rex 1.0.1
on macOS.

**Result:** hooks miss turn endings in two of the four agents. In every case tested, all four
reported their state correctly to the terminal, and Rex passes that on as events.

## Method

Claude Code, Codex and Pi ran against a fake local model server that could finish, hang, fail or ask
for a tool, with their own configuration directories. `agy` used its real service through a proxy that
could be cut. Hooks were first recorded in tmux, then the same agents ran inside a second, isolated
Rex server. Most cases ran once or twice, so this shows what happens, not how reliably.

## Hooks

| How the turn ended | Claude Code | Codex | `agy` | Pi (extension) |
|---|---|---|---|---|
| Finished | `Stop` | `Stop` | `Stop` | `agent_settled` |
| Esc while replying | `Interrupt` | `Interrupt` | **nothing** | `agent_settled`, aborted |
| Esc while a tool runs | `Interrupt` | `Interrupt` | **nothing** | `agent_settled`, aborted |
| Esc at a permission prompt | `Interrupt` | `Interrupt` | **nothing** | no prompts |
| Chose No | `Interrupt` | `Interrupt` | not tested | no prompts |
| API error or lost connection | `StopFailure` | **nothing** | `Stop`, reason `ERROR` | `agent_settled`, error |

Codex's source agrees: hooks run on completion and interrupt, not on error. In both gaps a design
built on hooks alone would show the session as working forever. `agy`'s transcript has no mark for an
interrupted reply either.

## Program status (OSC 7501)

This is a [published escape sequence](https://www.superlogical.com/rex/docs/build/program-status) with
which a program tells its terminal what it is doing. Rex turns each report into a
`program_status_changed` event with the state, the kind of block and the reporting process id.

| | Claude Code | Codex | `agy` | Pi |
|---|---|---|---|---|
| Started, no prompt yet | `idle` | `idle` | `idle` | `idle` |
| Finished | `working`, `done` | `working`, `done` | `working`, `done` | `working`, `done` |
| Esc while replying | `idle` | `idle` | `idle` | `idle` |
| Question at startup | `blocked:permission` | `blocked:permission` on record `startup/hooks` | `blocked:auth`, then `blocked:permission` | `blocked:permission` |
| Permission prompt | `blocked:permission` | `blocked:permission` | `blocked:permission` | no prompts |
| Esc at that prompt | `idle` | `idle` | `idle` | no prompts |
| API error | `error` | `error` | not tested | `error` |

- Repeated reports of one state are common, so only changes count. A repeat has a new `updated_at`, so
  after a gap it cannot be told from a new turn with the same outcome.
- `done` stayed `done` for 8 seconds in an untouched tab. Typing one letter turned it into `idle` in
  Codex and `agy`, and changed nothing in Claude Code and Pi.
- The startup questions were folder trust in Claude Code, `agy` and Pi, and hook review in Codex. Codex
  uses a separate record there and leaves the main one empty.
- Rex names the tab's foreground program as the owner of a report. A child process that printed a
  report was recorded under its parent, so the owner does not prove who wrote it.
- `rex block call -b BLOCK program_status '{}'` returns the current state at any time.
- When the program exits, `child_exited` with the code follows its last report. A leftover `working`
  report is first cleared with `program_status_removed`; `done` is not.

## Typing into an agent

- **Typing right after launch loses the prompt:** 12 of 12 attempts, three per agent.
- **Typing at the first `idle` works** for Claude Code, `agy` and Pi: 9 of 9.
- **Codex ignores Enter for 120 ms after pasted text.** With no pause, 4 of 6 prompts sat unsent in
  the composer. With 150 ms or more, 9 of 9 were sent.
- `working` after Enter proves the agent took the prompt. In the one failure where it was tried, a
  second Enter sent it.

## Codex's shared daemon

The measurements above ran Codex with `--no-daemon`. By default its tabs run their turns in one
background process, so this was repeated in both modes, with two tabs sent the same words each time:

| | `--no-daemon` | Shared daemon |
|---|---|---|
| Parent of the hook | the tab's own `codex` | the daemon, under `launchd` |
| The tab's environment in the hook | yes | none, not even `REX_BLOCK` |
| Status after a finished turn | `done`, on the right tab | `done`, on the right tab |
| Text returned by `UserPromptSubmit` | reached the model | reached the model |

- Later measurements show more: the daemon starts as a child of the first tab's Codex, with that tab's environment, and is under
  `launchd` only once that has ended ([agents started by hand](2026-12-23-agents-started-by-hand.md#codexs-shared-daemon)).
- Only a finished turn was tried in daemon mode, not an error, an interrupt or a permission prompt.
- Codex can leave the daemon out by itself. Started with `-s`, `-a` and
  `--dangerously-bypass-hook-trust`, it ran the turn in the tab although the daemon was up. Which of the
  three causes that was not checked, so `--no-daemon` should be passed explicitly.

## Isolation

A second server started with `rex server run --listen unix://PATH --state-dir DIR` ran beside the
default one, and none of its sessions appeared in Axo.

## Not covered

Background subagents, compaction, questions other than permissions,
resumed sessions, `agy`'s status after an API error, and Linux. No multiplexer but Rex was tested as a carrier for
this sequence; what others document is in RFD 0001, section 2. Agents ask the terminal whether it supports the sequence and stay silent if it does
not answer.

## Emptying Claude Code's composer

Claude Code 2.1.356 in a tab of an isolated Rex server, with its own `CLAUDE_CONFIG_DIR` and a local fake model
that never answers. A prompt of three lines was sent, interrupted with Esc after two seconds, and followed by a key
and a second prompt. The `UserPromptSubmit` hook recorded what was really sent.

| Key after Esc | Composer | Second prompt sent |
|---|---|---|
| none | all three lines | joined to the old text |
| Ctrl+U | the last line gone | joined to the rest |
| Ctrl+U four times | the first line left | joined to it |
| Ctrl+C once (2 runs) | empty | alone |
| Esc twice | empty | alone |

- **On an empty composer**, one Ctrl+C or Ctrl+U changes nothing that shows. Esc twice opens the Rewind menu, so it is not safe.
- A prompt pasted 50 ms after the Ctrl+C was sent alone.
- **Up brings the emptied text back**, both a restored prompt and a draft.
- If a draft was typed during the turn, Esc leaves the draft and the old prompt does not come back.
- After some output, or while a tool ran, Esc left the composer empty.
- Codex 0.179.0 and Pi 1.10.0 left it empty in the same test, one run each. A later probe with more runs agrees, and found the same for `agy`.

Each case ran once unless noted.

## `/clear` in Claude Code

Claude Code 2.1.356 on macOS, with a mock model server and its own configuration, in a separate Rex server. The `SessionStart` hook slept for
four seconds when its source was `clear`. One run each.

| What | Status reports | Hooks |
|---|---|---|
| `/clear` after a finished turn | `done`, then `idle`. No `working`. | `SessionStart` (`clear`), new conversation id |
| `/clear` in a new conversation | none | the same |
| `/clear` during a turn, before output or during a tool call | none; it waits in the queue | none |
| A prompt 0.4 s after `/clear` | `working` at once, while the `clear` hook still runs | `UserPromptSubmit` only after the `clear` hook has ended |
| The same, then Esc 0.5 s later | `working`, `idle`. The prompt is back in the composer. | the `clear` hook still runs for over three seconds; no `UserPromptSubmit` |
| Esc before output, then typing `/clear` | `working` | The returned text and `/clear` are sent together as one prompt. |

So the hook does not say which `idle` belongs to it. Not measured: sending the queued `/clear` at once with Ctrl+Enter, and what the queue does when the
turn is interrupted.
