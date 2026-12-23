# RFD 0003 implementation checklist

For [RFD 0003](RFD0003-tab-adoption-and-rename-sync.md). Nothing starts before the RFD is accepted. A (names) comes before B (adoption), which needs its reads, its writes and its session file.

## Before code

- [x] Labels, titles, events and attribution measured with Rex 1.1.0-preview.2 ([measurements](../research/2026-12-23-tab-adoption-and-rename-sync.md)).
- [x] `specs/adoption-and-rename.spock` checked, with a control for each rule.
- [ ] Review by another model. The open questions in section 5 of the RFD have answers.
- [ ] The Rex app: what a rename by hand, a dragged pane and Undo send. If a rename there does not send `window_label_changed`, section 2 changes.
- [ ] Whether Rex carries out `session.set_window_label` after its client is gone, and how late. If never, `lost_labels` still has to cover a write whose answer was lost.
- [ ] `Intl.Segmenter` and `RGI_Emoji` in `workerd`. The format was tried only in Node.js.

## A. One name

- [ ] `ono-worker` answers the handshake with `ono-features`. `HostFeature` gets `names` and later `adopt`. Deployed before an `onod` that uses them.
- [ ] `ono-otp`: make a label from a name and an emoji, and read one. Test: for any label that Rex can hold, the label of what was read is the same.
- [ ] `ono-otp`: `Session.renamesTaken`, the input `renamed`, the effect `name` on a change of name or emoji and for each session on a connection. A stored state without the field reads as 0.
- [ ] `ono-rex`: `window_label_changed` with the revision of its `session_view_changed`, the window and its label in a read, `set_window_label` that returns the revision, `window_label` in `new_window`. Block labels stay as they are.
- [ ] `onod`: `agreed`, `wanted`, `renames`, `untaken`, `lost_labels`, `window` and `holds` in the session file. The write is stored before it is sent. A file without them follows section 3 of the RFD.
- [ ] `onod`: one write at a time, events wait for its answer, and the comparison after a gap. The last known revision is stored with its Rex session, and a window in another one is read again.
- [ ] `onod`: a refused write. `not_found` and `conflict` wait for the next read of the tab. `bad_request` is logged and not repeated for that name.
- [ ] `onod`: a `name` that comes before its tab is open is kept, as an early assignment is. Test: `agents_update` while `agents_create` still opens the tab.
- [ ] `onod`: a session file without `renames` reports nothing before the first `name` and takes the count from it. Test: an older `onod` runs in between, then a person renames the tab.
- [ ] `onod`: `lost_labels` is cleared after two minutes on the clock that stops during sleep, or when Rex has another `instance_id`.
- [ ] `onod`: a moved pane, a detached one, and two agents in one window.
- [ ] A drive model that runs `onod`'s part against `specs/adoption-and-rename.spock`, as for the other specs.
- [ ] The host commands `agents_create` and `agents_wake` carry a `label`, and `onod` opens the tab with it as `window_label`. It is stored with the key before the open, as `agreed`. **This and `agents_update` end `Window …` for agents of `ono`.**
- [ ] Tests with a real Rex, each on the window's label in `session.view` and not the block's: `agents_create` with name and emoji, with one of them, and with neither; `agents_wake` after a rename; `agents_update` of a running agent. The label is there in
  `window_created`, and nothing is reported.
- [ ] Test: with `splitWith` the window keeps its label, and the new agent its name.
- [ ] Test: an open is repeated after its answer was lost, and the agent was renamed in between. There is one tab, it ends up with the new name, and nothing is reported.
- [ ] Test: a label that Rex refuses. The agent starts, in a tab with the default label.
- [ ] Test: agents opened by an older `onod` get their names on their tabs after the update. A tab that a person named, with an agent that has no name, keeps it.
- [ ] Tests with a real Rex: each control of `Tab` in the spec, except the one about an early name, has a test that fails without its rule. The race of the measurements, with `onod` as one of the five clients: no rename is reported that no other client made.
- [ ] Test: `onod` is killed between storing a write and its answer, before and after Rex has carried it out. In both cases tab and agent agree, and nothing is reported.
- [ ] Test: a person moves the window to a Rex session with a lower revision and renames it there. The agent gets the name.
- [ ] Test: both sides are renamed while `onod` is down. Then the same with only one of them.
- [ ] With the four real agents: titles and `/rename` leave the agent's name alone.
- [ ] Tool descriptions: `agents_update` renames the tab too.

