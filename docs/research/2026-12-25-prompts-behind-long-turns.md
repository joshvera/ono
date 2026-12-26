# How long do prompts wait behind a turn?

An orchestrator reported that in one night at least eight prompts waited behind one turn of more than seven hours, a review's verdict and a person's sign-off among them, and that nothing told it so. This looks at what `ono-sendai` says of such prompts at `aa634e8`, and after how long a report is worth it.

- Date: 2026-12-25, on one Mac
- For [RFD 0012](../rfds/RFD0012-waiting-prompts.md)

## What is said today

`ono-otp` was driven through that night: a worker in a turn that writes to its transcript, and a prompt every 50 minutes.

| | |
|---|---|
| The answer to `agents_prompt` for an idle worker | `queued`. The prompt is on its way, and the answer does not wait for the tab |
| The answer for a busy worker | `queued`, with the same fields |
| Notices in 7 hours | "nothing heard for 30 minutes", or "still busy after 180 minutes". Neither speaks of a prompt |
| `stuck` ([RFD 0007](../rfds/RFD0007-stuck-prompts.md)) | nothing, on purpose: to wait for a turn is normal |

So the sender cannot tell the two apart, and later only finds out by asking `agents_submission` for each prompt.

## How long turns take

From the times in the transcripts of the last 14 days on this machine. No text was read. A turn is what lies between two prompts (Claude Code) or between `task_started` and its end (Codex), so the numbers are rough: a pause for a person or a machine that slept counts too.

| | Turns | Over 10 min | 15 | 20 | 30 | 60 | 120 | 180 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| Claude Code | 6,942 | 679 | 552 | 460 | 330 | 161 | 57 | 21 |
| Codex | 10,848 | 1,036 | 598 | 419 | 250 | 111 | 42 | 22 |

- **After 20 minutes 95% of the turns are over** (93% and 96%). A prompt that has waited for that long is behind one of the few long turns.
- **Between 15 and 30 minutes the choice changes little:** 6% of the turns are longer than 15 minutes, and 3% longer than 30.
- **30 minutes would add nothing to a silence**, which is reported after 30 minutes itself. A worker that goes on writing is only reported after 3 hours.

## Not measured

- How often a prompt is sent to a busy worker, and so how many notices there will be.
- Why the turn of that night took so long.
