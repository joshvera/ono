# Opens without an answer in Rex

Measured on 2026-12-22 with private Rex servers on macOS, for "An open without an answer" in
[RFD 0001](../rfds/RFD0001-ono-sendai-architecture.md). One run each, unless a number is given.

**Result:** a repeated `idempotency_key` gives back the same block, whatever has happened to it since. That tells `onod` which block the open got. It does not
tell whether that block is there, hidden or gone, and it stops working when Rex restarts.

## From the work on PR #17

- **Late requests:** in 366 of 480 tries, six requests each, a tab appeared after `client.list` had shown the client as lost. How late a request can still run is not known.
- **The same key while the first request was on its way:** 180 tries, never two tabs. The first request won in 144 of them.
- A repeated key gives the first block even with another layout or connection. `session.new_split` works like `session.new_window`.
- A tab that opens and closes before `onod` has looked at it breaks its event stream.

## What a repeated key gives

`session.new_window` was sent again with the same key, into another session.

| Since the first request | Answer |
|---|---|
| the tab was closed for good | the same block |
| its program ended | the same block |
| it was closed with Undo: hidden, and later freed | the same block both times |
| it was detached from its window | the same block. `session.view` no longer shows it, `session.list_blocks` does |
| it was moved to another session | the same block, which keeps its id there |
| Rex had refused the first request | a new block, so a refusal does not use up a key |
| the key was used with `session.new_split` instead | a new block, so each method has its own keys |
| Rex restarted, with `--restore=false` | a new block. The old tab is gone |
| Rex restarted, with `--restore=true` | a new block, **although the old tab is back** |

Two calls of `session.create` with the same label make two sessions. With the same key they make one.

`server.status` has an `instance_id`, which changed with each restart.

A tab closed with Undo was freed after 60 seconds, with `block_closed`. One closed for good had it at once.

## A moved tab looks closed

`session.transfer_window` sent `block_closed` in the old session and then `block_created` in the new one, with the same block id. A client attached to all sessions saw both, in
that order. **While a tab moves, it can be in no list.** In 210 of 1,500 moves, `session.list_blocks` of both sessions, asked one after the other, did not have the tab, and `block_created` came
with a higher `seq` than either answer. So `block_closed` and a later list without the tab do not prove that it is gone. Closing the moved tab with Undo then sent no `block_closed`, and it was in no list. So a tab can be hidden although a `block_closed` for it has come.

## How long a key is known

About ten minutes from its first use. Rex documents only "a short time later". Each key was used once and asked for again once, at the given age, on one server:

| Age in seconds | |
|---|---|
| 300, 400, 480, 540, 580 | known |
| 605, 640 | forgotten |

Using a key does not extend its life: the one asked for at 300 seconds was forgotten at 640 as well.

## Which program a tab runs

Asked right after a tab opened, `com.superlogical.terminal.process` named `rex` as its program (150 of 150 tabs). In 100 more tabs it changed to the real
program after 10 or 11 milliseconds, with the same process id. The computer was not under load.

## A program that fails at once

A tab whose program ended with code 3 right away stayed listed. `process` then has no `child`, only `last_exit`.

## Not tested

A tab that was hidden when Rex restarted, a key used by another user, and whether a request can be carried out minutes after its connection was lost.
