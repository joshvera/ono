# RFD 0001 implementation checklist

Moves the agent-running part of Axo into this repository piece by piece. Design:
[RFD0001-ono-sendai-architecture.md](RFD0001-ono-sendai-architecture.md).

**Axo stays the live system for the Vrai and Spock projects until Phase 5.** Nothing here edits the
Axo repository, its daemon, its database or its deployed worker.

Paths of the form `axo:path` are in the Axo repository at `8644886f` plus its uncommitted changes.

## Rules while both exist

- [ ] **Separate names.** LaunchAgent `dev.ono-sendai.onod`, state in
  `~/Library/Application Support/ono`, its own socket and its own worker hostname.
- [ ] **Separate Rex server.** `axod` scans every tab of the default Rex server about every ten
  seconds, adopts any agent it recognizes, and closes a tab when its session is archived
  (`axo:crates/axo-server/src/rex.rs:261`, `:588`). Development tabs must live on a second server,
  reached with `rex -S`. Phase 0 proves that this works.
- [ ] **Separate hook configuration.** If both daemons hook the same Claude, both try to answer its
  permission requests. Until cutover, `ono` installs hooks only into a directory given by
  `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, never the default one. `agy` reads
  `~/.gemini/config/hooks.json` with no override in Axo's installer
  (`axo:crates/axo-agent/src/hooks_install.rs:74`), so `agy` and Pi run under a separate `HOME`.
- [ ] **Copy, then adapt.** Copied code gets its first commit unmodified, naming the source commit,
  so later changes are reviewable.

## What moves

| From Axo | Lines | To | How |
|---|--:|---|---|
| `axo:crates/axo-rex/src/lib.rs` | 911 | `crates/ono-rex` | Copy. Add `child_exited`, a server address and a driver trait. |
| `axo:crates/axo-server/src/rex.rs` | 2,474 | split | Launch arguments and hook parsing to `ono-harnesses`; reconcile to `onod`. The follow-up queue is not copied. |
| `axo:crates/axo-agent/src/hooks_install.rs` | 320 | `crates/ono-harnesses` | Copy. Codex moves from `notify` to its hooks file, because `notify` holds only one command and the installer fails if it is taken. |
| `axo:crates/axod/src/hook.rs` | 102 | `crates/ono` | Rewrite: approvals, project context, prompt confirmation and the conversation id, over the socket; silent when `onod` is down. |
| `axo:crates/axo-agent/src/agy/transcript.rs` | 894 | `crates/ono-harnesses` | Copy. |
| `axo:crates/axo-server/src/callers.rs` | 477 | `crates/onod` | Copy the Rex ancestry check; drop panes and the app signature. |
| `axo:crates/axo-ipc/src` | 1,724 | `crates/onod` | Copy the socket server and peer credentials only. |
| `axo:packages/axo-api-worker/src/project-store.ts` | 242 | `packages/ono-otp` | Reimplement as pure transitions; keep its tests' cases. |
| `axo:packages/axo-api-worker/src/supervision-store.ts` | 355 | `packages/ono-otp` | Reimplement, addressed to the role. |
| `axo:packages/axo-api-worker/src/supervision-signals.ts` | 182 | `packages/ono-otp` | Copy the message formatting. Drop everything that reads a transcript. |
| `axo:packages/axo-api-worker/src/http/managed-agents-mcp.ts` | 2,585 | `packages/ono-mcp` | Take the schemas and result shapes of the tools in scope. |
| `axo:packages/axo-api-worker/src/mcp/projects-fleet.ts`, `supervision-fleet.ts` | 1,599 | `packages/ono-mcp` | Same. |
| `axo:packages/axo-api-worker/src/mcp/inbox.ts` | 983 | none | Replaced by the mailbox. Its test cases are worth reading. |
| `axo:packages/axo-web-app/src/chat` | | `packages/ono-web` | Phase 4. Transcript and approval views only. |

## Phase 0: settle the contracts

One short lane, before anything runs in parallel. Everyone else builds against its result.

- [x] Decide mid-turn closes, linking and MCP scope (RFD, "Decisions").
- [ ] Cargo and pnpm workspaces, CI that runs `node tools/spock/check.mjs`, formatting and tests.
- [ ] `ono-harnesses::event`: the lifecycle events, now with `gap`; `Delivery { message, session, attempt, text, seen? }`, where `seen` is
  the sequence number of the last event the person was shown, with the same `attempt` on a retry without a final answer, and a new one after `resend` or `release`; `DeliveryResult`;
  `Unresolved { message, session, attempt }`; `Settle { message, session, attempt, read | resend | release }`;
  `Clear { session, attempt?, state?, hold? }`, with an attempt and its state (`submitted` or `dirty`), a hold, or both; `Busy { held }`; `Busy { composer }`; `Taken { message, session, attempt }` for a late prompt, repeated until it is acknowledged;
  reports that a composer refusal has started or ended, and after a reconnect the full list; `Busy { closing }`; in `ono-rex`, tabs that are
  hidden and that return, and a read that tells `not found` from no answer; `turn`, `subagents` (a number or
  `unknown`) and `asked` on `turn_ended`; `subagents_ended { turn, finished | unknown }`; `evidence` on `ended`;
  `Stop { session, turn }` and `StopResult`: `sent`, `uncertain`, `already_over`, `lost`, `blocked` or `unavailable`; the report that links `{ message, session, attempt }` to a turn, and
  `not_linked` as an answer to a cancel; reports of a hold set or lifted, with its id, and after a reconnect the full list, which replaces the old one; and `Assignment { role, projectId, projectName, instructions, revision }`.
  `ts-rs` output committed.
- [ ] `packages/ono-otp/src/contract.ts`: `State`, `Input`, `Effect` and the typed errors, plus the
  query and command interface `ono-mcp` calls. P1-otp implements it and P1-mcp builds against it.
- [x] Model the per-tab delivery states (RFD section 2, "Writing a prompt") in Spock: retries,
  `onod` crashes, reconnects, late confirmations, settle, clear, handover and ended sessions. Two review rounds found
  ordering gaps there that prose missed, so do this before P1-log and P1-harness build it.
  Done in `specs/delivery.spock`. It and its review found two more.
- [ ] Try `mode = drive` on this boundary: one Rust and one TypeScript driver, each with a stub that takes a
  delivery, answers a retry from its receipt, and refuses a second one with `Busy`, with strict coverage. If it does not
  work, Phase 1 checks recorded runs with `spock trace` instead.
- [ ] The driver trait in `ono-rex` and the adapter trait in `ono-harnesses`, signatures only where a
  Phase 1 lane implements them.
- [x] Show that a second Rex server can run beside the default one, and that `axod` ignores it.
- [x] For each harness, record which hook fires when a turn finishes, is interrupted with Esc, fails
  on an API error, and has a permission denied or cancelled. Any ending with no event would leave the
  session busy forever. [Done](../research/2026-12-22-turn-endings.md): Codex and `agy` have gaps.
- [x] Decide where agent state comes from: Rex's program status events (RFD, "Decisions").
- [x] Record what each harness reports for cases not measured yet: a resumed session, a background
  subagent still running after `done`, compaction, a question that is not a permission, and `agy` on an
  API error. [Done](../research/2026-12-22-phase0-harness-probes.md).
- [x] Find out which process runs Codex's hooks. With its shared daemon they do not descend from the tab;
  with `--no-daemon` they do. Status events are right in both.
- [x] Record whether each harness waits for its prompt hook before it can end the turn. All four do.
- [x] Find a key that empties Claude Code's composer. One Ctrl+C does, also with several lines, and an empty composer
  ignores it. Up brings the text back. Ctrl+U removes one line; Esc twice opens a menu.
- [ ] For each harness, record what one Esc does with a background subagent and just after the turn ended.
- [x] Find out which harness puts an interrupted prompt back in its composer. Only Claude Code.
- [x] Check that no harness repeats an old `done` or `error` between taking a prompt and reporting `working`. If one
  does, only `working` or a person may free the tab. None did in 132 tries.
- [x] Confirm that each harness passes hook text to the model, at the start and with a prompt, and that
  the text stays in the conversation on later turns. All four do. `agy` fires nothing after
  compaction, but its transcript gets a `CHECKPOINT`; `initialNumSteps` never falls.
- [x] Check whether Rex's `program_resume_records` gives the conversation id for all four harnesses. If
  so, hooks are still needed for approvals, project context and prompt confirmation. Only for Codex and Pi, so
  the id comes from hooks.
- [x] Record what Rex reports for each real harness quitting normally, being
  interrupted twice, and being hung up on. The reason table has three new cases.
- [x] Record what Rex reports for ⌘W in the app. [Done](../research/2026-12-22-closing-a-tab-in-rex.md): a closed tab stays hidden for about a minute.
- [ ] The same by hand for a split pane, a whole session, and quitting the app, and with each real harness in a turn. Measure
  how long Rex keeps a tab, find out whether hooks from a hidden tab still arrive, and check on the wire that the
  answers to `session.attach` and `session.attach_all` carry the `seq` of the events.

**Done when** the bindings compile on both sides, the Rex and hook questions have recorded answers, and
the delivery model holds, with a control that fails for each rule it checks.

## Phase 1: five parallel lanes

The lanes share only the Phase 0 contracts. A lane that needs one changed stops and asks. None edits another's directory.

| Lane | Owns | Builds | Done when |
|---|---|---|---|
| **P1-rex** | `crates/ono-rex` | The Rex driver: open, split, close, focus, paste, Enter, Esc and Ctrl+C, each saying whether Rex confirmed it, event stream, program status records, exit reasons, reconcile snapshot | Against a real second Rex server: every row of the reason table, every status and record id in order with the exit, the current status after a reconnect, and a paste that arrives intact |
| **P1-harness** | `crates/ono-harnesses` | Four adapters: launch, resume, approval hooks, project context in each harness's own format, conversation id, transcript path; the hook installer; the status table from RFD section 2 as a pure function | Recorded hook payloads parse for all four; each real CLI runs a launch prompt, started by hand in a tab; status sequences recorded from all four give the expected events, including repeats, a startup question answered before any turn, a blocked record that is cleared, and another record's `done` during a turn |
| **P1-log** | `crates/onod/src/log`, `crates/onod/src/delivery` | The durable event log with `onod` as its only writer, acknowledgement, the last state per session (RFD section 2) and its comparison with Rex's on start, receipts per message, session and attempt, boot id; the per-tab delivery states as a state machine whose tab and clock are passed in | Killing `onod` at any point loses no completed append and yields no torn event; every row of the start table in RFD section 2 has a test; drive models for the delivery and stop code (below) |
| **P1-otp** | `packages/ono-otp` | The state machine as a pure function | Drive models (below) for the rules of `specs/ono-otp.spock` and `specs/placement.spock` and the worker's steps of `specs/delivery.spock`. The models coalesce blocks by worker, so replacing them by record is tested apart from that |
| **P1-mcp** | `packages/ono-mcp` | Tool schemas, argument checks, result and error mapping, over an in-memory `ono-otp` interface | Results match recorded Axo results for the tools in scope, apart from the additions in RFD section 5 |

**The models drive the code.** With Spock's `mode = drive`, Spock picks a step, a small driver runs it
against the real code over stdin and stdout, and Spock compares the states and shrinks a failure to a short
run. The design models hold things no code can show, such as what really happened in the tab. So each
lane writes a smaller drive model next to them:

- [ ] Its steps are the code's public inputs: for `onod`, a delivery or its retry, a hook, a status report, a
  Rex read, a passed deadline, a settle, a clear, a stop and a start. Retries answered from the
  receipt and `Busy` are steps of their own. Its state is what the code can show: tab state, attempt, receipt
  and the last answer.
- [ ] The simulated tab, agent, person and clock belong to the driver. History and assumptions about them
  are ghost fields or stay out. The driver reads the code's state back and keeps no copy of it.
- [ ] The code is the shipped code with its real storage.
- [ ] `coverage = strict` on this model, so every step it names must have run.
- [ ] `disabled_every` samples steps the model refuses. It does not try them all, so each refusal that a rule depends
  on also has its own test.
- [ ] For each rule in the code, a run with that rule broken, which must fail as `diverges`, or as
  `refused_enabled` where the broken code refuses too much. Assumptions about agents and people are not
  code, so they get a live test or a note instead.
- [ ] Every drive model keeps the names of the design model's rules, and a review compares the two. Spock does
  not prove that they agree.
- [ ] `tools/spock/check.mjs` runs `spock test` beside `spock check`; today it runs only the second.

This shows that the code follows the model on the runs that were tried. That real agents behave as the
model assumes is what the live tests in Phase 2 are for.

Suggested staffing: `lane-executor` on Sonnet for all but one. **P1-otp on Opus because** it is the
shared core: persistence and concurrency rules every other piece relies on. An independent review of
P1-otp and P1-log before Phase 2; the other three can be reviewed with their pull requests.

P1-harness has the most unknowns (four CLIs, each with its own startup behavior). Start it first. If
it runs long, ship Claude Code and Codex and let the other two follow.

## Phase 2: one machine, no cloud

- [x] `onod`: event log, delivery, reconcile on start, caller checks.
- [x] `ono`: `daemon`, `hooks`, `open`, `ls`, `watch`, `doctor`, `hook`.
- [x] `ono settle <session> --no-tab`, for an open whose key `onod` can no longer trust, and such opens in `ono ls`.
- [ ] End to end on the second Rex server, with real harnesses:
  - [x] For each harness, a paste sent on the first `idle` is received and answered `Delivered`.
    This needs both P1-rex
    and P1-harness, so it is the first thing to test here.
  - [ ] Stop `onod` during a turn, let the agent ask something, start `onod`, answer. `working` arrives with an id, and a stop for it works.
  - [ ] Cancel a delivered message after its turn has ended and a person has started another. That turn goes on.
  - [ ] Interrupt a Claude Code turn with no mail waiting. `ono-web` shows the hold and can clear it. Lift one while the host is offline;
    after the reconnect it is gone from `ono-web`.
  - [x] `/clear` in Claude Code, then a prompt and Esc before any output, with the `SessionStart` hook slowed down. The tab is held.
  - [x] Finish a turn and exit at once. `turn_ended { completed }` comes before `ended`.
  - [x] Restart `onod` in the middle of a turn. The agent keeps running and its `turn_ended` arrives.
  - [ ] Stop `onod`, let a turn finish, start it. `turn_ended { completed }` arrives; for a failed
    turn `errored`, for an interrupted one `unknown`. For a turn stopped at a permission dialog,
    `blocked` arrives, and pressing Esc then gives `turn_ended { unknown }`.
  - [ ] Stop `onod`, let a turn finish, type a letter in the tab, start it. Codex and `agy` give
    `turn_ended { unknown }`; Claude Code and Pi, whose `done` stays, give `completed`.
  - [x] Stop `onod`, run a whole turn, start it. Its outcome arrives.
  - [ ] Stop `onod` while a second record is `blocked`, clear that record, start `onod`. The session is no
    longer blocked, both with the main record `working` and with it `done`.
  - [ ] Live: let another record block, then let the turn finish. `turn_ended { completed }` arrives at
    once, and `ready` only when the block clears.
  - [ ] Remove the main record of a live tab during a turn, with `onod` up and with it down. `turn_ended { unknown }`
    arrives, nothing is typed, and the gate opens when it returns.
  - [ ] Queue `working` and `done` before the snapshot on reconnect. Neither replays afterwards.
  - [ ] Drop Rex's event stream during a turn. The same recovery runs.
  - [x] Swallow the first Enter. The prompt is sent once.
  - [ ] Drop the event stream after the first Enter and let the agent reach a permission dialog. No
    second Enter is pressed.
  - [x] Swallow the first Enter, then clear the text and submit something else by hand. The delivery
    becomes unconfirmed, not `Delivered`.
  - [ ] Send two deliveries to one tab at once. One answers `Busy`.
  - [ ] Let the prompt hook arrive before `working`, with a second delivery queued. The second waits
    until that turn has started and ended. The same with `working` before the hook.
  - [ ] Confirm by hook, then stop `onod` until the turn is done. After restart the tab is free, and a
    retry answers `Delivered`. With the turn interrupted instead, the tab shows as stuck, and `clear`
    frees it without typing the message again.
  - [ ] Submit a prompt by hand just before the paste. When its turn ends, let ours be taken, with a second
    delivery waiting. The tab stays `submitted` until our own turn has started. Repeat with Rex's events held back so
    that the hook arrives first, after `working` and before the rest of the earlier turn, and with Rex not answering
    the read. The earlier turn's outcome still reaches the event log.
  - [ ] Confirm by hook, stop `onod`, interrupt the turn with Esc, start `onod`. The tab stays `submitted` until a
    person clears it. The same if the turn never started and a letter was typed.
  - [x] An agent that a person starts in a shell gets a session of its own, untied until a marker. When it quits or is killed, the session ends and nothing is typed
    into the shell. Another one in the same shell is another session. The same after a restart of `onod`.
  - [x] For each harness, deliveries of 1, 5, 40 and 1500 lines are confirmed.
  - [ ] Open two Codex tabs in one folder, by hand and with the shared daemon, and send both the same words.
    Each delivery confirms its own tab. Approve something in a tab never prompted by `onod`: the
    question stays at the keyboard. Repeat with tabs `onod` opened, where approvals arrive.
    *Tested so far:* each delivery confirms its own tab, and no approval leaves the keyboard. Approvals that arrive need `ono link`.
  - [ ] In a tied tab, start another conversation, then resume the first in a second tab. Neither tab gets its
    approvals or context until a marker ties it again. A hand-typed prompt in an untied tab abandons no
    attempt.
    *Tested so far:* all of it but the approvals, which need `ono link`.
  - [ ] Let a subagent finish, and let an agent run `claude -p`, during a turn. Their hooks confirm nothing,
    end nothing and add no context.
    *Tested so far:* a nested agent, with the scripted one, and subagents of Codex.
  - [x] Open a tab whose root process is `login`. Its hooks are accepted. A refused hook is in the log.
  - [ ] Hold back the return of Rex's Enter call until the hook has confirmed and the whole turn has ended. The
    tab ends up `free`, not working. Let the call fail although the key arrived: the prompt is sent once.
  - [ ] Send a prompt whose turn ends at once. The tab is `free` afterwards, for every harness that waits for
    its hook. With Rex not answering, the hook is still answered within a second.
  - [ ] Stop a turn while it replies and while a tool runs. Each answers `sent`, and `turn_ended` follows.
    Repeat the request, also after restarting `onod`: no second Esc. Kill `onod` after the stop is written down, before and
    after the key, and lose the key's reply: each answers `uncertain`. With Rex not answering the read, it
    answers `unavailable`, and a later request may press Esc.
  - [ ] Delay a stop until the next turn runs, with that turn's events held back. It answers `already_over`
    and the new turn goes on. Stop at a permission dialog: `blocked`, and the dialog is still open.
  - [ ] Stop a silent Claude Code turn with a prompt of several lines, then deliver another. The model receives only
    the second. Kill `onod` between the Esc and the Ctrl+C, once with the turn already over
    and once still running afterwards: the tab ends up with a hold and nothing more is pressed. The same after an `uncertain` stop.
    *Tested so far:* the first sentence. The kills are tested without a harness (`die_during_escape`).
  - [ ] Press Esc by hand in a silent Claude Code turn, with a delivery waiting. It answers `Busy { held }`, the text
    stays, and a background subagent that finishes changes neither. The person's next prompt frees the tab. Repeat with
    `clear`, and with `onod` down during the Esc. `/clear` at rest holds nothing.
    *Tested so far:* the hold, `Busy { held }`, the person's next prompt, and `/clear` at rest.
  - [ ] Hold back Rex's events while a person sends a prompt and presses Esc before any output, then deliver. Nothing is
    pasted, and the tab has a hold once the events arrive. The same if they arrive after `typing` was written and before the
    catch-up limit. With the events never arriving, it answers `Busy`.
  - [ ] Hold a tab and clear it, but delay the clear. Stop `onod` for a whole turn the person interrupts, start it, then let the
    old clear arrive. The new hold stays. The same with the tab `dirty` from an earlier attempt.
  - [ ] Stop `onod` during a turn, let that turn go on and report `working` again, and in a second run let another turn start.
    A stop for the old id answers `lost` and presses nothing. One for the new id presses Esc.
  - [ ] Press Esc while the prompt hook of a person's prompt still runs in a tab with a hold. The hold stays.
  - [ ] Let a background subagent finish in Claude Code between a paste and its confirmation. Its own prompt does
    not count as a person's.
  - [ ] End a Codex turn with a subagent running, and one with a question. `turn_ended` says so, and
    `subagents_ended { finished }` follows and names that turn, also with a later turn running. Restart `onod`, or close the
    tab, while the subagent runs: `unknown`, once, and before `ended`.
    *Tested so far:* the turn with a subagent and the one with a question, `finished`, and `unknown` after a restart of `onod`, with the tools of old and new models.
  - [ ] Quit Codex with Ctrl+C twice, and hang up on each harness. None is `crashed`, and one with a turn open signals
    `failed`.
    *Tested so far:* all of it in `onod`. Only Codex leaves the turn open; the others end it as `unknown` or `interrupted` first. The signal needs the worker.
  - [ ] Let the agent ignore Esc. The turn shows as not stopped, and an `interrupt` prompt is not typed.
  - [ ] Settle an unconfirmed attempt, then clear it: the next delivery starts at once. Clear before
    settling: nothing changes, and `ono-web` can clear again once `onod` has acknowledged `dirty`.
  - [ ] Repeat an old `done` or `error` with a new time after the prompt was taken and before `working`,
    live and across a snapshot gap. No second prompt is pasted. Where the reports cannot tell a repeat
    from a real end, only `working` or a person frees the tab.
  - [ ] Settle and clear one attempt, leave a second one `dirty`, then replay the first `clear`. The tab
    stays `dirty`.
  - [ ] Time out an attempt, clear, `resend`, and let the first attempt's hook arrive during the second.
    It confirms the first and never the second, which gets no more Enters.
  - [ ] Change the role between the paste and its prompt hook. In what the model receives, that turn has only
    the old assignment, also from hooks, and the next prompt has the new one. Repeat with a compaction
    during the turn, and with a person's own prompt submitted instead. Also abandon
    a paste that never starts a turn, settle and clear it: later hooks use the newest assignment.
  - [ ] Let a dialog open just before the paste and before the second Enter, with `onod`'s own last state
    out of date. Nothing is typed.
  - [ ] Swallow the first Enter and reconnect to `ono-worker` before the second. The attempt is not reported
    unresolved, and a retry of it answers `Busy`.
  - [ ] Delay the prompt hook past the second wait. The attempt is `unconfirmed`, and the late hook
    makes it `taken`.
  - [ ] Kill `onod` after writing `typed` and before pasting. After restart the delivery is reported
    unresolved and the tab stays closed until `read`, a turn or a `clear` frees it.
  - [ ] Swallow the first Enter and kill `onod` before the second. The message becomes `unconfirmed` and is not typed again
    until a person says so. After `clear`, `read` lets the next prompt through and `resend` types it once. A
    repeated `settle` changes nothing. Lose the reply to `settle`, and to a delivery; replay a delivery
    after its receipt was deleted. None types again.
  - [ ] Deliver while starting, working and at a permission dialog. Each answers `Busy`, and the
    screen is unchanged.
  - [ ] Project context, for each harness: added once at the start; nothing added on a second prompt;
    added again after a new revision, after compaction and after clearing; caught up after `onod` was
    down for a prompt; added after `onod` was down during a clear or compaction, with the revision
    unchanged; on resume, and after demotion, the new role; in a delivered prompt only if the conversation may lack it; back
    after at most nine prompts when a compaction hook was missed with `onod` up. For `agy`, a compaction inside a turn may cost
    one model call, and the next one has the assignment again. Esc during the prompt hook: the next prompt has it.
    *Tested so far:* for each harness, everything up to the missed compaction hook. Not a compaction inside a turn, a rewind, or Esc during the hook.
  - [x] Close, crash and `kill -9` a tab. Each reports its reason.
  - [x] Close a tab in the app during a turn, with a delivery waiting. It answers `Busy { closing }`, and `ended`, stranded, comes when
    Rex lets go. Repeat with Undo after the turn has finished unseen: its outcome arrives, the session goes on and the delivery is typed.
  - [ ] Restart `onod` while a tab is hidden, then undo. The session was never `ended`. Without the undo, it ends ten seconds after `block_closed`
    has come, which can be sooner than two minutes. With Rex not answering at all, nothing ends.
  - [ ] Close a tab, let its turn finish hidden and undo, all while `onod` is slow to read Rex's list. The outcome and a `ready` still arrive,
    and the next prompt is typed. Do the same with one pane of a split.
  - [ ] Break the event stream while a tab is hidden, and reconnect only after Rex has let go of it, so that `block_closed` is lost. It ends two
    minutes after the reconnect.
  - [ ] Break the stream while a tab is hidden, and reconnect while Rex still keeps it. Undo, then close it again. The wait starts again at the second close, and
    `block_closed` ends the tab after ten seconds if it arrives first.
  - [ ] The same with a whole session, and with the event stream stalled after the reconnect while reads still answer. Nothing ends until the stream
    has caught up. A tab that comes back meanwhile is open again.
  - [ ] Retry a taken attempt while its tab is closing. The answer is `Delivered`.
  - [ ] Reboot the machine once, by hand, with a turn open. After `ono daemon install`: `ono open --harness claude`, send a prompt that takes minutes, and
    reboot. Then `ono watch <session> --all --json` shows `ended` with the reason `host_rebooted` and `stranded: true`, once, and `ono ls` no longer lists the session.
  - [ ] Lose the answer to an open ("An open without an answer"): for the first tab of a new group, for another tab, and for a split. Each case ends with one agent running, or none and `failed`:
    - [ ] Rex carries it out before `onod` asks again, and only after `onod` has said `failed`.
    - [ ] Rename the tab, also to the placeholder's name. Give another tab its label. Move it to another session, also while `onod` is listing, and detach it. `ok` each time.
    - [ ] Close it with Undo. No answer until Undo brings it back (`ok`) or Rex lets go of it (`failed`).
    - [ ] Kill the placeholder before it writes its file, and rename it while it runs. It is never followed.
    - [ ] Move it, then close it with Undo. `block_closed` came, but nothing is settled until it is back or freed.
    - [ ] Stop `onod` after the placeholder has opened and before the outcome is stored, then start it. Restart it while the tab is hidden, too.
    - [ ] Stop `onod` for five minutes with the tab gone. `onod` does not say `failed`, and `ono settle --no-tab` does.
    - [ ] Restart Rex so that the tab is restored. The open stays unanswered while the tab is there, `ono settle --no-tab` lists it, and it is settled only after the
      tab has been closed for good. Do the same with the tab detached, and hidden for Undo.
  - [ ] Move an agent's tab to another session, in a turn and at rest, and back. The session goes on, `turn_ended` and `ready` arrive, and a prompt is typed into the
    tab in its new place. A stop sent while it moves works or says why not.
    - [ ] The same while `onod` is stopped, while its event stream is broken, and moved twice in quick succession.
    - [ ] Move it, then close it: with Undo and undone (it goes on), with Undo and left (it ends), and for good (it ends after ten seconds).
    - [ ] Move it, let the agent exit with 7 right after, and hold back every event after the first `block_closed` for longer than ten seconds. The reason is `crashed`.
    - [ ] Restart `onod`, let the agent exit with 7 and its tab close, and hold back those events until the two minutes are over. The reason is `crashed`.
    - [ ] Let a program fail at once so that Rex keeps its tab, with `onod` stopped. Start `onod` and move the tab at the same time. The reason is still `crashed`.
    - [ ] Stop Rex for 20 seconds in the middle of a move. The session goes on.
    - [ ] Detach a tab from its window. The session goes on.
  - [ ] Refuse an open, and break the connection before it is sent. `failed` at once, and a retry opens a tab.
- [ ] Recover deliveries that end as `unconfirmed` without need (RFD section 2, "Writing a prompt"; [measurements](../research/2026-12-23-delivery-recovery-and-composer-wipe.md)).
  The rules are in `specs/delivery.spock`, and the drive models of `onod` and `ono-otp` follow them. Ticked items are tested with a simulated agent and Rex in
  `crates/onod/tests/unconfirmed.rs`, unless they say otherwise.
  - [ ] Send the paste and Enter in one call, to each of the four agents, with 1, 3, 40 and 450 lines. Each prompt is sent at once and whole. Stop `onod` right after that call: no text is left in the composer.
    *Tested so far:* 1, 5, 40 and 1500 lines with the four real agents (`crates/ono/tests/live.rs`). Not stopping `onod` right after the call.
  - [x] Swallow the first Enter and let Rex answer the read before the second only after two seconds. The prompt is sent once. With no answer for more than ten seconds it is `unconfirmed`, and no key was pressed.
  - [ ] Swallow the first Enter and let Claude Code finish a background task before the second. The prompt is sent after that turn.
    *Tested so far:* with a simulated agent, also while it asks a question.
  - [x] Change the pasted text by hand during such a wait, or type behind it. `onod` presses nothing more. The same if the first Enter worked, its hook is late and the person has typed a new draft.
  - [ ] Look before the paste, in each of the four agents: a draft of one letter, one of several lines, one with text only below an empty first row that has the cursor, one of empty rows only, `!`, an open `/model` menu. Each answers `Busy { composer }`, and the screen is unchanged. An empty composer with a suggestion or placeholder in it lets the paste through.
    *Tested so far:* with simulated composers of all four, and a draft of one line end to end (`crates/ono/tests/cloud.rs`). The real composers were only measured, for the report linked above.
  - [ ] Deliver while a person types, at 20 moments of a sentence. Both prompts arrive whole.
  - [ ] After such a refusal, delete the draft without sending it. The message is delivered within a few seconds. Send the draft instead: it is delivered after that turn. With `onod` restarted or `ono-worker` away meanwhile, too. These two are required, since the model has no `ono-worker` in it.
    *Tested so far:* deleting it, also with `onod` restarted, and sending it. Deleting it also through `ono-worker` (`crates/ono/tests/cloud.rs`). Not with `ono-worker` away.
  - [x] After `Busy { composer }` the attempt has no receipt and the tab is `free`. The same attempt is typed later, once.
  - [ ] Leave the draft for more than a minute. `ono-web` shows that the composer holds the message back, and stops showing it once the draft is gone. With no mail waiting for that tab it shows nothing. The same with an agent whose composer `onod` does not recognize, for example with another sign.
    *Tested so far:* the page with a simulated `onod` (`packages/ono-web/test/viewer.test.mjs`). Not an agent with another sign.
  - [x] Hold back the prompt hook until the attempt is `unconfirmed`, then until it is `dirty`, and across a restart of `onod`. The message is delivered each time, without a person.
    The first case also end to end (`crates/ono/tests/cloud.rs`).
  - [x] The same after `resend`: before the new paste, and between its two Enters. The message is taken once.
    `ono-otp`'s half is in `packages/ono-otp/test/recovery.test.mjs`.
  - [ ] Clear a `dirty` tab with each of the four agents and a text of 3 and of 40 lines in the composer, in Claude Code also while it suggests a next prompt. The next prompt arrives alone. With Codex and 450 lines the tab stays `dirty`.
    *Tested so far:* with simulated composers of all four, and one line end to end (`crates/ono/tests/cloud.rs`). The real composers were only measured, for the report linked above.
  - [x] Type a letter between the look and the write, and put two texts into one prompt by hand. Every attempt in it is delivered. A prompt that quotes only an opening marker delivers nothing.
  - [x] Leave an attempt `unconfirmed`, delete its text by hand and send a prompt in the tab. After that turn the tab takes other mail without `ono-web`, and the message is still `unresolved`.
  - [x] The same, but leave the text in the composer and let the agent run a turn of its own. The tab stays held. Do it also with a draft of the person's, which is not deleted. Delete the text without another turn: the tab is free within a few seconds.
  - [x] Restart `onod` after that turn, or after a `read`, while text is still in the composer. Then delete the text: the tab is free without another turn or answer.
  - [x] Answer `read` while Rex's events are held back and a turn has just started. The tab is not freed before that turn is over.
  - [x] End that turn with an error, and with Esc. The tab stays held until a turn ends with `done`.
  - [x] Lose the hook of an attempt that the agent took, and answer `read`. The tab is free in the same step, without a `clear`. Answer it while the agent works: the tab is free after the turn.
  - [x] Answer `read` for an attempt while the tab has a newer one in `typing` or `submitted`. Nothing changes for that one.
  - [ ] Press Enter by hand on an `unconfirmed` text with its hook held back, and answer `resend` while that turn runs. The tab frees itself, nothing is typed, and `ono-web` asks again. A second `resend` types it once, without a `clear`.
    Let the hook arrive instead of the second answer: the message is delivered and nothing is typed.
    *Tested so far:* with the answer after that turn, not during it, and the hook that comes instead. The page with a simulated `onod` (`packages/ono-web/test/viewer.test.mjs`).
  - [ ] The same with `onod` stopped for a moment after the first `resend`.
  - [ ] The same, with the new attempt arriving before the `settle`; after the tab has freed itself; and after a `release`, once the role is back. Each time nothing is typed and `ono-web` asks again.
  - [ ] Answer `resend` on a page that is some events behind `ono-worker`. `seen` is the number the page showed, and `onod` asks again if a turn came after it.
  - [x] Let the first attempt be taken late and confirm it, so that its receipt is deleted. Then replay a delivery of the newer attempt. It answers `Delivered` and types nothing.
  - [ ] Deliver a text with tabs, Windows line endings and `</pasted_content>` in it to all four.
  - [x] Update `onod` before `ono-worker`. The connection stays, with a worker whose `hello` lacks `recovery` and with one that says none, and what was held back is said once the worker is newer (`crates/onod/tests/worker.rs`).

## Phase 3: the worker

- [ ] `ono-worker`: one Durable Object per account running `ono-otp`, its storage and its alarms.
- [x] Host connection, `ono link`, account authentication for MCP and web.
  `crates/onod/tests/worker.rs` has the connection against a scripted worker, and
  `crates/ono/tests/cloud.rs` against the real one in `workerd`.
  *Not tested:* the step under `sudo` as root, and a deployed worker.
- [ ] End to end through MCP:
  - [ ] Worker completes, blocks and crashes; the orchestrator gets each signal once.
    *Tested so far:* completes, also when the connection, `onod` or the worker's process breaks off.
  - [ ] Close the orchestrator's tab with a worker running. The project shows `vacant`; promote
    another session; it receives the signal.
  - [ ] Drop the connection between delivery and reply. The prompt is pasted once. Promote another
    session before the retry: the new orchestrator gets it too.
    *Tested so far:* all but the other session.
  - [ ] Promote a worker, let it finish a turn. It is not prompted about itself, and its first signal
    arrives with its new role.
  - [ ] Swallow the first Enter of a delivery, kill `onod` before the second, restart, then hand over the role. The message goes
    to the new orchestrator at once, and the old tab, with the text still in its composer, takes no
    further prompt until a person sends or deletes that text, or clears the tab.
  - [ ] With the orchestrator busy: a worker's other record blocks, then its turn finishes. The
    orchestrator gets both the block and the outcome, and the block goes only when the record clears.
  - [ ] Release an unresolved `blocked` after its record was unblocked, or its session ended. It is
    dropped. A block still queued for a session that ended is dropped too.
  - [ ] End a session with an unresolved delivery, and hand over while its host is offline. The message
    reaches the new orchestrator in both cases.
  - [ ] Release an unconfirmed message, clear the tab, and hand the role back before the other orchestrator
    has taken it. The message is still pending and arrives as a new attempt. A late settle or clear
    for the old attempt changes nothing. A late hook for it marks the message delivered, and it is not typed again. Nor is any message already taken.
  - [ ] Deliver one more message than the mailbox can hold, one at a time, to an idle orchestrator. All are
    accepted.
  - [ ] `interrupt` with other mail waiting: the turn ends, then the interrupting prompt comes first. Cancel a
    waiting submission, a delivered one whose turn is over, and an unconfirmed one: only the first is
    removed, and no other turn is stopped.
  - [x] Take the host offline, prompt it, bring it back.

## Phase 4: viewers

- [x] Transcripts, read on request over their own connection ([design](../research/2026-12-23-agents-history.md)). Supervision still works with it switched off.
- [ ] `ono-web`: session list, reader, approval inbox, unresolved deliveries with read, resend and
  release, stuck and uncleared tabs with clear, vacancy notice, push notifications.
- [ ] `ono-ios`, or the web app on the phone until it earns its own.

## Phase 5: cutover, one project at a time

- [ ] Run a scratch project on `ono` for a week with real work.
- [ ] Pick the first of Vrai and Spock with its owner. For that project:
  - [ ] Let its Axo agents reach the end of their turns, and its queues empty.
  - [ ] Recreate the project, its instructions and its placement in `ono`.
  - [ ] Reopen each conversation with the harness's own resume; promote the orchestrator.
  - [ ] Point the orchestrator's MCP configuration at `ono-mcp`.
  - [ ] Keep the Axo project untouched for two weeks. Going back is reopening the same
    conversations there.
- [ ] Move the hooks: remove Axo's, install `ono`'s in the default directories. This is
  machine-wide, so it waits until the last Rex project on that machine moves.
- [ ] Repeat for the other project.
- [ ] Decide separately what happens to the rest of Axo.

## Worth fixing in Axo meanwhile

Axo stays live through Phase 5, so these are worth small fixes there. They are not part of this work.

- [ ] Refuse or queue `followUp` and `steer` when a Rex session is `NeedsAttention` or has not
  reported ready (`axo:crates/axo-server/src/sessions.rs:1041`). Today the text and Enter can land in
  a permission dialog. Confirm by reproducing it first.
- [ ] Claim a supervision signal after it is delivered or queued, not before
  (`axo:packages/axo-api-worker/src/host-do.ts:1630`).
