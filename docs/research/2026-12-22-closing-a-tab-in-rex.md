# Closing a tab in the Rex app

Measured on 2026-12-22 with Rex 1.0.2-preview.1 on macOS, in a throwaway session. Answers the ⌘W question that the
[Phase 0 probes](2026-12-22-phase0-harness-probes.md) left open.

**Result:** ⌘W ends in `block_closed` with no `child_exited`, like `rex block close`. But Rex first keeps the program running,
hidden, for about a minute, so that the person can undo the close. In that time `onod` can neither see nor read the tab.

## ⌘W

A small program reported `working` and then waited. ⌘W was sent as a key press through macOS accessibility, after a test letter
had shown that the tab had the keyboard.

1. Rex asked "Did you mean to close this tab?", saying that the program was still working, with **Cancel** and **Close Tab**. Until then, no event.
2. After **Close Tab**: `window_closed`, `active_window_changed`. The tab was gone from `rex block ls`, and its process still ran.
3. Within a minute or so: `block_closed`, and the process had ended. There was no `child_exited`.

## While the tab is hidden

Rex documents this for `session.close_window`, `block.close` and `session.destroy` with `undoable: true`: it keeps the blocks running "for
about a minute" and sends `block_closed` once it frees them. If the client that closed them leaves the session, it frees them
at once. The cases below used that call from a script, one run each.

| What | Seen from outside |
|---|---|
| The tab | in neither `rex block ls` nor `session.list_blocks`; `program_status` fails with `not found` |
| The program reported `done`, then `working` | no event, then or later |
| The program exited with code 7 | no `child_exited`; `client.undo_close` then failed with `nothing to undo`; `block_closed` came at about the time the script left |
| `client.undo_close` after 18 seconds | `window_created` with the old window id; the same block id; the last status, with the time it was reported, can be read again |

## Which events tell of it

Also with that call, in throwaway sessions:

| What | Events |
|---|---|
| A tab closes | `window_closed`, `session_view_changed` |
| It comes back | `window_created`, `block_owner_changed` with the reason `take`, `session_view_changed` |
| A pane of a split closes | only `session_view_changed` |
| It comes back | `session_view_changed` and `block_owner_changed` with the reason `take`, even if the same client owned it before |
| A session closes and comes back | `session_destroyed`, then `session_created` with the same id |

`session_view_changed` carries a revision, the same that `session.view` returns. It also comes with a change of focus.

Rex documents a stronger way to tell that a stream has caught up, for `session.attach` and `session.attach_all`: events arrive in order, their
`seq` has no gaps, and the answer has the `seq` that its snapshot includes. A connection that falls more than 8 MiB behind is
closed, so no event is skipped. This was read, not measured: the `rex` CLI does not show `seq`.

`rex api describe session.close_window` and `client.undo_close` have the details.

## Not covered

Real agents, closing a split pane or a session by hand in the app, quitting the app, the exact time Rex keeps a tab, and whether hooks
from a hidden tab still arrive.
