# Reading an agent's transcript when somebody asks

Phase 4 of [RFD 0001](../rfds/RFD0001-ono-sendai-architecture.md): what `agents_history` can prove on each harness, whether ATXF helps, and the design that follows. It is built as described here. What the code decided beyond that is in "Decided in the code".
Model: [`specs/history.spock`](../../specs/history.spock).

Measured on 2026-12-23 on macOS with Claude Code 2.1.357, Codex 0.180.0, `agy` 1.6.3 and Pi 1.10.0, in private Rex servers and homes with a local model.
Sizes come from the transcripts on one work machine. Only counts were kept.

**Result:** `onod` can name the text of a turn exactly on all four harnesses, if it saves two more things when a hook confirms a prompt: which file, and how long it was. In 104 of 104 linked
turns that rule gave the right answer, read late, across resume, compaction, interruption, `/clear` and rewind. A turn without a link gets `turn_unmapped`.
ATXF is not used: it does not read `agy`, and it converts whole files.

## Which text belongs to a turn

`onod` already saves attempt → turn when a prompt hook confirms a delivery. It does not save where that prompt is. The probe ran real agents through `onod` and copied the transcript
after each step: two quick turns with the first read last, a person quoting the first message with its markers, compaction, resume, interruptions before and after output, a prompt typed during a turn,
hooks that could not reach `onod`, `onod` down, `/clear`, and a rewind that sends the same text again.

### The rule

1. The turn has a link. If not: `turn_unmapped`.
2. In the file of that hook, take the first prompt at or after the length the file had then. For `agy`, take the last prompt before it.
3. It has to be a prompt of the top level, with the attempt's markers around the whole text. Claude Code's `<pasted_content>` and `agy`'s `<USER_REQUEST>` are taken off first.
4. Where the hook has a native id, the prompt has to have the same: `prompt_id` and `promptId` for Claude Code, `turn_id` for Codex.
5. The turn goes up to the next prompt of the top level, also one that the harness wrote itself. For Codex it is everything with that `turn_id`.

If step 2, 3 or 4 fails: `turn_unmapped`. The reader never searches elsewhere and never takes the end of the file instead.

| | Claude Code | Codex | `agy` | Pi |
|---|---|---|---|---|
| Linked turns read right | 26 of 26 | 26 of 26 | 26 of 26 | 26 of 26 |
| Native id in the prompt hook | `prompt_id` | `turn_id` | none | none |
| The prompt is on disk at its hook | no | no | yes | no |
| Prompt | `user` with `origin.kind` `human` | `item_completed` with `UserMessage` | `USER_INPUT` | `message` with the role `user` |
| Visible answer | `text` blocks of `assistant` | `item_completed` with `AgentMessage` | `content` of `PLANNER_RESPONSE` | `text` blocks of the role `assistant` |

A first version without the length had to refuse two of the 104, where a rewind left two copies of the same prompt in one file. Both copies got the same answer in the probe, so there the
choice of the first one rests on its position, not on the text.

### What each case showed

| Case | On disk | Answer |
|---|---|---|
| Two quick turns, the first read late | both, in order | the first one's text |
| A person quotes the whole markers | an ordinary prompt with the markers inside | not a match, since they are not around all of it |
| Compaction | the same file goes on, old turns stay | unchanged |
| Resume | the same file goes on, under a new `ono` session | each session reads its own part |
| Esc before any output | the prompt alone | the prompt, no answer |
| Esc after some output | the partial text, except Codex, which writes none of it | what is there |
| Claude Code puts the text back and a person sends it | a second prompt with the same markers and another `promptId` | the first one, without an answer |
| A person types during the turn | Codex: in the same native turn. Others: a prompt and an answer of their own after it | see below |
| The hook does not reach `onod` | complete, with markers | `turn_unmapped` |
| `onod` was down | complete | `turn_unmapped` |
| `/clear`, `/new` | a new file | the old turn is still found, through its own file |
| Rewind in Claude Code, `agy` and Pi | the same file goes on, the old branch stays | the first copy |
| Rewind in Codex | a **new file** with the same conversation id and a `history_base` | the old file still has the old turn |

So the file has to be saved for each link. `Session::conversation()` has only the latest one.

**A prompt during a turn.** For `ono` it is one turn that ends once, after the second answer. By rule 5 the reader gives the first prompt and its answer, and sets `partial`. For Codex it gives both prompts
and the one answer, and nothing is missing. Claude Code's hook for such a prompt carries the id of the prompt *before* it (6 of 6), so a `prompt_id` alone proves nothing.

