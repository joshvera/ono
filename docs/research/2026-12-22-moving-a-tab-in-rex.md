# Moving a tab in Rex

Measured on 2026-12-22 with private Rex servers on macOS, for "A closed tab can come back" in
[RFD 0001](../rfds/RFD0001-ono-sendai-architecture.md). Tabs were moved with `session.transfer_window`.

**Result:** a moved tab keeps its block id, its program and its status, but its old session reports it as closed. Neither `block_closed` nor a list of all sessions
tells a moved tab from a closed one, nor does the end of its process. What follows `block_closed` does: a moved tab gets `block_created` within a fraction of a second.

`onod` gets this wrong today: with the code of PR #17, whose lines for this event are the same as on `main`, it stored the session as `ended` with the reason `normal` while the agent ran on
(three of three runs, by the author of that PR).

## Events of a move

A client attached to all sessions saw, in this order:

1. In the old session: `window_closed`, `session_view_changed`, `block_closed`.
2. In the new one: usually a `block_event` such as the current status, then `block_created`, `block_owner_changed` with the reason `create`, `window_created`, `session_view_changed`.

`block_closed` holds only the block id, in a move as in a real close. Afterwards the old place answers `not found`, and the new one gives the status.

**No status report was lost** in 300 moves of a tab that switched between `working` and `done` every 20 milliseconds. Rex sent the last record once more in 299 of them, with its old
time and before `block_created`.

## A list can miss the tab

One client moved a tab back and forth 7,082 times in 40 seconds. Four others kept listing the blocks of both sessions, and compared the `seq` of each answer with the events:

| | |
|---|--:|
| Lists of both sessions | 298,827 |
| at least one answer fell between `block_closed` and `block_created` | 23,302 |
| the tab was in neither | 7,629 |
| of these, `block_closed` was the last event at both answers | 92 |
| the tab was in both | 6,573 |

## How long a move takes

While six clients kept opening and closing tabs with much output, a tab was moved 3,297 times. Between `block_closed` and `block_created` a client saw a median of 0.4 milliseconds, 1.3 at the
99th percentile, and 85 at most.

## A tab whose program has ended

A program ended with code 3 at once, and Rex kept its tab. Moving that tab sent `block_closed` and then `block_created`, as for any other. It was then in the new session,
with the same `last_exit`. So a tab can move although its process has ended.

## When the process ends

| How the tab was closed | Its process |
|---|---|
| `block.close`, 66 tabs, six of them ignoring hangup or hangup and terminate | had ended when Rex answered |
| with Undo, then freed by Rex after a minute, 12 tabs, six ignoring both | still ran at `block_closed`, and ended 0.1 to 1.4 seconds later |

## Hidden tabs

Rex did not move a tab that was hidden for Undo: `session.transfer_window` answered `not_found` for its window, three of three times. When a tab was moved and then hidden at once, also three
times, `block_created` still followed `block_closed`. So `block_closed` was never the last event about a hidden tab.

## Detaching

`session.detach_block` sent `window_closed` and `session_view_changed`, but no `block_closed`. The tab's status could still be read.

## Not tested

Moving a tab by hand in the app, and a real agent.
