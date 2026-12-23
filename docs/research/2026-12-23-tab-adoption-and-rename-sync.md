# Names of tabs, and adopting one

Measured on 2026-12-23 on macOS with private Rex servers, homes and a local model: Rex 1.1.0-preview.2 (`be7e4dfe`, API revisions 0 to 64), Claude Code 2.1.357,
Codex 0.180.0, `agy` 1.6.3 and Pi 1.10.0. For [RFD 0003](../rfds/RFD0003-tab-adoption-and-rename-sync.md).

**Result:** a tab's label and a terminal's title are separate, so nothing a program prints renames a tab. Rex reports each rename, but not who made it. The `revision` in the
answer to `onod`'s own request does tell: the event with that revision is `onod`'s, any other is not. Comparing texts does not.

## Three names

| | Set by | Event |
|---|---|---|
| Window label: the name on the tab | `session.set_window_label`, `rex window rename`, `window_label` in `session.new_window` | `window_label_changed` |
| Block label, `shell` by default | `session.set_block_label` | only `session_view_changed` |
| Terminal title | the program, with OSC 0 or 2 | `block_event` with `title_changed` and the process |

They do not affect each other. A tab opened with `window_label`, a block label and an OSC 0 title kept all three apart, and setting either label later left the other alone.

## Why ono's tabs are called `Window …`

`ono-rex` opens a tab with `session.new_window { session_id, layout, idempotency_key }` (`driver.rs`). The same request gave `Window 7347bf50`, with `shell` as the label of its block. With a label for the block it was `Window 44057916` all the same.
Only `window_label` names the tab. `onod` could not send one, since the host commands `agents_create` and `agents_wake` have no name in them (`worker/wire.rs`). `ono-rex` sets a block label for its placeholders and nothing else, and ignores
`window_label_changed`.

What `session.new_window` does with `window_label`, the same with API revisions 31 and 64:

| | |
|---|---|
| `🧭 vrai-orchestrator` | is the label |
| Empty, or only blanks | the default |
| `null`, a control character, or 129 code points | `bad_request`, and **no tab is opened**. The same `idempotency_key` works afterwards with a good label |
| A second request with the same `idempotency_key` and another label | is answered with the first tab, **which keeps its first label** |
| The same after somebody has renamed the tab | the tab keeps their label |
| `window_label` in `session.new_split` | is ignored without an error. The window keeps its label |

## The window label

- A rename sends `window_label_changed { window_id, label }`, then `session_view_changed { revision }`. **Neither says who did it or what the label was before.** The answer is `{ revision }`.
- The same label again changes nothing: no event, the same revision.
- Rex trims both ends and keeps inner spaces. It refuses control characters (`bad_request`) and more than 128 code points. Zero-width and bidirectional characters stay.
- A blank label brings back the default, `Window ` and the last eight digits of the window's id. The event has that text, so a cleared name can be told only by working out the default.
- A label given to `session.new_window` is there in `window_created`, with no event of its own. That works with API revision 31, which `ono-rex` uses, and with 64. The field is
  `window_label`. `label` is ignored without an error.
- A client has to be attached to the session to rename in it (`conflict`). A closed or hidden window, or the wrong session, is `not_found`.
- `session.attach_all` is enough to get the events, also with API revision 31.

## Whose rename was it?

One client renamed a window as fast as it could, among five labels, while four others did the same:

| | Listening and writing on one connection, API 64 | On two connections, API 31 |
|---|--:|--:|
| Own renames | 3,000 | 3,000 |
| Requests by the others, some for the label it had already | 11,801 | 12,033 |
| The answer's `revision` is that of an event with our label | 2,912 | 3,000 |
| No event, since the label was that already | 88 | not counted apart |
| The `revision` named somebody else's event | 0 | 0 |
| The answer came before its event | 133 | 1,108 |

- In the first run each `window_label_changed` was followed at once by the `session_view_changed` with its revision, 11,877 times: 2,912 of our own and 8,965 of the others. So the pair gives each rename a revision.
- **The text is not enough.** In 458 of the 3,000 an event of somebody else with the same label came in between.
- The answer's `seq` is not enough either. It was that of the event in 321 of 3,000 in the first run and in none in the second.
- 200 renames in a burst gave 200 events. The label at the end was that of the last one.
- 1,000 reads with `session.view` during renames: the label always belonged to the `revision` of the answer. It differed 212 times from the last event up to the answer's `seq`.