On disk that second prompt looks like the next turn's. What tells them apart is **the length of the file at `turn_ended`**: a prompt of the top level that begins before it came during the turn.

| Turns | The next prompt begins | `partial` |
|---|---|---|
| 20 without a second prompt | at or after the length | no |
| 18 with one in the same `ono` turn, 3 of them with `agy` and 5 with each of the others | before the length | yes, except for Codex |
| 1 with `agy`, where the second prompt became an `ono` turn of its own | exactly at the length | no |
| 1 with `agy` | no length was taken, the test was over | not scored |

A flag that a second prompt hook sets on the link would not do: **Pi runs no hook for a prompt that a person types during a turn** (0 of 5, against 5 of 5 with Claude Code and Codex and 4 of 4 with `agy`).
The lengths were taken from outside `onod`, right after the event. If a length is taken late, a whole turn can get `partial`, but a second prompt is never hidden. That happened outside the table, in two turns
that a person began in `agy`: the next prompt was already on disk. Without a length, as after a gap,
any later prompt sets `partial`.

**The end of the turn is not on disk at once.** At Claude Code's `Stop` hook the last answer was missing from the file in 7 of 42 cases. From outside `onod` it was there up to 21 ms after `turn_ended`. With `agy` it was there in 40 of 40.
`onod` hears of the end from Rex with Codex and Pi, and there it was on disk each time. A read right after a wakeup can therefore come too early, and has to look for the harness's own end mark (below).

### Traps for a reader

- **Codex writes each message twice**, as `response_item` and as `item_completed`. After `/compact` the summary is a `response_item` of the assistant without an `item_completed`. Reading `response_item` would show it as an answer.
  `<turn_aborted>` and `<environment_context>` are `response_item` messages of the *user*.
- **Claude Code** has the markers also in `api-request-blob`, `last-prompt`, compaction summaries and tool results. In real files every match in the 25 most common places was such a copy. User records are also tool results,
  notifications, `isMeta`, `isCompactSummary` and `[Request interrupted by user]`. A prompt that is taken in the middle of a turn can be a `queued_command` attachment.
- **`agy`** repeats `step_index` after a rewind, so it is not an id. Its hook names `transcript_full.jsonl`. In the other log 28 of 7,201 answers differ.
- **Pi** and Claude Code keep abandoned branches in the file.

### Limit

If `agy` or Pi did not write a prompt that its hook had confirmed, and a person then sent the same marked text, that copy would count. It was not seen. The native id rules it out for the other two
(`only_the_copy_was_recorded` in the model).

## Sizes

| | Claude Code | Codex | `agy` |
|---|---|---|---|
| Turns | 586 | 6,065 | 1,399 |
| Bytes on disk per turn: median, 95 %, most | 175 KB, 4.7 MB, 27 MB | 50 KB, 1.2 MB, 25 MB | 5 KB, 61 KB, 0.8 MB |
| Turns over 4 MiB | 39 | 26 | 0 |
| Last answer: median, 99 %, most | 1.4 KB, 4.6 KB, 19 KB | 0.3 KB, 6.5 KB, 79 KB | 0.5 KB, 5.2 KB, 8.6 KB |
| Last answers over 8 KiB | 1 of 579 | 47 of 6,046 | not counted |

Files over 100 MB are left out, and Codex files from before November. Files reach 296 MB (Claude Code) and 486 MB (Codex), and single lines 3.3 MB.

- **8 KiB fits** the last answer of nearly every turn, so `from: "end"` is the right default.
- **4 MiB is enough to parse, not to find the end of a turn.** Finding the next prompt needs only a search for a few bytes in each line. So there are two limits: 4 MiB parsed and 64 MiB looked through.
- Parsing the last 4 MiB took 4 to 27 ms, also in a file of 296 MB. `rg` looked through 54 MB for one string in 20 to 50 ms.

## ATXF