## B. Adoption

- [ ] `onod`: `found` with the whole list, on each connection and after each change, only to a worker that knows `adopt`, and without tabs that are `closing`. Agents that are not adopted
  keep no events for sending. Files of theirs that have ended are removed.
- [ ] `onod`: `agents_adopt` draws the line in one write: adopted, the log from 1 with what is true now, new event ids and a new id for the open turn, nothing owed for
  subagents, `agreed` from the command, `wanted` from a `name` that came before, `renames` at 0. `sent` and `mute` of the connection start over. Then a `tab_hold` for each hold.
- [ ] `onod`: the answers in section 1 of the RFD. A repeat changes nothing. No answer while the tab is `closing` or unread. `failed` only for a session that has ended or is unknown.
- [ ] `ono-worker` sends `adopted` first on each connection, and `onod` follows it. Until then `onod` sends no `found` and no event of an agent that a person started.
- [ ] `ono-otp`: the list per host, the command `agents_adopt` in one transition with project, role and supervision, `already_managed`, and a failure that ends and forgets the session. The role only if it is vacant. `understands` covers `agents_adopt`, and a host without `adopt` fails a pending one when it connects.
- [ ] `ono-otp`: `agents_delete` of a live adopted agent is `unsupported`, and so are `agents_wake` and `agents_create` with `sessionId` for any adopted one.
- [ ] `ono-mcp`: `agents_adoptable` and `agents_adopt`. `ono-web`: the list and the button.
- [ ] `adopt` and `adopt_result` between `onod` and `ono-worker`, accepted only for sessions on the list of that host.
- [ ] `ono adopt`, and `ono ls` that tells `(by hand)` from adopted. Tests: it cannot name a project or a role, and without an argument it finds the agent that runs it, also in Codex with `--no-daemon`. With the shared
  daemon it says that it cannot tell.
- [ ] `ono-otp`: the name and emoji from the label if the call gives none. `starting` until the command is answered, and not longer. Test with an agent that is held and one that is suspended.
- [ ] Test: the `name` of an adoption is handled before its command. The tab gets it.
- [ ] Test: an adoption fails after its first event has arrived, and the agent is adopted again in the same turn. All its events arrive.
- [ ] Tests: each control of `World` in the spec has a test that fails without its rule.
- [ ] Tests: adopt an agent at rest, in a turn, waiting for approval, suspended, and one that quits before the command arrives, each with the coordinator role too.
- [ ] Tests of what is true at the line: a hold after Esc is shown and can be cleared; a resting turn is told as resting; an open block signals; subagents of an earlier turn signal nothing when they end, nor after a gap.
- [ ] Test: a tab is hidden, or `onod` has just started, when the command comes. It is answered when the tab has been read, and `failed` only if the agent is gone.
- [ ] Tests: an older `onod` connects before and after the answer, then a new one. Another account is linked. In each case the agent is either managed and followed, or back on the list.
- [ ] Test: two callers adopt one agent into two projects at once. The second gets `already_managed`, and the project of the first has it.
- [ ] Test: the connection breaks before and after the answer to `agents_adopt`, and `onod` restarts in between. No turn after the line is lost, and none before it signals.
- [ ] With the four real agents, and two Codex tabs on one shared daemon: adopt one as coordinator during a turn. The end of the turn signals to nobody but its supervisor, its first prompt carries the role, and the other tab gets nothing.
- [ ] RFD 0001: the parts that this one changes.