## What a window goes through

| | Label |
|---|---|
| Moved to another Rex session | stays, with the same window id. The revision is the new session's |
| Closed with Undo, brought back after 1 and after 150 seconds | stays. `window_created` has it. A rename while hidden is `not_found` |
| Rex restarted with `--restore=true` | stays, with the same window id. The revision jumped from 1,231 to 2,000,000,004 |
| Split | both panes are under the one label |
| The agent's pane is moved to another window | the agent is now under that window's label. Only `session_view_changed` is sent |
| The agent's pane is detached | no window, so no label |

After a lost connection only the label of now can be read, with no time and no author.

**Undo can last ten minutes.** `session.close_window` takes `undoable_for_secs`, up to 600, at API revision 64. A tab came back after 150 seconds, 30 longer than `onod` waits for one
(RFD 0001, "A closed tab can come back"). `undoable: true` is ignored there, and still works at revision 31. What the Rex app sends was not measured.


## A rename whose client is gone

A client sent `session.set_window_label` and dropped its connection at once, without waiting for the answer:

| | |
|---|--:|
| Sent | 300 |
| Carried out all the same | 235 |
| Later than the request by, median and at most | 1.3 ms, 149.2 ms |

With the server stopped (`SIGSTOP`) while the request was in its socket, and the client gone, Rex carried the rename out after a pause of 0.5 seconds. After 5 and 20 seconds it did not. So a lost answer
says nothing about the label, and `lost_labels` is needed. Four minutes are far more than was ever seen.

## Titles

OSC 0 and OSC 2 give `title_changed`, an empty one too. OSC 1, 30 and 1337 give nothing. OSC 9 is a notification, and the `title=` of an OSC 7501 status belongs to that status.
**None of them changed a window's label.**

Each agent was typed into a tab with `/bin/sh -i`, which a person had named `Persons name`:

| | Its titles | Status `app` and process |
|---|---|---|
| Claude Code | `Claude Code`; after `/rename inner-name`, that; empty when it quits | `claude-code`, `claude` |
| Codex | the folder, then **the first prompt** and the folder, with a spinner about every 100 ms; after `/rename`, that name; empty when it quits | `codex`, `codex` |
| `agy` | none. The title in its status record is its **last reply** | `antigravity`, `agy` |
| Pi | `π - work`, which stays after it quits | `pi`, `node` |

The tab stayed `Persons name` throughout, after both `/rename` too. Titles can hold what somebody typed or what the model said.

## An agent in the middle of a turn

While an agent works, its status is `working` with its process, `process` has the shell as `child` and the agent as `foreground`, and the window has its label. So all that adopting needs can be
read during a turn. After the agent quits, the foreground is the shell again. Codex and Pi are started through `mise`, which becomes the agent under the same process id.

## What onod does with such agents today

Read in the code, not measured:

- `onod` gives each agent that it finds a session with an id of its own (`Engine::meet`) and sends its events to `ono-worker`, which answers `not_found`. `onod` then says no more about that session
  on this connection. The events stay on disk and are sent again on the next one.
- `ono-worker` closes a connection on a message of a type that it does not know. `onod` ignores one that it does not know.

## Emoji in `workerd`

With the `workerd` of miniflare 5.20261217.1 and the compatibility date 2026-12-01, `Intl.Segmenter` is there. A family, a flag of a country, the one of England, a heart with a variation selector and an `e` with a combining
accent are one grapheme each. `new RegExp("^\\p{RGI_Emoji}$", "v")` takes the first four and none of a bare heart, a digit and a letter, as in Node.js.

## Checks with this Rex

`cargo test -p ono-rex` (23 tests) and `cargo test -p ono --test by_hand -- --include-ignored` (24 tests, with the four real agents) pass with 1.1.0-preview.2.

## Not tested

The Rex app: a rename by hand there, dragging a pane, and which Undo it asks for. Renames with several people's Rex clients on other machines. Linux.
