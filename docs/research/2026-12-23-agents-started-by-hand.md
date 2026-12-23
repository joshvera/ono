# Agents that a person starts in a shell

Measured on 2026-12-23 on macOS with private Rex servers, homes and a local model: Rex 1.0.1, Claude Code 2.1.357, Codex 0.179.0, `agy` 1.6.3 and Pi 1.10.0,
each typed into a tab that runs `/bin/sh -i`. The tests in `crates/ono/tests/by_hand.rs` and `live.rs` repeat most of it.

**Result:** Rex says which agent runs in a tab and what its process is, so `onod` can find it. But the status alone does not say that the agent still has the keyboard,
and with Codex's shared daemon nothing in a hook says which tab it is about.

## What Rex says

- Each `program_status` record has the program (`claude-code`, `codex`, `antigravity`, `pi`) and the process that owns it. Codex's first one can be
  `startup/hooks`, before there is a main record.
- `process` gives the tab's root, here the shell, and the program in the foreground.

| The agent | Status afterwards | In the foreground |
|---|---|---|
| Claude Code, Codex or Pi quits | gone | the shell |
| `agy` quits with Ctrl+C twice | still `idle` | the shell |
| Claude Code, Codex, `agy` or Pi is killed with `kill -9` at rest | still `idle` | the shell |
| Claude Code is suspended with Ctrl+Z | still `idle` | the shell |

That is so for a status at rest. When a program is killed that last reported `working` or `blocked`, Rex removes the record itself, with the reason `foreground` where a program's own removal has
`clear`. It did that when the shell went on for half a second, and not when the next program reported within 50 ms. `idle`, `done` and `error` stayed
(`rex_removes_the_status_of_a_killed_program_that_was_at_work` in `crates/ono-rex`).

Rex's own removal takes each of the program's records that is `working` or `blocked`, so one with an id that is at rest outlasts the main one. A `clear` without an id takes all of them, in one event
(`a_named_record_at_rest_outlasts_a_main_one_that_rex_removes` in `crates/ono-rex`).

If another agent starts in that shell at once, its first report replaces the one of a killed agent, with its own process as the owner. No `program_status_removed` comes before it. After a clean exit the
removal comes first (`each_report_names_the_process_that_made_it` in `crates/ono-rex`).

A paste on that `idle` runs in the shell. With `onod`'s check for the foreground taken out, it did.

## Codex's shared daemon

The first Codex starts `codex app-server --listen unix://` and an updater, as its own children. This corrects
[an earlier note](2026-12-22-turn-endings.md#codexs-shared-daemon), which saw the daemon only under `launchd`: it goes there when that first Codex ends.

- Hooks of every other tab descend from the first tab too, and have its `REX_BLOCK`.
- Two tabs that were sent the same words differ only in their `session_id`. Nothing names the tab.
- `/new` starts another conversation: `SessionStart` with the source `startup` comes with its first prompt.
- `codex resume <id>` in a second tab gives `SessionStart` with the source `resume` and the old id, also with the first prompt.
- `codex app-server daemon stop` ends the daemon but not the updater.

## Long pastes in Claude Code

What the prompt hook got for a paste, one try each:

| Paste | Prompt |
|---|---|
| 1 to 3 lines, up to about 430 characters | as pasted |
| 4 lines or more, or 900 characters in one line | `\n\n<pasted_content id="b10d">\n` + the paste + `</pasted_content id="b10d">\n` |

A closing tag inside the paste arrives as `<\/pasted_content>`. Every delivery with an assignment is that long, so before the fix none of them was ever confirmed in this
version. Codex, `agy` and Pi give the text as pasted, also with 1500 lines.

## When the text comes back

A prompt of three lines was sent and interrupted with Esc before any output, 32 times on a quiet machine and 32 times with a busy loop on each of its 16 cores. The screen was
captured again and again, and compared with the time of the `idle`:

| Machine | The composer was still empty up to | The text was there at the latest after |
|---|---|---|
| quiet | 84 ms | 192 ms |
| busy | 377 ms | 512 ms |

So `idle` comes first. `onod` used to press Ctrl+C right after it, and in 3 of 5 runs of all live tests at once the model got the stopped prompt together with the next. Twice the delivery was `unconfirmed` for that,
once it still counted as delivered. With the pause it was 0 of 3.

## A hang-up during a turn

After `SIGHUP`, Codex ends with the turn still open. Claude Code takes its status back, and `agy` and Pi go to `idle` first. None says that the turn was completed.

## Codex's questions and subagents

Codex 0.179.0 offers `request_user_input_async` only to its models of 6.2 and later, which also start subagents with another tool, `collaboration.spawn_agent`.
The hooks are the same with the old and the new tools.
Codex does not wait for a subagent's `SubagentStart` hook before it ends its own turn. With that hook slowed by a second and a model that answers at once, `done` came first in 6 of 6
tries, and `onod` counted no subagent. The RFD allows for that: only a subagent that starts before the turn ends is counted.
