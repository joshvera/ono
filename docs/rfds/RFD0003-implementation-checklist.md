# RFD 0003 implementation checklist

For [RFD 0003](RFD0003-tab-adoption-and-rename-sync.md). Nothing starts before the RFD is accepted. A (names) comes before B (adoption), which needs its reads, its writes and its session file.

## Before code

- [x] Labels, titles, events and attribution measured with Rex 1.1.0-preview.2 ([measurements](../research/2026-12-23-tab-adoption-and-rename-sync.md)).
- [x] `specs/adoption-and-rename.spock` checked, with a control for each rule.
- [x] Review by another model, accepted after one revision. Section 5 of the RFD has answers.
- [ ] The Rex app: what a rename by hand, a dragged pane and Undo send. If a rename there does not send `window_label_changed`, section 2 changes.
- [x] Whether Rex carries out `session.set_window_label` after its client is gone, and how late. The RFD assumes four minutes at most. If never, `lost_labels` still has to cover a write whose answer was lost. It does, up to 149 ms later in 300 tries, and not after a pause of five seconds ([measurements](../research/2026-12-23-tab-adoption-and-rename-sync.md)).
- [x] `Intl.Segmenter` and `RGI_Emoji` in `workerd`. The format was tried only in Node.js. Both work there as in Node.js.

## A. One name

- [x] `HostFeature` gets `names` and later `adopt`. To a host that names one of them, `ono-worker` says `hello { features, adopted }` first on each connection, before assignments and commands. `adopted` is empty until B. Deployed before an `onod` that uses it.
- [x] `onod` sends `renamed` only after a `hello` with `names`. Tests: with a worker that says no `hello`, agents of `ono` and adopted ones are served as before, and a rename waits on file until a newer worker says it.
- [x] `ono-otp`: make a label from a name and an emoji, and read one. Test: for any label that Rex can hold, the label of what was read is the same. One that is too long is cut between two graphemes, also in a family emoji, and has at most 128 code points. The emoji
  has at most 16 code points, not UTF-16 units.
- [x] `ono-otp`: `Session.renamesTaken`, the input `renamed`, the effect `name` on a change of name or emoji and for each session on a connection. A stored state without the field reads as 0.
- [x] `ono-rex`: `window_label_changed` with the revision of its `session_view_changed`, the window and its label in a read, `set_window_label` that returns the revision, `window_label` in `new_window`. Block labels stay as they are.
- [x] `ono-rex`: that revision is the next one of the same Rex session. Tests: block events and events of another session in between; a second label event or the end of the session before it, after which `session.view` is read. A burst of renames causes no read of its own for
  each, beside the one that `session_view_changed` causes today.
- [x] `onod`: `agreed`, `wanted`, `renames`, `untaken`, `lost_labels`, `window` and `holds` in the session file. The write is stored before it is sent. A file without them follows section 3 of the RFD.
- [x] `onod`: one write at a time, events wait for its answer, and the comparison after a gap. The last known revision is stored with its Rex session, an event of any other session is not compared, and a window in another one is read again.
- [x] `onod`: a refused write. `not_found` and `conflict` wait for the next read of the tab. `bad_request` is logged and not repeated for that name.
- [x] `onod`: a `name` that comes before its tab is open is kept, as an early assignment is. Test: `agents_update` while `agents_create` still opens the tab.
- [x] `onod`: a session file without `renames` waits for the first read of the tab and the first `name`, in either order, and writes and reports nothing before (section 3 of the RFD).
- [x] Tests for that, each with Rex there first and with `ono-worker` there first: agent and tab have different names, and the agent's wins; the agent has none, and the tab's is reported; a person renames the tab between the two, and that is reported. Then the tab is renamed once
  more, and the rename counts.