[ATXF](https://atxf.leostera.dev/) is a lossless exchange format for agent transcripts. Looked at: the specification, the crate `atxf` 0.2.0 and its use in Axo.

| Question | Answer |
|---|---|
| Does it cover our harnesses? | Claude Code, Codex and Pi. **Not `agy`.** Its Gemini CLI reader is for another file. Axo has its own reader for `agy` for that reason. |
| Does it know turns? | `turn` records are optional. The mapping gives them for Codex, not for Claude Code or Pi. |
| Can it read a part? | Only Pi has a line reader. The others take the whole file as one string. |
| What does it carry? | Everything: reasoning, tool results, native records, hashes. This view has to leave most of that out. |
| Is it stable? | A draft that "may change without notice". |

| File | Last 4 MiB parsed | Whole file to ATXF, without hashes | Memory |
|---|---|---|---|
| Claude Code, 4.2 MB | 21 ms | 50 ms | 50 MB |
| Claude Code, 54 MB | 15 ms | 2.0 s | 401 MB |
| Claude Code, 296 MB | 27 ms | 19.5 s | 3.9 GB |
| Codex, 54 MB | 13 ms | 2.2 s | 412 MB |
| Codex, 267 MB | 20 ms | 14.7 s | 2.2 GB |

One run each. The memory is that of the whole process, which also did the small read.

**Decision: `ono-harnesses` gets four thin readers and no dependency on `atxf`.** Going through ATXF would add a format between the file and three kinds of item, would still need an own reader for `agy`, and the hard part,
which turn a line belongs to, is not in it. Its mapping notes are worth reading while writing the readers. ATXF fits an export of a whole conversation, which could later be `format: "atxf"`, made on the host.

## Contract

### MCP

```ts
agents_history(args: {
  agentId: string            // <host>:<session>
  turnId?: string            // the number in a supervision message, or the turnId of an item
  from?: "start" | "end"     // default "end"
  cursor?: string
  limit?: number             // 1 to 200, default 50
  format?: "messages"
}): { items: Item[]; nextCursor?: string; partial?: true }

type Item = { id: string; turnId?: string; submissionId?: string } & (
  | { kind: "user" | "assistant"; text: string; truncated?: true }
  | { kind: "tool"; name: string; status: "ok" | "error" | "unknown" }
)
```

- The result is one session, or one turn of it. `end` gives the newest page first. Inside a page the order is always that of the file.
- **8 KiB** is the size of the JSON text of the result, with escapes. `structuredContent` repeats it, so the whole answer is a little over twice that. A page ends between items. An item that is too large alone is cut
  after the secrets are taken out, and gets `truncated`. With `from: "end"` its **last** part is kept, with `"start"` its **first**. The cut is between two Unicode characters, never inside one.
- `partial` means that something is missing that paging does not bring: a cut item, a line that cannot be read, an answer whose end is not on disk, a second prompt during the turn, or an earlier file of the session.
- **Without `turnId` it reads one file: the session's latest.** After `/clear`, `/new` or a rewind in Codex the earlier files are not paged into, and the last page has `partial`. A turn in one of them is still
  found by its `turnId`. One list across files would put a conversation that the person cleared in front of the new one, and after a rewind both branches one after the other.
- `turnId` on an item is given only by the rule above. A read of the whole session shows the other lines without one. `submissionId` comes from the markers of a proven prompt, and the marker lines are taken off its text.
- `id` is a short hash of the conversation, the file and the position. It stays the same from page to page.
- The word "durable" goes from the tool's description. An agent whose host is away cannot be read.

### Errors

| Wire | MCP `code` | Retry | When |
|---|---|---|---|
| `offline` | `agentUnavailable` | `safe` | the host is offline |
| `unconnected` | `agentUnavailable` | `safe` | the host is online, but has no data socket, or it was lost during the read |
| `timeout` | `agentUnavailable` | `safe` | nothing after 5 s |
| `busy` | `busy` | `afterBackoff` | 4 reads already run on that host |
| `pending` | `historyPending` | `afterBackoff` | the turn runs, or ended within 5 s and its end is not on disk |
| `turn_unmapped` | `turnUnmapped` | `never` | the rule fails. The message says to read without `turnId` |
| `stale_cursor` | `staleCursor` | `never` | see below. Start again without a cursor |
| `denied` | `forbidden` | `never` | transcripts are turned off there for this kind of reader |
| `unsupported` | `unsupported` | `never` | no transcript, or a format the reader does not know |
| `too_large` | `limitExceeded` | `never` | a limit was reached before anything was proven |

An error is never an empty page. An empty page says that the session has no text yet.

`pending` ends in two ways: the end mark is there, or 5 s are over and the page comes with `partial`. The end marks are `stop_reason` `end_turn` for Claude Code, `task_complete` or `turn_aborted` for Codex, a `PLANNER_RESPONSE` without tool calls
for `agy`, and `stopReason` for Pi. An interrupted turn does not wait. `onod` first looks again for 500 ms itself, which covers what was measured.

### Limits on a read

| | Limit | Beyond it |
|---|---|---|
| Parsed | 4 MiB for each request | the page ends with a cursor |
| Looked through for the next prompt | 64 MiB | `too_large` |
| One line, which is also the largest buffer | 4 MiB. The longest seen had 3.3 MB | without `turnId` the line is skipped, with `partial`. A turn ends before it, with `partial`, since it could be a prompt |
| Time | 5 s, counted by the worker | `timeout` |

### Cursor

Opaque to the caller, at most 512 bytes: version, session, turn, direction, the number of the session's part (see "What `onod` saves"), its file (device, inode), the end of the last whole line at the first page, a hash of that line,
and the position.

- New lines do not appear while paging. They do on a new read.
- **A cursor stays in its file.** When the session moves on to another one between two pages, the next page still comes from the old file, and a read without a cursor begins in the new one. So a `/clear` does not make a cursor stale.
- `stale_cursor`: the file at that path is another one or shorter, another line stands at the end, or the arguments are not those of the first page. No harness was seen rewriting a file. All steps of the probe only added to it.
- It is not signed. On every page `onod` looks up the part by its number in its own list and takes no path from the cursor. The end has to lie inside the part. The position has to lie between the part's beginning, or the turn's, and that end,
  and be the beginning of a line, so 0 or right after a line feed. Anything else is `stale_cursor`. An invented cursor then shows nothing that a plain read would not.

### Data socket

`GET /api/hosts/<host>/history`, opened by `onod` with the host's token, also while the person has the export off.

```text
host   → worker   hello  { viewer: bool, mcp: bool }     first, and again after each change
worker → host     read   { id, reader: "viewer" | "mcp", session, turn?, from, cursor?, limit }
host   → worker   page   { id, items, cursor?, partial? }
host   → worker   refuse { id, reason }
```

- It has its own tag, lookup, retirement and close codes. Today `#socket(host)`, `#dropSilent` and `#disconnect` take each socket of a host for the control socket, so a second one would end supervision (`data_socket_replaces_control`).
- A reply counts only for the request with its `id`, on the socket that asked. When the socket goes, its requests fail with `offline` or `unconnected`. Nothing is sent again.
- **The flags of `hello` stay with the socket.** An idle Durable Object loses its memory [after 10 seconds](https://developers.cloudflare.com/durable-objects/concepts/durable-object-lifecycle/), while the socket stays open. So each `hello` writes the whole attachment again with `serializeAttachment`:
  `{ kind: "history", host, since, retired, viewer, mcp }`. The control socket's gets `kind: "control"`, and one without a `kind` is a control socket from before the update. Before the first `hello` both flags are false.
  The worker uses them only to say `denied` at once. `onod` decides.
- When a person changes the setting, `onod` sends a new `hello`. Also when both are off, so that the worker can say so, and `onod` refuses every read then. Without a `config.json` that it can read, it closes the socket.
- No bodies in the Durable Object's storage, in OTP state, in `View`, in SSE or in logs.
- In `onod` the reads run beside the loop that handles hooks, with at most 4 at once.
- Types come from Rust through `ts-rs`.

### What `onod` saves

- With each link: the transcript's path, its length at the prompt hook, and the native id if there is one. Links from before the update have none of this and give `turn_unmapped`.
  **They are taken while the hook is handled**, before it is answered. The link itself is often made later: `confirmation` puts the key into `self.expecting`, and only the next `working` pushes it to `self.links`. By then the prompt can be on disk, and a
  search from that length would miss it. So `expecting` holds the three values with the key, and so does the slot for a link that `confirmation` makes itself.
- With the same link: the file's length when `onod` handles `turn_ended`. Nothing if it did not see the end.
- For each session: its **parts**, in order. A part is a file (path, device, inode), the conversation, the length at which it begins, and the length at which it ends. The first begins at the adoption, the open or the resume. A hook that names another file ends the part and begins the next,
  at 0 for a new file. The end of the session ends the last one. A session that comes back to an earlier file gets a new part for it. Reads stay inside a part, so nothing from before an adoption or from a later session is shown.

## Privacy

The worker sees plain text, and an MCP reader can put it into a model request.

1. **On by default**, for the viewer and for MCP. This was off until the user decided otherwise on 2026-12-24, for v0.1.0. It also counts for machines that were linked before, once they are upgraded.
   The host decides, separately for the two: `"history": { "viewer": false, "mcp": false }` in `onod`'s `config.json` turns both off. A person edits the file. `ono` gets no command for it, since an agent can run a CLI. `ono link` and `ono local init` say who can read, and how to change it.
   - A reader that the key does not name keeps the default, so `{ "mcp": false }` leaves the viewer on. That also counts for a key from before v0.1.0, when the default was off: the upgrade makes `{ "viewer": true }` let MCP read too, until `"mcp": false` is added.
   - **A file that cannot be read means off**, also one with an unknown key, or with `null` or text for a value. So does a missing one: `ono link` writes the file, so it was lost, perhaps with a no in it.
   - `ono` writes the key back when it writes the file, also when both are off. It adds none: `Config` refuses unknown keys, so an `onod` from before this one can no longer open agents for the worker when it finds it. The key has to go before a downgrade to that.
   - Three limits. An `ono` from before v0.1.0 leaves the key out if no reader is `true` in it, so a no from then, or from after a downgrade, can be lost (`an_older_ono_drops_a_no`).
     A deleted file takes its no along once `ono` writes a new one (`a_lost_file_takes_its_no_along`). And `ono` reads, changes and writes the file without a lock, so an edit in those milliseconds is lost.
   `onod` looks at the setting before and after each read, and every 5 s for a new `hello`. As RFD 0001 §6 says of all of `onod`'s files, this does not stop an agent that sets out to edit it: both belong to the same user.
   For MCP, the setting covers every agent of the account, since the `mcp` token does not tell a supervisor from another agent. So by default any of them can read the agents on every linked machine. The documentation of the key has to say so.
2. `/mcp` passes on whether the caller is `viewer` or `mcp`. Today `handleMcp` does not get the role.
3. **Checked again after the read**, in three places:
   - `onod`: the export to this kind of reader is still on, and the session is still there.
   - `Account`, the Durable Object: the agent is not erased, and the data socket is still the one that was asked.
   - **The Worker in front: the caller may still ask.** Only it can tell, since `introduce()` takes the token, cookie and JWT off before `Account` gets the request. `Account` marks an answer with history in it with the header `ono-recheck`. The Worker then runs
     `identify(request, env)` again, compares account and role, and takes the header off. If they differ, the caller gets the 401 or 403 and no body. Other answers of `/mcp` are not checked twice, or a change that was made would look refused.
     `local.ts` signs people in itself and does the same with its sessions.

   **What the last check does not see.** It finds a sign-in that has expired. It does not find a token that was just taken out of `ONO_ACCESS`: [`wrangler secret put`](https://developers.cloudflare.com/workers/configuration/secrets/) makes a new version of the Worker, and a request that already runs probably keeps the `env` it began with.
   I found nothing from Cloudflare about running requests, so the design assumes the worse case. New requests are refused once the new version is everywhere. A read that began before can still be answered, for at most its 5 s.
   Nothing in `ono-worker` closes a host's open sockets when its token is taken out. That is so today for the control socket too. The Durable Object can also run its old version [for up to 5 minutes](https://developers.cloudflare.com/durable-objects/deployments/durable-objects-code-updates/), which is one more reason to check in front.
4. No paths from callers. The file has to be a regular one inside the harness's own directory, opened without following links, with the conversation's id where the format has one.
5. Secrets are taken out on the host, before anything is cut, so a cut cannot hide half a key from the rule. `recall`'s redactor is TypeScript. The patterns and the leak fixtures can be shared, not the code. Neither product depends on the other.
6. Never shown: reasoning, system messages, assignments, subagents' files, tool arguments and results, attachments.
7. Text is data. Quoted markers or `[ono record]` lines in it settle nothing. Receipts for history stay out of this phase.

## Model

`node tools/spock/check.mjs specs/history.spock`: 40 expectations matched, 5 models checked in full and 35 expected counterexamples.

| Model | States | Shows |
|---|---|---|
| `attribution` | 605,097 | with a native id: a turn shows only its own text, a linked prompt on disk is found, and a second prompt during the turn sets `partial` |
| `attribution_by_markers` | 174,961 | the same with markers and length only, if every confirmed prompt is written |
| `pages` | 649,261 | in both directions, pages are of one snapshot and only of the session's own lines, across new lines, a rewrite, a resume and a move to another file |
| `data_socket` | 367,712 | supervision does not notice the data socket, replies fit their request, the flags of `hello` outlast a sleep, viewer and MCP are switched separately, and nothing is shown after an erase or an expired sign-in, or sent after the export stops |
| `setting` | 27 | a person's no lasts through every rewrite of `config.json` by `ono`, only a whole file lets anybody read, a reader that nobody named is on, and `ono` never adds the key |

Each rule above that the model covers has a counterexample without it. Four more state limits: `only_the_copy_was_recorded`, `token_is_taken_out_during_a_read`, `an_older_ono_drops_a_no` and `a_lost_file_takes_its_no_along`.

What the model leaves out:

- The hook and the length are one step, and the search goes forward from it. `agy`'s search back from the length is not modeled. If something came in between, it finds another prompt, and that gives `turn_unmapped`.
- Two files for a session, one rewrite for each, and no return to an earlier file.
- Sizes, times, `pending`, the other reasons for `partial`, redaction and invented cursors.

## Tests for the code

- The scenarios of the probe with real harnesses, asserting the text and `turn_unmapped`, not only that they run.
- Supervision events are the same with the data socket absent, lost during a read, and with a reader that hangs.
- Canaries in reasoning, tool results, a quoted record, a subagent's file and text from before an adoption never leave the host. The same for a secret at the place where an item is cut.
- A file that is cut, replaced or linked elsewhere between two pages. A `/clear` between two pages.
- Invented cursors: a position outside the part, inside a line, another part, another session.
- A prompt typed during a turn, on each harness, and a hook that is answered long before `working` comes.
- An erase, an expired sign-in and a stopped export while a read is held open, also with only MCP switched off.
- A read after the Durable Object has slept, in `workerd`.
- A cut in the middle of a character of several bytes, from both ends.

## Done with the code

- **A supervision message leads to the turn.** It names the agent as `<host>:<session>` and each turn by its number (RFD 0004). `agents_history` takes that number as `turnId`, and the orchestrator's contract names the tool.
- RFD 0001 no longer draws a continuous "transcript tail" but a read on request.

## Decided in review

1. A turn that `onod` did not deliver gives `turnUnmapped`. A person's turns on Claude Code and Codex can be added later without changing the contract.
2. A prompt that holds a delivery *and* a person's draft is refused too, although RFD 0001 credits its markers.
3. MCP codes are in camel case like the others of the `agents` family, and snake case on the wire.
4. The cursor is not signed, with the checks above on every page.

## Decided in the code

1. **A part begins at the length that the file has at its first hook**, or at 0 if the file is not there yet. For `agy` it also has the prompt right before that, since `agy` writes the first prompt before its first hook.
2. **If `onod` did not see a session end**, its last part ends at the last length that `onod` saw. What the agent still wrote after that is not shown, since it could be another session's.
3. An agent that nobody has adopted has no parts. When an account lets an adopted agent go, its parts are forgotten.
4. A cursor's hash covers the last 4 KiB before its end, not only the last line.
5. A prompt that a person queues in Claude Code during a turn is shown as a `user` item of that turn, which gets `partial`.
6. A system message of `agy` after a final answer ends the turn.
7. `submissionId` is given only if the submission is one of the agent that was asked about. One that was sent to an earlier session of the conversation cannot be looked up under the new one.
8. An `onod` from before it kept the data socket with both readers off closes it then. The worker sees only that an online host has none, and answers `unconnected`.

## Method

A copy of the repository got 28 scratch tests, seven for each harness, on top of `crates/ono/tests/support`, and a line in `ono hook` that wrote down each payload's ids and the length of the transcript.
All 28 ran to their end in the last run. A script then applied the rule to the last copy of each file and compared the answer with the token that the model had been told to give. The sizes come from a second script over `~/.claude`, `~/.codex` and `~/.gemini`.
Neither is in the repository.

## Not covered

- Real models, long turns with tools and background work: the probe's turns were one prompt and one answer.
- Compaction that a harness starts by itself, forks, and a rewind that also restores files.
- Subagents' turns.
- 1,173 Codex transcripts on that machine are `.zst`, all from 2026-12-14 or earlier. The reader answers `unsupported` for them.
- Pi's sizes: there was one real file.
- The way from the worker to `onod` and back, and its time.
- What a running request on Cloudflare sees of a changed secret. Nothing was deployed for this.
