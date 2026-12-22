# How each agent reports the end of a turn

Measured on 2026-12-22 with Claude Code 2.1.356, Codex 0.179.0, `agy` 1.6.2, Pi 1.10.0 and Rex 1.0.1
on macOS.

**Result:** hooks miss turn endings in two of the four agents. All four report their state correctly
to the terminal, and Rex passes that on as events.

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
| Permission prompt | `blocked:permission` | `blocked:permission` | `blocked:permission` | no prompts |
| Esc at that prompt | `idle` | `idle` | `idle` | no prompts |
| API error | `error` | `error` | not tested | `error` |

- Repeated reports of one state are common, so only changes count.
- `rex block call -b BLOCK program_status '{}'` returns the current state at any time.
- When the program exits, Rex sends `program_status_removed`, then `child_exited` with the code.

## Typing into an agent

- **Typing right after launch loses the prompt:** 12 of 12 attempts, three per agent.
- **Typing at the first `idle` works** for Claude Code, `agy` and Pi: 9 of 9.
- **Codex ignores Enter for 120 ms after pasted text.** With no pause, 4 of 6 prompts sat unsent in
  the composer. With 150 ms or more, 9 of 9 were sent.
- `working` after Enter proves the agent took the prompt. In the one failure where it was tried, a
  second Enter sent it.

## Isolation

A second server started with `rex server run --listen unix://PATH --state-dir DIR` ran beside the
default one, and none of its sessions appeared in Axo.

## Not covered

Background subagents, compaction, questions other than permissions, a folder-trust prompt at startup,
resumed sessions, `agy`'s status after an API error, and Linux. tmux was not tested as a carrier for
this sequence. Agents ask the terminal whether it supports the sequence and stay silent if it does
not answer.
