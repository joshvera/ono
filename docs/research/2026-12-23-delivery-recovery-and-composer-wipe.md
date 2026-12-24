# Recovering a delivery and emptying a composer

Measured on 2026-12-23 for the delivery rules of [RFD 0001](../rfds/RFD0001-ono-sendai-architecture.md#writing-a-prompt), on macOS, with private
Rex servers and homes and a local stand-in for each model service. No real model answered. Versions: Rex 1.1.0-preview.2, Claude Code 2.1.357,
Codex 0.180.0, `agy` 1.6.3, Pi 1.10.0.

**Results**

- **One set of keys empties the composer of all four agents** and can neither quit the agent, nor stop a turn, nor send anything: Ctrl+K 64 times, Ctrl+U 64 times, Backspace, in
  one write, repeated until the cursor's row is empty. 189 of 192 drafts were gone and the next prompt was clean. The other 3 did not pass the check, so `onod` would have kept the tab closed.
- **In `agy`, Ctrl+C does not empty the composer.** Esc twice does, but it stops a running turn, and on an empty composer it kept the next prompt from being sent.
- **Pasted text can wait.** It was still there and arrived whole after a minute, and after a turn that the agent had started by itself.
- **The prompt in a hook is not the text that was pasted.** Tabs, line endings, control characters and trailing spaces change. A marker on each side of the text survived every time.
- **`!` in the composer is dangerous.** Except in Pi, a prompt pasted behind it runs as a shell command.
- **Rex 1.1.0-preview.2 does not say that a person is typing.** It keeps the time of the last input for itself. But one look at the composer before the paste avoids the collision: 80 of 80
  deliveries during a person's typing left both texts whole, against 0 of 80 as `onod` types today ([below](#a-person-who-is-typing)).

## The four causes

The report on deliveries that ended as `unconfirmed` names four. The model of the fixes is [`specs/delivery.spock`](../../specs/delivery.spock).

| | Cause | What was measured for it |
|---|---|---|
| RC1 | One check before an Enter fails, or the agent starts a turn of its own, and `onod` gives up at once | how long text can wait, how long reads take |
| RC2 | The prompt hook comes after `onod` gave up, and is ignored | nothing here: it is a rule in `onod`, checked in the model |
| RC3 | A person's `clear` frees the tab, but the text is still in the composer and joins the next one | how to empty it, and how to see that it is empty |
| RC4 | The marker counts only at the very start of the prompt | what a hook shows of a paste that joined other text |

## Emptying the composer

### One key

What was in the next prompt decided, not the screen. 13 kinds of draft, one try each:

| | Claude Code | Codex | `agy` | Pi |
|---|---|---|---|---|
| Ctrl+C once | emptied, but shell mode stays on | emptied; **quits if the composer was empty** | **not emptied**, only "press ctrl+c again to exit" | emptied |
| Ctrl+U, or Ctrl+A and Ctrl+K | the current line only | the same | the same | the same |
| Esc once | mostly nothing | mostly nothing | mostly nothing | mostly nothing |
| Ctrl+C during a turn | **stops the turn** | not tried on its own | **stops the turn** | the turn goes on |

Esc twice in `agy` emptied ordinary drafts when the presses were 82 to 281 ms apart, with a few misses, and not at 450 ms or more. An open popup for `/` or `@` takes one of the two. On an empty composer
with some history, the next prompt was not sent. In Pi, Esc twice on an empty composer opens the session tree.

### Recipes for one agent

20 kinds of draft: empty, with and without history, one and several lines, the cursor inside a word, pastes of 3 to 1500 lines, several pastes, an open popup, shell mode.

| | Clean next prompt | Also |
|---|--:|---|
| Claude Code: Ctrl+C, Backspace | 60 of 60 | stops a running turn |
| Codex: `x` and Ctrl+C in one write | 60 of 60 | never quit, because of the `x` |
| `agy`: Space, Esc, Esc in one write | 60 of 60 | stops a running turn |
| Pi: Ctrl+C, Backspace | 40 of 40 | |

### One recipe for all

Ctrl+K × 64, Ctrl+U × 64 and Backspace as key events in one `input` call. Then read the composer until it is empty twice, 120 ms apart, for up to 2.5 seconds. If it is not, start again, up to
12 rounds. 16 kinds of draft, three times each:

| | Seen as empty | Of those, next prompt clean | Rounds and time |
|---|--:|--:|---|
| Claude Code | 48 of 48 | 48 | 1, in 0.7 to 2.2 s; two stacked pastes needed 2, in 4.2 to 5.0 s |
| Codex | 45 of 48 | 45 | 1; 41 lines needed 2 (5.3 s), 82 lines 3 (8.6 s) |
| `agy` | 48 of 48 | 48 | 1 |
| Pi | 48 of 48 | 48 | 1 |

The 3 failures were Codex with a paste of 450 lines that it does not fold. Twelve rounds do not get through it, the row never read as empty, and the next prompt did join the rest.

Claude Code had its suggestions switched off in that run. With them on, and the check described next, 11 kinds of draft were emptied three times each in all four agents: 132 of 132 seen as empty and clean, in one round,
but for 3 in Codex that needed two.

**Codex can be slow to show the next prompt after that.** It works through the keys in order, so a paste and Enter right behind them waits its turn. In a busy run, 11 of 280 such prompts were not taken within 5 seconds, all of them after two rounds. They were late, not lost: without a second Enter, all of another 395 arrived by themselves.
The slowest took 4.8 seconds, and one round never more than 2.5. Meanwhile the composer shows as empty, so `onod` presses nothing and waits.

- These keys only delete. Sent during a turn, with and without a draft, they left it running in all four (one try each).
- **They have to be key events.** Claude Code ignores the same bytes sent as text, and with 1024 of each as bytes, Codex and `agy` often did not send the next prompt. `agy` needs about 1 second for 128 of each, and 6 to 7 seconds for 1024.
- Backspace at the end leaves shell mode.

### Seeing that it is empty

`format` with `"format": "vt"`, `extra_style` and `extra_cursor` gives the screen, its styles and the cursor in one answer. The row with the cursor has to hold only the agent's own sign, or that sign and **dim** text with the cursor at its start:

| | Sign | Dim text in an empty composer |
|---|---|---|
| Claude Code | `❯`, between two rules | `Try "how do I log an error?"` at the start; a suggested next prompt after a turn or two. The first letter is under the cursor and was not dim in 2.1.357. In the light themes **gray and not dim**, see [below](#the-suggestion-of-claude-code) |
| Codex | `›` | `Ask Codex to do anything` |
| `agy` | `>`, between two rules | its mode, such as `Auto mode: edits & safe commands auto-approved (shift+tab to cycle)`. **Not dim**, see [below](#the-hint-of-agy) |
| Pi | none, between two rules | none seen |

- **Plain text is not enough.** Without the styles, Claude Code's suggestion looks like a draft, and a tab would never count as empty.
- 280 readings, 70 for each agent, were all right: at the start, after one to three turns, with 11 kinds of draft, and after emptying. One draft had the very words of a suggestion.
- A draft of nothing but spaces counts as empty in Claude Code, `agy` and Pi, which does no harm.

#### The hint of `agy`

Added after `onod` refused three idle tabs of `agy` 1.6.3, whose hint the readings above had missed. Read again with the same call, in a private Rex server.

- **When:** from the start or a change of mode until someone types, so also after a turn that came from `--prompt-interactive`. The default mode has none. The program has three:
  `Auto mode: …`, `Accept-edits mode: …` and `Plan mode: …`. In a narrow tab `agy` cuts the end off and writes `...`.
- **Style:** never dim, but one colour for the whole hint, with the cursor on its first letter. The colour depends on the scheme: `38;5;8` in `terminal`,
  `38;2;131;148;150` in `solarized dark`. It is the colour of the rules only in `terminal`.
- **Typed text has no colour,** also with the very words of the hint. A known command such as `/help` is the exception: it has the colour of the `>`. So a colour alone does not make a hint.
- **With `NO_COLOR`** the hint and the same words typed look alike. `onod` then takes the hint for a draft and refuses.

So the hint counts as empty if it reads `<name> mode: …`, all in one colour that is not the colour of the `>`. All 39 screens, from the nine schemes, 16 colours,
`NO_COLOR`, after a turn and in Auto mode, read as they should: the hint, `/help` and typed words, the last two with the cursor at the start.

#### The suggestion of Claude Code

Added on 2026-12-24, after `onod` refused an idle tab that showed `❯ check CI on PR #139`. The readings above had missed the light themes. Read again with the same call from Claude Code 2.1.358, in a private Rex server, with real models.

| Theme | True colour | 256 colours |
|---|---|---|
| `dark`, `dark-daltonized`, `dark-ansi` | dim, no colour | the same |
| `light`, `light-daltonized` | `38;2;95;95;95`, not dim | `38;5;240`, not dim |
| `light-ansi` | `38;5;8`, not dim | the same |

- **The whole suggestion has that one style,** in 2.1.358 with its first letter too, also after a report that the terminal has the focus. The cursor is on that letter. If a light theme drew it in another style, `onod` would refuse. The hint at the start, `Try "…"`, looks the same. In 24 columns its end is cut off, and it stays one row.
- **Typed text has no colour,** also with the words of a suggestion, and also after Tab or → has accepted one. A known command is blue, and keywords such as `ultrathink` have bright colours. Nothing typed was gray.
- **Deleting does not remove a suggestion,** since there is no text. A paste replaces it, and only the paste is sent (2 of 2).
- **In the `!` mode it stays,** but the sign is `!`, so the row does not count as empty.
- **With `NO_COLOR`** it looks like typed text. `onod` then takes it for a draft and refuses.

So a suggestion counts as empty if all of it is dim, or all of it has one of these three grays. A theme of a person's own with another gray is refused.

**That row alone is not enough.** A draft of several lines can have the cursor on an empty first row. Four kinds were tried in each agent: text one row below, text twelve rows below, empty rows only, and spaces, the last with the cursor at the end and at the start.

- **Codex:** the row alone read as empty in 15 of 15. It draws no rules, but shows its dim placeholder only when the whole composer is empty. A bare `›` therefore means a draft.
- **Claude Code, `agy` and Pi:** never for a draft with more than one row, because the check wanted a rule right above and right below that row.

So the check is for the whole composer:

| | Empty means |
|---|---|
| Claude Code, `agy`, Pi | exactly one row between the two rules, and that row is empty as above |
| Codex | `›` with the dim placeholder, never a bare `›`, and a blank row below |

With it, none of 96 such drafts in the four agents read as empty, except those of spaces only. Emptying worked for all of them, 24 of 24 for each agent, and an open `/model` menu was refused in all four. The 280 readings and 132 emptied drafts above were run again with this check, with the same result.

## How long pasted text can wait

- Enter 200 ms (three times), 1, 5, 15 and 60 seconds after the paste: the text arrived whole in all four.
- Pasted during a turn, with Enter once the agent rested: whole, 4 of 4 for each agent.
- When Claude Code started a turn of its own for a finished background task 3 to 4 seconds after the paste, that turn did not take the text. Enter at the next rest sent it whole, 5 of 5.
- The row with the cursor was the same before and after such a wait, and different after one typed letter (2 of 2 each). So it can show that a person has changed the text, if they did so in that row.
- Enter on an empty composer at rest does nothing in any of the four (one try each).
- **Paste and Enter in one `input` call:** whole in 96 of 96, 24 for each agent, with 1 to 1500 lines. The 200 ms pause exists because Codex ignored an Enter just after a paste. Here it did not.

### What an unsent delivery looks like

If the Enter is swallowed, `onod` has to know its own text on the screen before it presses the second one. Each agent got 15 unsent deliveries of 1, 3, 12, 40 and 450 lines, between two markers with ids of real length, in a terminal of 80 columns.
Left of the cursor there was always one of these, one and five seconds later (60 of 60):

| | The end of the closing marker | A sign for the paste |
|---|---|---|
| Claude Code | 1 line | 3 or more: `[Pasted text #1 +4 lines]` |
| Codex | 1 to 12 lines | 40 or more: `[Pasted Content 1092 chars]` |
| `agy` | 1 and 3 lines | 12 or more: `[Pasted text #1 +14 lines]` |
| Pi | 1 and 3 lines | 12 or more: `[paste #1 +14 lines]` |

After four more typed characters it was neither, in 60 of 60. The signs count differently: for 12 lines and two markers, Claude Code says 13 and the other two 14.

### Reads

`program_status` through `RexDriver`, 600 times each, in ms. `onod` gives a read 500 ms.

| Scheduling | Load | Median | 99% | Longest | Over 500 ms |
|---|--:|--:|--:|--:|--:|
| normal | 274 | 3.3 | 39 | 76 | 0 |
| utility | 276 | 9.9 | 221 | 283 | 0 |
| background | 241 | 2.7 | 555 | **135,268** | 9 |
| normal, later | 98 | 10.0 | 51 | 70 | 0 |
| utility, later | 110 | 12.8 | 168 | 292 | 0 |

The report itself saw 29 of 800 over 500 ms at utility, the longest 2.0 seconds. A late read also keeps the next one waiting. So a pause of a few seconds is normal on a busy machine. Under background scheduling
no deadline is long enough, so `onod` should not run there.

Codex reports a new `idle` 41 to 376 ms after a paste (20 of 20). At 200 ms the read can therefore be ahead of the events, which today ends the attempt. The other three reported nothing within 1.5 seconds.

### From Enter to `working`

20 times each, median and longest in ms: Claude Code 105 and 145, Codex 91 and 147, `agy` 108 and 181, Pi 89 and 244. Emptying the composer takes 700 ms at least, so a prompt that was sent just before shows by the end of it.

## What a hook shows of the paste

16 texts between an opening and a closing marker, once each, and 60 more in Pi. For Pi the request to the model was read instead of the hook.

| | Both markers, once and in order | Text unchanged | What changes |
|---|--:|--:|---|
| Claude Code | 16 of 16 | 8 of 16 | tabs become 4 spaces; line endings; control characters; some Unicode; `<pasted_content` in the text gets a backslash |
| Codex | 16 of 16 | 13 of 16 | line endings; control characters |
| `agy` | 16 of 16 | 12 of 16 | tabs in short pastes; line endings; control characters |
| Pi | 76 of 76 | not counted | tabs; line endings; control characters |

Without a closing marker, Codex and `agy` also cut spaces and empty lines at the end. So the text cannot be compared as it is. Compared without white space, control characters and that backslash, and with
Unicode normalized (NFKC), all of them matched. But the next version of an agent may change something else, and then every delivery would fail.

- Pasted into a word, or behind other pastes, our text stayed in one piece.
- Claude Code gave two stacked pastes in one `<pasted_content>` block, so the tags can be around several texts, or between one text and the next.

## A person who is typing

Can `onod` see that a person has just typed in a tab, and wait?

### What Rex says

Nothing that helps. All 117 methods of the API (84 of the server, 33 of blocks), the events and the documentation were searched, and a letter was sent to each agent in four ways (`client.key`, `block.event`, `write`, `rex send`), at `idle` and after `done`:

| Looked at | After a letter |
|---|---|
| `session.view`, `describe_block`, `list_blocks`, `session.list`, `server.status` | no change |
| `size`, `input_mode`, `modes`, `process`, `ports`, `pwd`, `title` | no change |
| Events of the session and of the whole server | none |
| `program_status` | Codex and `agy` turn `done` into `idle` at the first letter, and only then. A paste can do the same. Claude Code and Pi report nothing. |

- **Clients** have `connected_at` and no time of their last input. **Focus** belongs to the session and says where typing would go, not that anyone types.
- **The owner of a block** decides its size. `block_owner_changed` comes when it changes, not with each key.
- **Lua** in a configuration file gets only the keys it binds, and only those of its own client.
- The server's binary has functions named `recordInput` and `LastInput` for a terminal block. So it seems to keep that time, but no method or event gives it out.

**What to ask Rex for**, in this order:

1. A condition on `input`, such as `unless_input_within_ms: 3000`: if another client has typed into the block since, nothing is written and the call fails with `conflict`. Only the server can check and write in one step.
2. `last_input_at` for each block, with the client and its `kind`, so that a person in Rex.app differs from `onod` or a script. In `session.describe_block` and as a method of the terminal.
3. An event when input starts after a pause, at most once a second for each block, so that `onod` can tell `ono-worker` when the tab is free again.

It has to count keys from Rex.app, which come over the data connection, and leave out `onod`'s own.

### Looking at the composer before the paste

`rex capture` prints the screen, also with styles (`--format vt`), but not where the cursor is. `format` with `extra_cursor`, as above, has both in one answer.

A simulated person typed 22 or 23 letters, one about every 130 ms, and pressed Enter. A delivery started at 20 different moments of that, for each agent:

| Delivery | Both prompts whole | What happened otherwise |
|---|--:|---|
| Paste, 200 ms, Enter, as today | **0 of 80** | `per[ono …]…[/ono …]son` was sent, then `0x asks for tea` |
| Paste and Enter in one write | 1 of 80 | the same, with the word cut at our Enter |
| Look, then paste and Enter in one write | **80 of 80** | it waited up to 5.8 s, until the person had sent theirs |

In the failures our own text was always whole between its markers, so RC4's rule counts the delivery. **It repairs our side only.** The person's sentence is still cut in two and sent early.

**An open menu is the other reason to look.** With `/model` open, all four still report `idle` or `done`. A paste and an Enter then went into the menu, once in each agent. No prompt arrived. Claude Code **saved another default model for new sessions**, `agy` set
its model, Codex went on to the next menu, and Pi searched for our text. The look refused all four.

| For it | Against it |
|---|---|
| Prevents cut sentences, mixed drafts, pastes into menus, and commands run behind `!` | Depends on what each agent draws. A new version can make every look fail, and then nothing is delivered to that agent. |
| Needs nothing from Rex | A draft that a person leaves behind blocks the tab until it is sent or deleted |
| Sees a draft of any age. The time of the last input would miss one from ten minutes ago, and menus. | Does not see a first letter between the look and the write, nor a person who is about to type |

**Decided on 2026-12-23**, as recommended here: look before each paste, and send the paste and the first Enter in one write. Refuse when the row is not clearly empty, answer `Busy` with a state of its own, and show it in `ono-web` after a minute, so that a wrong look is noticed
and not silent. Keep RC4's rule for what still slips through. Rex's condition on `input` would close the last gap, but does not replace the look.

The gap between the look and the write was not measured as `onod` will have it. From the command line, one call took about 0.1 seconds, most likely most of it to start `rex`. Over an open connection it should be far shorter, but not zero.

## Not covered

- Rex.app itself. The letters came from the API and the command line, so what the app sends with a person's keys was not seen, such as claims to own a block.
- Input methods and dead keys, whose letters are not in the composer yet.
- The look with a theme or a status line of a person's own, and in a narrow tab except for the hints of `agy` and Claude Code.

- The keys in a permission question, in vim mode, and with key bindings of a person's own.
- Whether pasted text outlasts a question that opens over it.
- Linux, real model services, and other versions of the agents. The empty rows and Codex's placeholder are taken from these versions.
- Most single-key and during-a-turn results are one try each.