- [x] `onod`: each of `lost_labels` is stored with Rex's `instance_id`, the boot id and its end after four minutes on the clock that stops during sleep. Tests: `onod` restarts within the time and after it, Rex restarts, the machine reboots.
- [x] `onod`: a moved pane, a detached one, and two agents in one window. Tests: the first of the two ends, or moves away. The label stays, and the next rename is the second agent's. With a default label the second gets its name on the tab at once. The same after a restart of `onod`. A detached pane that comes back is the second one.
- [x] A drive model that runs `onod`'s part against `specs/adoption-and-rename.spock`, as for the other specs.
- [x] The host commands `agents_create` and `agents_wake` carry a `label`, and `onod` opens the tab with it as `window_label`. It is stored with the key before the open, as `agreed`. **This and `agents_update` end `Window …` for agents of `ono`.**
- [x] Tests with a real Rex, each on the window's label in `session.view` and not the block's: `agents_create` with name and emoji, with one of them, and with neither; `agents_wake` after a rename; `agents_update` of a running agent. The label is there in
  `window_created`, and nothing is reported.
- [x] Test: with `splitWith` the window keeps its label, and the new agent its name.
- [x] Test: an open is repeated after its answer was lost, and the agent was renamed in between. There is one tab, it ends up with the new name, and nothing is reported.
- [x] Test: a label that Rex refuses. The agent starts, in a tab with the default label.
- [x] Test: agents opened by an older `onod` get their names on their tabs after the update. A tab that a person named, with an agent that has no name, keeps it.
- [ ] Tests with a real Rex: each control of `Tab` in the spec, except the one about an early name, has a test that fails without its rule. So far `crates/onod/drive/names.spock` has a fault for each rule that is `onod`'s, with a simulated Rex, and the tests with a real one were not run against those faults.
- [x] The race of the measurements, with `onod` as one of the five clients: no rename is reported that no other client made.
- [x] Test: `onod` is killed between storing a write and its answer, before and after Rex has carried it out. In both cases tab and agent agree, and nothing is reported.
- [x] Test: a person moves the window to a Rex session with a lower revision and renames it there. The agent gets the name.
- [x] Test: both sides are renamed while `onod` is down. Then the same with only one of them.
- [ ] With the four real agents: titles and `/rename` leave the agent's name alone. Measured in Rex, and tested with a scripted agent that sets its title all the time.
- [x] Tool descriptions: `agents_update` renames the tab too.
- [x] `ono-otp`: a rename without an emoji keeps the agent's, and the answer has it. Clearing the label clears both. The label of what a rename makes of an agent reads as the same label, however long it is.
- [x] `onod`: a rename that such a correction went over is reported. Tests: before and after the answer, two writes in a row, after a restart, and not for `agents_update`.
- [x] A drive of the spec's `Tab` through `onod` and `ono-otp` together, with older versions of either, and a control for each new rule.
- [x] Tests with a real Rex: a person's second rename beside the correction, sixty times with other delays; a restart before and after the answer; one correction is one write; from `ono-worker` to the tab and back.
- [x] `ono-otp`: the agent's emoji is known in front of a name also if it is no `RGI_Emoji`, such as a bare gear or a word. Test: a label that shows it is left alone, for each of these.
- [x] `onod`: every rename that has waited for an answer is told, not only the last. Tests: with the log on disk, and with a real Rex, a label that is cleared and typed again beside a correction.
- [ ] The same by hand in the Rex app.

## B. Adoption

- [x] `onod`: `found` with the whole list, on each connection and after each change, only after a `hello` with `adopt`, and without tabs that are `closing`. An unknown folder is `null`. Agents that are not adopted
  keep no events for sending. Files of theirs that have ended are removed, after a minute.
- [x] `onod`: `agents_adopt` draws the line in one write: adopted, the log from 1 with what is true now, new event ids and a new id for the open turn, which `resting` names too, `working` before `resting`, `blocked` and `ready`, nothing owed for
  subagents, `agreed` from the command, `wanted` from a `name` that came before, `renames` at 0. `sent` and `mute` of the connection start over. Then a `tab_hold` for each hold.
