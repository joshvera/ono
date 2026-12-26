# Claude Code at rest beside other jobs

Measured on 2026-12-25 with Claude Code 2.1.358 and Rex on macOS, in a private Rex server, with private homes and a model that ran locally. One run of each case. This goes on from [the note about shells](2026-12-25-claude-beside-its-shells.md).
What `onod` does about it is in [RFD 0001](../rfds/RFD0001-ono-sendai-architecture.md#a-turn-that-rests-beside-its-jobs), and its model is [`specs/resting.spock`](../../specs/resting.spock).

## What went wrong

A tab showed "N background tasks still running" at an empty prompt. `onod` knew only the words for shells, so the agent stayed `working` and its prompts waited.

**The answer.** Beside shells, monitors and MCP tasks the turn is really over, and a prompt is taken at once. Beside a subagent, a workflow or a teammate at work it is not, and Claude Code never says that anything is "still running" then.

## What the main record says once the model has stopped

Its state is `working` in every row but the one with `done`.

| Still at work | `msg` |
|---|---|
| 1 or 2 monitors (the `Monitor` tool) | "1 monitor still running", "2 monitors still running" |
| Shells and monitors | "1 shell, 1 monitor still running", "2 shells, 1 monitor still running" and so on, shells first |
| 1 or 2 MCP calls that went to the background | "1 MCP task still running", "2 MCP tasks still running" |
| MCP tasks with shells, monitors or both | "2 background tasks still running", "3 background tasks still running". The kinds are not named |
| A subagent, a workflow or a teammate, alone or with any of the above | none, until it has ended and the turn that this starts is over. The screen says "Waiting for 1 background agent to finish" or the like |
| A teammate that is idle | `done`, or the words for the other jobs. It is not counted |
| Jobs of a subagent that has ended its own turn | they are counted like the main agent's. When one ends and the subagent goes on, `msg` is gone at once |

"With any of the above" was tried for a subagent beside a shell, a monitor, an MCP task, and an MCP task with a shell, for a workflow beside a shell and a monitor, and for a teammate beside a shell. It also held for a subagent from an earlier turn, one that another subagent had started, one that was sent to the background with
ctrl+b, and one that its own shell had woken.

An MCP call goes to the background by itself after a time that `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS` sets.

## A prompt, Esc and the end of a job

- **A prompt at rest** beside a monitor, a monitor and a shell, an MCP task, an MCP task and a shell, or all three is taken at once. It has a `UserPromptSubmit` hook with a `prompt_id` of its own, and `working` without `msg`. The jobs run on.
- **After that turn** Claude Code still counts monitors and MCP tasks of earlier turns, but not shells. Beside a shell and a monitor the record then says "1 monitor still running". The line on the screen goes on counting both.
- **News of a monitor, or the result of an MCP task,** is a `<task-notification>` prompt with a `prompt_id` of its own. The record says `working` without `msg`, and at the end the new count or `done`. Shells do the same.
- **Esc at rest** changes nothing, and `/clear` gives `idle` at once.

## Records of the tasks

Each task at work has a record of its own in Rex, with an ID that begins with a letter for its kind. In every case it was there before the main record spoke of a rest.

| Task | ID |
|---|---|
| shell, monitor | `b` and 8 more characters |
| MCP task | `k` and 8 |
| subagent | `a` and 16 |
| workflow | `w` and 8 |
| teammate | `t` and 8 |

The `Stop` hook names the kinds as well, as `shell`, `monitor`, `MCP task`, `subagent`, `workflow` or `teammate` in `background_tasks`. It comes 20 to 60 ms before the main record, and does not prove that the turn is over.

**One gap was seen.** The main agent sent an idle teammate a message and came to rest beside a shell. For about 280 ms the record said "1 shell still running", until the teammate had begun to work and the words were gone. In a second run it said so for about a second, until the teammate's result was back, and no record for the teammate appeared. A prompt that is typed in that time starts a turn of its own while the teammate works.

## Not measured

- Which jobs the tab had where this was first seen. Of all cases here, only MCP tasks together with shells or monitors gave those words.
- Subagents and workflows in the cloud, watchers of artifact comments, and tasks that tidy the memory. The program has names for these, but they need an account or could not be started here.
- An MCP task that asks a question.
- Other versions of Claude Code, and other languages. Words that `onod` does not know mean that the agent works.
