# Does a transcript grow during a turn?

`ono-worker` hears nothing between the start and the end of a turn, so a healthy turn of more than 30 minutes is reported as `silent`. This looks for a sign of life that needs no hook for each tool: the time at which the agent's own transcript was last written.

- Date: 2026-12-24, on one Mac (Darwin 27.2.0)
- Claude Code 2.1.358, Codex 0.180.0, `agy` 1.6.4, Pi 1.10.0
- For [RFD 0009](../rfds/RFD0009-transcript-activity.md)

## In short

| | Written during a turn | While one command runs for long | How it is written |
|---|---|---|---|
| Claude Code | yes, with each message and tool call | **nothing** until it ends | appended |
| Codex | yes | a line each time that the command yields to the model (every 30 s in the probe) | appended |
| `agy` | yes, when a step is done | not measured | appended |
| Pi | yes, with each message and tool result | **nothing** until it ends | appended |

**So the time of the last write is a sign of life for all four, and its absence is none of a hang.** A single command of more than 30 minutes still looks like one in Claude Code and Pi.

## A turn with a known shape

Claude Code (`-p`), Codex (`exec`) and Pi (interactive) each ran once in an empty home of its own, without ono's hooks, against a local server that posed as the model. It asked for four commands, of 6, 6, 45 and 6 seconds, and then answered. The size of the transcript was read every 100 ms.

| Seconds into the run at which the file grew | |
|---|---|
| Pi | 1.7, 2.0, 8.1, 14.1, **59.2**, 65.2 |
| Claude Code | 0.7 to 0.9, 7.0, 13.0, **58.1**, 64.1 |
| Codex | 4.4, 4.5, 10.5, 16.6, **46.9**, 53.0 |

Codex returned to the model after 30 of the 45 seconds. The fake model did not wait for the rest.

## Agents at work

For 12 minutes, the transcripts of the agents that were working on this machine were looked at every 250 ms. Only sizes, times and the types of the lines were kept, and no text.

| | Files | Writes | From a line's own time to the write, median | 90% within |
|---|--:|--:|--:|--:|
| Claude Code | 8 | 341 | 0.2 s | 1.6 s |
| Codex | 4 | 284 | 0.1 s | 1.0 s |
| `agy` | 4 | 93 | 3.7 s | 11.6 s |

No file became shorter or was replaced by another. A line of `agy` has the time at which its step began, so its delay includes the step.

## Long turns of the last 14 days

From the times in the transcripts of this machine. A turn is what lies between two prompts (Claude Code, `agy`) or between `task_started` and its end (Codex).

| | Turns | Over 30 min | Of these, with a pause of 30 min or more | Over 2 h | Over 3 h |
|---|--:|--:|--:|--:|--:|
| Claude Code | 2,300 | 135 | 47 | 30 | 14 |
| Codex | 5,246 | 93 | 4 | 13 | 8 |
| `agy` | 2,083 | 39 | 11 | 4 | 3 |

- **Of 267 turns that would have been reported after 30 minutes, 205 never paused for that long.**
- **The other 62 are an upper limit.** The files do not say when the machine slept, when a person had to answer, or that a turn was interrupted. Of the pauses in Claude Code's, 11 of 52 came after a tool call, and four of these were questions to a person. 36 came after a line of type `user`, which is a tool's result, a prompt or an interruption.
- With the transcripts of Claude Code's subagents counted as well, 45 of its turns are left instead of 47. They are files of their own.
- 25 turns took more than 3 hours.

## Not measured

- A turn of more than 30 minutes from start to end while its file was watched. Each part was seen, the whole was not.
- `agy` during a single long command, and Pi with a real model.
- What each program writes while it waits for its provider or tries again.
- Whether a hung program goes on writing.