- [x] `onod`: the answers in section 1 of the RFD. A repeat changes nothing. No answer while the tab is `closing` or unread. `failed` only for a session that has ended or is unknown.
- [x] `hello` lists what is adopted, and `onod` follows it. Before it `onod` sends no `found` and holds back only the events of agents that a person started and that have no mark on file. Test: an adopted agent that has ended is not found again.
- [x] `ono-worker`: `found` of another host is dropped, like `tab_holds`, and so is each session in it that `ono` has already, on any host. The connection stays open. `agents_adoptable` leaves such sessions out also if the list is older than the adoption. Test: an agent whose adoption has
  failed is not offered before the next list.
- [x] `ono-otp`: the list per host, the command `agents_adopt` in one transition with project, role and supervision, `already_managed`, and a failure that ends and forgets the session. The role only if it is vacant, and only with a project. `understands` covers `agents_adopt`, and a host without `adopt` fails a pending one when it connects.
- [x] Tests for supervision: an agent adopted with the role is not supervised by it, and is after another one takes the role; a `supervisor` given with the role is registered; the agent itself is refused as its `supervisor`.
- [x] Tests for "Adopting twice": each row of the table, matching and not; a repeat after a person has renamed the tab; while the first call has no answer yet; an agent that `ono` opened; one that has ended.
- [x] `ono-otp`: `agents_delete` of a live adopted agent is `unsupported`, and so are `agents_wake` and `agents_create` with `sessionId` for any adopted one.
- [x] `ono-mcp`: `agents_adoptable` and `agents_adopt`. `ono-web`: the list and the button.
- [x] `adopt` and `adopt_result` between `onod` and `ono-worker`, accepted only for sessions on the list of that host. A bad name or emoji, a session that is managed, unknown or on another host is an `error` in the answer. Test: after each of them the connection is still open.
- [x] `ono adopt` ends well only when the line is drawn. Tests: the agent quits after it was registered; the connection breaks before the answer and after it; the worker is too old; the same call twice, where the second succeeds too and does not wait.
- [x] `ono adopt`, and `ono ls` that tells `(by hand)` from adopted. Tests: it cannot name a project or a role, and without an argument it finds the agent that runs it, also in Codex with `--no-daemon`. With the shared
  daemon it says that it cannot tell.
- [x] `ono-otp`: name and emoji, each from the call or else from the label. Test: the four rows of the RFD.
- [x] `ono-otp`: `starting` until the command is answered, and not longer. Test with an agent that is held and one that is suspended.
- [x] Test: the `name` of an adoption is handled before its command. The tab gets it.
- [x] Test: an adoption fails after its first event has arrived, and the agent is adopted again in the same turn. All its events arrive.
- [x] Tests: each control of `World` in the spec has a test that fails without its rule. Checked once by breaking each rule in a copy of the source (11 changes in `onod`, 5 in `ono-otp`). Unlike `names.spock`, no drive repeats that in CI.
- [x] Tests: adopt an agent at rest, in a turn, waiting for approval, suspended, and one that quits before the command arrives, each with the orchestrator role too.
- [x] Tests of what is true at the line: a hold after Esc is shown and can be cleared; a resting turn signals `completed` once, with the new id of the turn, and leaves a `superviseOnce` in place; an open block signals; subagents of an earlier turn signal nothing when they end, nor after a gap.
- [x] Test: a tab is hidden, or `onod` has just started, when the command comes. It is answered when the tab has been read, and `failed` only if the agent is gone.
- [x] Tests: an older `onod` connects before and after the answer, then a new one. Another account is linked. In each case the agent is either managed and followed, or back on the list. The older `onod` is simulated: by its messages, and by a session file without its marks. No older binary was run.
- [x] Test: two callers adopt one agent into two projects at once. The second gets `already_managed`, and the project of the first has it.
- [x] Test: the connection breaks before and after the answer to `agents_adopt`, and `onod` restarts in between. No turn after the line is lost, and none before it signals.
- [x] With the four real agents (a stand-in for their models), and two Codex tabs on one shared daemon: adopt one as orchestrator during a turn. The end of the turn signals to nobody but its supervisor, its first prompt carries the role, and the other tab gets nothing.
- [x] RFD 0001: the parts that this one changes.
- [ ] With the Rex app: adopt an agent in a tab that a person closes and brings back with Undo. Tested with another client of Rex that does the same.
