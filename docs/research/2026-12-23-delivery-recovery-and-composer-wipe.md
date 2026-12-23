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

Ctrl+K × 64, Ctrl+U × 64 and Backspace as key events in one `input` call. Then read the row with the cursor until it is empty twice, 120 ms apart, for up to 2.5 seconds. If it is not, start again, up to
12 rounds. 16 kinds of draft, three times each:

| | Seen as empty | Of those, next prompt clean | Rounds and time |
|---|--:|--:|---|
| Claude Code | 48 of 48 | 48 | 1, in 0.7 to 2.2 s; two stacked pastes needed 2, in 4.2 to 5.0 s |
| Codex | 45 of 48 | 45 | 1; 41 lines needed 2 (5.3 s), 82 lines 3 (8.6 s) |
| `agy` | 48 of 48 | 48 | 1 |
| Pi | 48 of 48 | 48 | 1 |

The 3 failures were Codex with a paste of 450 lines that it does not fold. Twelve rounds do not get through it, the row never read as empty, and the next prompt did join the rest.

- These keys only delete. Sent during a turn, with and without a draft, they left it running in all four (one try each).
- **They have to be key events.** Claude Code ignores the same bytes sent as text, and with 1024 of each as bytes, Codex and `agy` often did not send the next prompt. `agy` needs about 1 second for 128 of each, and 6 to 7 seconds for 1024.
- Backspace at the end leaves shell mode.

### Seeing that it is empty

`format` gives the text around the cursor. The composer is empty if the row holds only the agent's own sign, and nothing follows the cursor:

| Claude Code | Codex | `agy` | Pi |
|---|---|---|---|
| `❯` | `›`, then its placeholder "Ask Codex to do anything" | `>` | nothing, between two rules |

It told every kind of draft from an empty composer but two: one of spaces only, which does no harm, and in Codex one whose cursor is on an empty first row. None of the 189 above was a false reading.

## How long pasted text can wait

- Enter 200 ms (three times), 1, 5, 15 and 60 seconds after the paste: the text arrived whole in all four.
- Pasted during a turn, with Enter once the agent rested: whole, 4 of 4 for each agent.
- When Claude Code started a turn of its own for a finished background task 3 to 4 seconds after the paste, that turn did not take the text. Enter at the next rest sent it whole, 5 of 5.
- The row with the cursor was the same before and after such a wait, and different after one typed letter (2 of 2 each). So it can show that a person has changed the text, if they did so in that row.
- Enter on an empty composer at rest does nothing in any of the four (one try each).
- **Paste and Enter in one `input` call:** whole in 96 of 96, 24 for each agent, with 1 to 1500 lines. The 200 ms pause exists because Codex ignored an Enter just after a paste. Here it did not.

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

## Not covered

- The keys in a permission question, in vim mode, and with key bindings of a person's own.
- Whether pasted text outlasts a question that opens over it.
- Linux, real model services, and other versions of the agents. The empty rows and Codex's placeholder are taken from these versions.
- Most single-key and during-a-turn results are one try each.
