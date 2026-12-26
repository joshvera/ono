# Claude Code at rest beside its shells

Measured on 2026-12-25 with Claude Code 2.1.358 and Rex on macOS, in a private Rex server, with private homes and a model that ran locally. One run of each case, unless it says otherwise. What `onod` does
about it is in [RFD 0001](../rfds/RFD0001-ono-sendai-architecture.md#a-turn-that-rests-beside-its-jobs), and its model is [`specs/resting.spock`](../../specs/resting.spock).

## What went wrong

A worker had ended its turn and left shells running, such as several `gh run watch`. It sat at an empty prompt, but `ono` showed it as `working`. Its `followUp` prompts stayed `queued` until the last shell had ended, which can take
hours, and after 40 minutes it was reported as `silent`. A prompt typed by hand started at once, and released the queue at its end.

**The cause.** Claude Code keeps its main status record at `working` while a shell of the turn that just ended runs. `onod` ends turns and opens the gate by that record alone, so neither happened. `steer` waits at the same gate and had the
same fault, `turn` was refused as `busy`, and `interrupt` asked for a stop and then waited as well. The record does say more: its `msg` is "1 shell still running". `ono-rex` dropped that field.

## What Claude Code reports

| Case | Main record | Hooks and the rest |
|---|---|---|
| A turn runs | `working`, with no `msg` or with what it does now, in words that the model can choose | |
| The turn is over, and shells that it started run | `working`, `msg` "1 shell still running" or "2 shells still running" | `Stop` lists them as `background_tasks`. Each shell has a `working` record of its own |
| `Stop` hooks have run, but another tool's still decides | `working` as during the turn | so a `Stop` hook does not prove that the turn is over |
| A later turn that started no shell ends | `done`, although the old shell runs | why a prompt by hand released the queue |
| A shell ends at rest | `working` without `msg`, and at the end the count of those left, or `done` | a `<task-notification>` prompt with a `prompt_id` of its own, and `Stop` |
| Only a subagent runs | `working` without `msg` | Claude Code goes on by itself when it ends |
| A shell and a subagent run | the same, until the turn that the subagent's end starts is over. Then "1 shell still running" | |
| The turn fails (429) beside its shell | `error` at once | `StopFailure` |
| Esc during a turn beside a shell | `idle` at once | |
| Esc at rest beside a shell | no change | |
| `/clear` at rest beside a shell | `idle`, with no `working` before it | `SessionStart` with `source: "clear"` |

**A prompt at rest beside a shell** is taken at once. Its `UserPromptSubmit` hook and `working` without `msg` come within about 100 ms of each other, in either order.

**A prompt during a turn**, also one that Claude Code has started by itself, is kept until that turn is over. Its hook comes at once, with the `prompt_id` of the prompt that runs. When it is run, it has a third ID, and no hook says so.

**A prompt that another hook refuses** at rest gives `working`, and `done` about 30 ms later, although the shell runs on. Claude Code does not wait for its other hooks then. With `onod`'s hook delayed by 0, 20 and 300 ms, one run each, `done` came before that hook every time.
The text goes back into the composer. Without a shell the record says `idle` instead of `done`.

## Not measured

- Other words in `msg`, such as those of another language. `onod` then takes the agent for working, as before. Those for monitors, MCP tasks, subagents, workflows and teammates have [a note of their own](2026-12-25-claude-beside-other-jobs.md).
- Other versions of Claude Code, and `agy` with jobs of its own.
- A model that describes a tool call as exactly "1 shell still running". `onod` would take that turn for one at rest.
