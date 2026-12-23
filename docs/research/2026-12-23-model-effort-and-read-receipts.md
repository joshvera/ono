# Model, effort, resting agents and read receipts

Measured on 2026-12-23 for [RFD 0002](../rfds/RFD0002-supervision-and-model-selection.md), on macOS, with private configuration
directories, private Rex servers and a local stand-in for each model service that recorded the requests. No real model answered.
Versions: Claude Code 2.1.357, Codex 0.179.0, `agy` 1.6.3, Pi 1.10.0.

**Results:** all four take a model and an effort at launch, but none refuses a bad effort in an interactive tab. Claude Code and `agy` lose the
effort on resume. Rex keeps Claude Code and `agy` at `working` while a background job runs. A hook in the reader's own tab can show
that an answer arrived, but not that the model saw all of it.

## Model and effort at launch

| | Model | Effort | Levels |
|---|---|---|---|
| Claude Code | `--model` | `--effort` | `low`, `medium`, `high`, `xhigh`, `max` |
| Codex | `--model` | `-c model_reasoning_effort="high"`; `--effort` exits with 2 | from `codex debug models`: `low` to `max` for each listed model, for some also `ultra` or `persistent` |
| `agy` | `--model` | `--effort` | `none`, `low`, `medium`, `high`, `xhigh`, `max`, depending on the model: `gemini-4-neon` has no `max`, `gemini-3-pro` takes no effort |
| Pi | `--model provider/id` | `--thinking` | `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` |

The chosen level was in the recorded request each time, in print mode and in an interactive start: `output_config.effort` (Claude Code),
`reasoning.effort` (Codex), `thinkingLevel` (`agy`), `thinking.budget_tokens` (Pi). Codex marks `-c` as deprecated in its help. It still works.

### Bad values

| | Unknown effort | Unknown model |
|---|---|---|
| Claude Code | a warning, then its default | passed on to the service |
| Codex | passed on to the service, unchecked | a warning, then passed on |
| `agy`, print mode | exits with 1 | exits with 1 |
| `agy`, interactive | a warning, then the model's default | a warning, then the default model |
| Pi | a warning, then its default | exits with 1 (print mode) |

Pi also lowered `max` to the budget of `high` on the test model without a word, and drops thinking on a model that has none.

### Resume without the flags

| | Model | Effort |
|---|---|---|
| Claude Code | kept | **lost**: `low` became `medium` |
| Codex | kept | not settled: it stayed `low`, which is also that model's default |
| `agy` | kept | **lost**: `low` became the default, `high` |
| Pi | kept | kept |

Codex resumed with only an effort went back to the **model** in its configuration file. So pass both on a resume, or neither. Codex 0.180.0 does the same. Its transcript
has the model in a `turn_context` for each turn and in a `thread_settings_applied` for a change. A plain resume goes on with the last one, also if no turn followed the change.
All resumes write to the same file.

`agy` takes a first interactive prompt only through `--prompt-interactive`. A positional one exits with 2.

## An agent that rests while a job runs

Each agent started a shell job in the background, ended its answer and was watched through its `Stop` hook and Rex's status.

| | `Stop` says | Rex's status until the job ends | When the job ends |
|---|---|---|---|
| Claude Code (6 s, three runs; 45 s, one) | `background_tasks` lists the job | `working` | it goes on by itself, then `Stop` with an empty list, then `done` |
| `agy`, normal job (8 s) | `fullyIdle: false` | `working` | the same, then `fullyIdle: true`, `done` |
| `agy`, job marked `IsDaemon` | `fullyIdle: true` | `done` at once | `working` again: a new turn |
| Codex (6 s) | nothing about the job | `done` at once | nothing in the next 12 seconds |

So Claude Code and `agy` already keep one turn open across the wait, since `onod` takes turns from Rex's status. The other side of it: a job
that never ends, such as a development server, keeps the turn open for good.

## Did the reader get the answer?

A stand-in MCP server answered `agents_history` with a marker. A hook that runs after each tool call looked for it.

| | The hook shows the answer |
|---|---|
| Claude Code, `PostToolUse` | yes |
| Codex, `PostToolUse` | yes |
| `agy`, `PostToolUse` | **no**: only the call and the path of the transcript |
| Pi, `tool_result` | yes, twice: for the inner MCP call and for the `codemode` script around it. A script that drops the answer still shows it in the inner event, and the model never gets it. Only the outer one counts. |

### Long answers

The answer was about 490 KB, with a marker at each end.

| | The hook got | The model got |
|---|---|---|
| Claude Code | a stub of 2 KB, no marker | no marker |
| Codex | **everything** | about 12 KB: the start and the end, both markers |
| Pi, outer event | about 40 KB, both markers | the same |

So in Codex, the hook seeing a text does not show that the model got it. Here the end did reach the model, with this one length and the default limits.

## Not measured

- Real models, and whether a service accepts each level for each model.
- Other lengths and limits, and a turn that is stopped between the hook and the next request to the model.
- Whether the hook tells a subagent's tool call from the session's own, in any of the four.
- Agents other than the versions above.
