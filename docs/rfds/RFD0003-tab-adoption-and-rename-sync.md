# RFD 0003: adopting a tab, and one name for an agent and its tab

- Status: Draft
- Date: 2026-12-23
- Checklist: [RFD0003-implementation-checklist.md](RFD0003-implementation-checklist.md)
- Model: [`specs/adoption-and-rename.spock`](../../specs/adoption-and-rename.spock)
- Measurements: [2026-12-23-tab-adoption-and-rename-sync.md](../research/2026-12-23-tab-adoption-and-rename-sync.md)
- Changes RFD 0001: "Which tab a hook belongs to", and what `agents_update` does

## Summary

`onod` already finds an agent that a person started in a tab, and follows its turns. `ono ls` shows it as `(by hand)`. `ono-worker` does not know it, so nobody can prompt it, file it in a project or make it
the orchestrator. And a name given in `ono` never shows on a tab, nor the other way round: an agent that `ono` itself has opened as `docs-orchestrator` stands in Rex as `Window 7347bf50`.

1. **`agents_adopt` registers such an agent** with `ono-worker`, with a name, a project and a vacant orchestrator role if asked, in one step. The tab stays as it is, and the adoption itself types nothing.
2. **An agent and its tab have one name**, from the moment the tab opens. A person who renames the tab renames the agent, and `agents_update` renames the tab.

The rule behind 1: **an adoption names an agent, not a tab, and counts from one line on.** What the agent did before the line is not reported.

The rule behind 2: **a name changes only because somebody renamed something.** `onod` keeps the last label that both sides agreed on, and knows its own writes. Titles, moves, restarts and repeats are not
renames.

## 1. Adopting

### What can be adopted

An agent for which `onod` has a session with `by_hand`. Its id stands for the agent's process. So a command that comes late finds that agent or none, never the next one in the same shell.

| The tab | |
|---|---|
| An agent at rest, at work, or waiting for a person | can be adopted |
| An agent suspended with Ctrl+Z | can be adopted. Nothing is typed until it has the foreground again, as today |
| A tab that is `closing` | is not on the list until `onod` has read it again. It may be closed with Undo |
| A shell without an agent | is not on the list. There is nothing to adopt |
| An agent that `ono` opened, or that has been adopted | is managed already, see "Adopting twice" |

`onod` tells `ono-worker` what it has found: `found { host, agents: [{ session, harness, workspace, label }] }`, the whole list on each connection and after each change. It replaces the last one, like `tab_holds`.
`ono-worker` drops it when the host goes offline. `workspace` is `file://<host>/<path>` as in a `Session`, or `null` if Rex does not tell the folder. The `Session` then gets `file://<host>/`. Nothing is ever opened there, since `ono` cannot wake
an adopted agent.

The list is what a host says, and it can be old. So `ono-worker` leaves out each session that `ono` has already, whichever host it is on, and those of a list that names another host, like `tab_holds`. It does so when the list is read too, so that an agent is not offered
again before the next list. After a failed adoption the agent leaves the list until `onod` sends another. `onod` sends no events of an agent that is not adopted, and keeps none for sending.

### The step at `ono-worker`

`agents_adopt` is one transition, like `agents_create`: the `Session`, its project, its role and its supervision, or nothing. It is refused if

- the agent is on no list: `not_found`. If its host is offline: `unavailable`;
- the project is missing or archived;
- it asks for the role without a project: `invalid_argument`;
- `supervisor` is missing or has ended, as in `agents_create`, or is the agent itself: `invalid_argument`, as in `agents_supervise`;
- it asks for the role and the project has an orchestrator: `orchestrator_protected`.

**An adoption fills a vacant role and never takes one over.** For that, adopt the agent into the project and then call `projects_orchestrate` with `promote`. So a tab that turns out to be gone costs no project its orchestrator.

**Name and emoji.** The agent starts with what the tab's label on the list says (section 2), and what the call gives replaces it, each on its own, as if `agents_update` came right after. For a tab called `🔥 Old name`:

| `name` | `emoji` | The agent, and its tab |
|---|---|---|
| not given | not given | `🔥 Old name`: nothing is written |
| `lead` | not given | `🔥 lead` |
| not given | `🧭` | `🧭 Old name` |
| `lead` | `🧭` | `🧭 lead` |

Neither can be empty, as in `agents_update`.

**Supervision.** With a project, the orchestrator's role supervises the new member, unless `supervisor` says otherwise, as in `agents_create`. **An agent that takes the role itself gets no such supervision**, since an orchestrator does not supervise itself
(RFD 0001). If it is replaced later, `projects_orchestrate` adds it, as for any other. A `supervisor` that the call names is registered in both cases.

`requested` is `{ model: null, effort: null }`, since nobody asked `ono` for either.

Then `ono-worker` sends the host command `agents_adopt { session, label }`, and repeats it on each connection until it has an answer. `label` is the one from the list (section 2).

### The line at `onod`

On the first `agents_adopt` for a session, `onod` stores in one write that it is adopted, and **starts its log over with what is true now**:

- `working` for the open turn, then `resting` with the new id of that turn if it was reported as resting, `blocked` for each open block, and `ready` if the gate is open, in this order. The sequence starts at 1, but every id is new, that of
  the open turn too. `ono-otp` drops an event with an id that it has seen, and it may have seen this turn in an adoption that failed. What the connection remembers of the session (`sent`, `mute`) starts over as well.
- What is owed for subagents of earlier turns is dropped. Otherwise they would signal when they end, or as lost at the next gap.
- After that, a `tab_hold` for each hold there is, as on a connection. Without it a Claude Code tab with a prompt back in its composer would take no mail, and nobody would see why.

A `name` that came before is stored in the same write (section 2). These are messages that `ono-otp` knows already. Then:

- A turn that ended before the line wakes nobody. One that is open at the line is shown, can be stopped, and signals when it ends.
- A block that is open at the line signals, because somebody has to answer it now.
- A turn that rests at the line signals `completed` at once: it has stopped, but its background jobs still run. A development server can keep it open for good, and then nothing else would ever be said. Neither uses up a `superviseOnce`: only a turn that completed does (RFD 0002).

The answer:

| | |
|---|---|
| The session is adopted already, also if it has ended since | `ok`, and nothing else happens. Events without an acknowledgement stay, the end among them |
| It has not ended | `ok`, with the line |
| It is `closing`, or `onod` has not read it since a start or a gap | none yet. It comes when `onod` knows |
| It has ended, or `onod` does not know it | `failed`. `ono-otp` then ends and forgets the session, as after a failed open, and a role it had is vacant again |

Whoever called `agents_adopt` sees `starting` until then, and `not_found` after a failure, as with `agents_create`. After `ok` the status is never `starting`. An agent at rest with a shut gate sends no event at the line, so for an adopted one
`sessionStatus` has to go by the answer and not by `sequence`.

If mail waits for the role that the agent has filled, it is typed when the agent is ready, as for any new orchestrator.

### Which agents `ono-worker` has

The first message on each connection is `hello { features, adopted: [{ session, pending }] }`, before any assignment or command. `features` is what this `ono-worker` knows (section 3), and `adopted` all its agents on this host that a person started and that have not ended. `onod` follows it:

- An agent on it that is not pending is adopted, whatever the file says. An older `onod` may have lost the mark. No line is drawn, and the log goes on.
- A pending one stays as `onod` has it, since the command follows.
- Any other **that has not ended** is no longer adopted and goes back to `found`. So nothing special has to happen when a session is erased or the machine is linked to another account. One that has ended is not found again. Its file goes a minute after
  its events are acknowledged, so that a repeated `agents_adopt` still gets its `ok`, or at once when one is refused.
- **An agent that goes back to `found` keeps its log, and `onod` goes on writing it.** If the first account is linked again, it lists the agent, and misses nothing. For the account in between it is like any other on the list.

`onod` waits for `hello` only with what depends on it: it sends no `found` before, and no event of an agent that a person started and that has no mark on file, but keeps those. **An agent with the mark is served at once**, like one that `ono` opened. So with an older `ono-worker`, which
says no `hello`, nothing stands still.

### Adopting twice

The session is its own key, so `agents_adopt` takes no `idempotencyKey`. If `ono` has the agent already, whether it opened it, adopted it, or still waits for the answer, each argument is compared with **what is true now**:

| Argument | Matches if |
|---|---|
| any that is not given | always |
| `name`, `emoji` | the agent has exactly that |
| `projectId` | the agent is in that project |
| `orchestrator: true` | the agent has the role in its project. `false` always matches |
| `supervisor` | that agent supervises it. `null` always matches |
| `superviseOn`, `superviseOnce`, `superviseDelivery` | the supervision by `supervisor`, or without one by the role, has that option |

- **All match:** the answer is the agent, with `adopted: false`.
- **One does not:** nothing changes, and the call is refused with `already_managed`, which shows the agent as it is. `agents_update`, `projects_move`, `projects_orchestrate` and `agents_supervise` change an agent that `ono` has.
- **It has ended:** `session_ended`, as for any other command.

So of two orchestrators that adopt one agent, the second learns that it was too late. A repeat can be refused although the first call worked, if a person has renamed the tab in between or a `superviseOnce` is used up. That costs a look at the agent. A wrong
`adopted: false` would cost a signal that nobody gets.

### What stays as it is

- **The agent stays untied** until a prompt with `onod`'s marker is confirmed (RFD 0001, "Which tab a hook belongs to"). Until then its approvals stay at the keyboard and no hook adds context. An adopted
  orchestrator learns its role with the first prompt it gets, since each one carries the assignment.
- **Codex's shared daemon** changes nothing. Status events name the tab, and only a marker ties a conversation to it.
- **The tab is a person's.** `agents_delete` for an adopted agent that has not ended is refused with `unsupported`: it would close the person's shell too. When the agent has ended, it can be archived or erased.
- **Its conversation cannot be resumed by `ono` yet.** `onod` opens tabs with its own configuration for each harness. The person's agent may have used another one, where the conversation is, and `onod` cannot tell. So `agents_wake` and
  `agents_create` with that `sessionId` are `unsupported`.

### Who can adopt

| Way | |
|---|---|
| MCP | `agents_adoptable` lists what can be adopted, by host. `agents_adopt { agentId, name?, emoji?, projectId?, orchestrator?: boolean, supervisor?, superviseOn?, superviseOnce?, superviseDelivery? }` |
| `ono-web` | The same two: a list "Started by hand" and an Adopt button with name, project and role |
| `ono adopt [SESSION] [--name N] [--emoji E]` | Without `SESSION`, the agent in whose tab it runs, by process ancestry |

`ono adopt` **cannot give a project or the role**. An agent can run `ono` (RFD 0001, section 6), and one without `ono`'s MCP tools must not get into a project by a shell command. What is
left makes an agent visible to the account that the machine is linked to, and gives it a name, which `rex window rename` does too. `projects_move` and `projects_orchestrate` do the rest.

Behind Codex's shared daemon the ancestry of a process does not lead to its tab. There `ono adopt` without `SESSION` says so and does nothing.

It is the first command that a host sends for itself:

1. `onod` sends `adopt { request, session, name, emoji }`, with `null` for what is not given. There is no field for a project or a role.
2. `ono-worker` answers `adopt_result { request, error }`, with `null` if the agent is registered. It takes only sessions on the list of the host whose token the connection has. **A bad value is an answer, not a broken message:** a name that is too long or blank, an
   agent that is on no list, one of another host, or one that is managed already and has another name gives an `error`. The connection is closed only for JSON that is no `adopt` at all, as everywhere.
3. The host command `agents_adopt` follows, and `onod` draws the line.

**`ono adopt` succeeds only after step 3.** Both ends of it are in the same `onod`, so it can wait for that. An agent that `onod` has as managed already gets no line, so there it succeeds with step 2. If the agent quits in between, it fails and says so. If the connection breaks after step 1, it says that the outcome is not known and names `ono ls`, which
shows it. Without a `hello` that names `adopt` it fails at once. Nothing is kept for later.

The list tells `ono-worker` the folder and label of each agent a person starts, adopted or not. It goes to the person's own account, over the connection that carries their other sessions.

## 2. One name

### Which label

Rex has three names for what a person sees as one tab:

| | |
|---|---|
| **The window's label** | The name on the tab, and the only one that this RFD sets and reads. Rex calls it `Window` and eight digits until somebody gives it another |
| The block's label | Belongs to one pane, `shell` by default. It never shows as the name of the tab. `onod` sets it only for its placeholders, as before |
| The terminal's title | What the program prints with OSC 0 or 2. It changes neither label |

`onod` opens tabs without a window label today, which is why they are all called `Window …`. The name never gets that far: the host commands do not carry it.

| When | The window's label |
|---|---|
| `agents_create`, `agents_wake` | is the agent's emoji and name from the start, see "Opening" |
| `agents_adopt` with a name or emoji | becomes that |
| `agents_adopt` without | stays, and the agent is called what it says, see "At an adoption" |
| `agents_update` | becomes the new one |
| A person renames the tab | is theirs, and the agent gets it. If it has no emoji, the agent's comes back in front of it, see "A rename without an emoji" |
| `onod` is updated while agents run | A tab without a name gets its agent's, see section 3 |

### What a label says

`ono-otp` makes the label from the agent's `emoji` and `name`, and reads one back. `onod` only compares labels.

- **Label:** emoji, a space, name. Control characters become spaces, and the ends are trimmed. Inner spaces stay. Over 128 code points it is cut between two graphemes, so that it has at most 128 with the `…` at its end.
- **Reading:** if the label begins with one emoji (`RGI_Emoji`, at most 16 code points, like the tools' input), a space, and then something else, that is the emoji and the rest is the name. Otherwise all of it is the name, and the emoji is empty.
- **The label of what was read is the same label.** So `ono` leaves what a person has typed as it is, with the one exception below.
- **No name is `null`** in every message that has a label. In Rex it is the default, `Window 1a2b3c4d`. `onod` knows that from the window's id and translates both ways. Clearing the label clears name and emoji. An agent
  without either leaves the default there.

A name from a tab can be 128 code points long. The limit of 80 is for the tools' input. **Only a person clears a name, in Rex.** `agents_update` takes no empty name or emoji today, and this RFD does not change that.

### A rename without an emoji

**An agent keeps its emoji when a person renames its tab to a name without one.** The tab then gets that emoji, a space and the new name. So `ono` corrects a label that a person has typed, which is a deliberate exception: the emoji
marks the agent among the tabs, and a new name does not say that it should go.

| The agent | A person types | Agent and tab |
|---|---|---|
| `🔥 Fix login` | `ono` | `🔥 ono` |
| `🔥 Fix login` | `🧪 ono` | `🧪 ono`, as typed |
| `🔥 Fix login` | `🧪ono` | `🧪 ono`. An emoji in front counts here without the space too, or the agent would get two |
| `🔥 Fix login` | `🧪` | the emoji `🧪` and no name, as typed |
| `🔥 Fix login` | nothing: the label is cleared | neither name nor emoji |
| `Fix login`, without an emoji | `ono` | `ono`, as typed |
| `⚙ Fix login` | `⚙ ono` | `⚙ ono`, as typed. The tools take any text of up to 16 code points for an emoji, and this gear is none for Unicode without its variation selector. In front of a name the agent's own one counts, whatever it is |

A symbol that is no `RGI_Emoji` is known only as long as the agent has it. With another one, or none, it is part of the name, as in "Reading" above.

**So a rename in Rex can no longer take away only the emoji.** `agents_update` takes no empty emoji either. What is left is to clear the whole label, which clears both, and then to type the name.
So `ono-worker` has to hear of both renames. `onod` tells each one, also if several have waited for the same answer from Rex. While there is no connection to `ono-worker` only the last is kept, and then the emoji stays.

`ono-otp` decides this when it takes a rename, from the emoji that the agent has at that moment. Its answer is the `name` that it sends anyway, now with the emoji in it, and `onod` writes it since it differs from `agreed`. There is
no new message. The label that comes of it reads as itself, so there is nothing more to correct and no loop.

### Whose name counts

`ono-worker` holds the name, and **the last rename to reach it wins**. For each agent `onod` stores:

| | |
|---|---|
| `agreed` | the last label that it wrote, read or reported |
| `wanted` | the label that `ono-worker` wants |
| `renames`, `untaken` | how many renames it has reported, and whether the last one is still without an answer |
| `is_theirs` | whether `wanted` is a person's last rename, perhaps with the emoji that `ono-worker` has kept, and not a name from `ono` |
| `lost_labels` | labels that it asked for without getting an answer |
| `window`, `holds` | the window and its Rex session, and whether it shows this agent's name |

**A person renames the tab.** `onod` sees a label that is neither `agreed` nor its own. It counts one more, stores the label as `agreed` and `wanted`, and sends `renamed { session, count, label }`, again on each connection until
it is taken. `ono-otp` takes each count once and answers with `name { session, label, taken }`.

**`agents_update`, or an adoption with a name.** `ono-worker` sends `name { session, label, taken }`, and does so for every session on each connection. If `taken` is behind `renames`, a rename is still on its way and
will decide, so `onod` ignores the message. Otherwise it stores `wanted`, and writes if that differs from `agreed`.

**A `name` can come too early**, since `onod` carries out host commands beside other messages. Before the tab is open, `onod` keeps it as it does an early assignment. Before the line, `onod` knows the session already, so there the name is kept
with the session and not applied. It becomes `wanted` in the write that draws the line, and goes if the adoption fails.

**One write at a time.** `onod` stores the write, sends it, and leaves label events alone until the answer. The answer's `revision` then sorts them: up to that revision they are older or its own, and later ones are
somebody else's. So a person's rename that Rex took just before an `agents_update` is overwritten, as with any two people at once. Each `window_label_changed` gets its revision from the
next `session_view_changed` **of the same Rex session**, whatever events of blocks or other sessions come in between. If another `window_label_changed` or the end of the session comes first, `ono-rex` reads the label and its revision with `session.view`.

**A correction gives way.** Nobody asked for the write that puts an emoji back, and Rex cannot write a label only if it is still the one that was read. So it can go over a newer rename: a person types `one`, and then `two` just before
`🔥 one` arrives. Rex tells of `two` all the same, with a revision between the last one that `onod` knew before the write and that of the answer. If `is_theirs` was set for that write, `onod` reports such a label as a rename. `agreed`
stays what the tab shows, so the answer, `🔥 two`, is written. Several writes can follow each other before Rex has told of all that they went over, so `onod` keeps the revisions of each, in memory, until those events have come, the
window moves or has had another owner, there is a gap or somebody uses `agents_update`.

A rename that a correction went over is still lost if the connection to Rex breaks before `onod` has heard of it, or if `ono-rex` gets two labels in a row without the revision between them and reads the view instead. The tab then has the emoji and the name before.
The person sees that and can type it again.

**Revisions belong to one Rex session.** An event of another session than the one stored with the window is not compared at all. When the window has moved to another, `onod` reads the label again and goes on from the revision of that read.

**A refused write** is not in `lost_labels`, since Rex did nothing. After `not_found` or `conflict` `onod` waits until it has read the tab again: it is hidden, or has moved. A label that Rex calls bad is logged and not tried again until the name changes.

**After a gap** in the connection to Rex, or a restart, `onod` reads the label:

| The label now | |
|---|---|
| is `agreed` | Nobody renamed the tab. `onod` writes `wanted` if that is another one |
| is in `lost_labels` | Its own write got through. The same |
| is something else | A person renamed the tab. `onod` reports it |

If both sides were renamed meanwhile, the tab's name wins: its rename reaches `ono-worker` last, and it is the one the person has in front of them.

Rex may still carry out a request after its connection was lost. So a label in `lost_labels` counts as `onod`'s for four minutes, as RFD 0001 assumes for opens, or until Rex has restarted. It is stored
with Rex's `instance_id`, the boot id and the end of its four minutes on the clock that stops during sleep. If either id is another one after a restart of `onod`, the label is dropped at once. Otherwise the time goes on where it was. A person who types exactly that text in that time may see it replaced. The same goes for one who clears the label and types a name during a gap: `onod` sees only the name, so the emoji stays.

### What is not a rename

- **Titles.** `onod` does not read them for this. Codex puts the first prompt in its title, and `agy` puts its last reply in its status. `/rename` in Claude Code or Codex names the conversation, not the agent.
- **Block labels**, and the label of a Rex session.
- **Another window.** If the agent's pane has moved, the label is another window's. A window with the default label takes the agent's name. One that has a name keeps it, and the agent keeps its own, until somebody renames
  either. Then both have that name. A rename in the moment before `onod` has seen the move counts as
  the window's own name. One that is changed there and back during a gap cannot be seen. Without a window there is nothing to write.
- **A second agent in the window**, in a split. The window belongs to the first of `ono`'s agents in it, and the second has its name only in `ono`. `holds` is on file, so that stays so after a restart. When the first has ended or moved away, the second is in the
  same position as after a move: **a label that is there stays** until somebody renames either side, and only a default label is replaced at once.
  A pane that is detached, or closed as long as Undo can bring it back, has moved away too. If it comes back, it is the second one now. That is on file as well, or after a restart it would count as the owner again.
- **A label never says which agent is in a tab** (RFD 0001, section 2). Only the block id does.

### At an adoption

The command has the label from the list. `onod` takes that as `agreed`, so a rename since then is one like any other:

| `agents_adopt` | The tab was not renamed since the list | It was |
|---|---|---|
| with neither | The agent gets the tab's name and emoji | It gets the new ones |
| with a name, an emoji or both | The tab gets the new label | The person's rename wins. If it has no emoji, the agent keeps the one from the call or the list |

The list and the adoption itself read a label as it is: one without an emoji is an agent without one. A rename since the list comes after the adoption as an ordinary rename, so "A rename without an emoji" holds for it.

`renames` starts at 0 with the line, as `taken` does with the new `Session`.

Before the adoption renames only change the list.

### Opening

The host commands `agents_create` and `agents_wake` get a `label`, which can be `null`. `onod` gives it to `session.new_window` as `window_label`, so the tab never shows another name.

- **`onod` stores the label with the key of the open, before it asks**, as `agreed` and `wanted`, with `renames` at 0. Otherwise the first read would take `onod`'s own label for a person's.
- **An open that is repeated keeps its first label.** For a key that it knows Rex answers with the tab of the first time and ignores the new label. If the agent was renamed meanwhile, that is a `name` like any other, and the
  tab gets it once it has been read.
- **A label must not keep an agent from starting.** Rex refuses the whole open for a label that is too long or has a control character, and for `null`. So `onod` leaves `window_label` out for `null`, and also for a label that Rex would
  refuse, which it logs.
- **With `splitWith`** there is no new window, and Rex ignores a label there. The window shows the name of the agent that was there first and keeps it: `holds` is false.

An older `onod` ignores `label`, and its tabs keep the default. A session that has ended keeps its name in `ono`, and its tab the label. Neither follows the other any more.

## 3. Old versions

- `onod` names `adopt` and `names` in `ono-features`. Without `adopt` there is no list, so nothing can be adopted. Without `names`, `ono-worker` sends no `name`.
- `ono-worker` closes the connection on a message that it does not know. So **it says in `hello` what it knows**, and `onod` sends `found`, `adopt` and `renamed` only after a `hello` that names `adopt` or `names`. An older `ono-worker` says no `hello`. Then renames wait on file,
  `ono adopt` says that the worker is too old, and all else is as before.
- `hello` is a message and not a header of the `101` answer, since nobody has measured whether Cloudflare's edge lets such a header through. An older `onod` ignores a message that it does not know, and `hello` goes only to one that names `adopt` or `names`.
- **An `onod` without `adopt` connects while an adoption has no answer:** the adoption fails. That `onod` would never answer, and would send the whole log, old turns too.
- **It connects after an adoption:** it sends the events of that session as of any other. It drops the fields of this RFD when it writes the session file. The next `onod` learns from `adopted` which agents it has.
- **A rename without an emoji** needs no new feature name. An older `ono-worker` drops the emoji from the agent, as before, and the tab stays as typed. With an older `onod` the emoji stays and comes back on the tab, since writing a `name` that differs is what it does
  already. It only loses a rename that such a write goes over. A session file without `is_theirs` reads as `false`, so the first correction after an update can still go over a newer rename.
- **A session file without `renames`** has no `agreed` either. `onod` needs two things for it: the first read of the tab, whose label becomes `agreed` and is no rename, and the first `name`, whose `taken` becomes `renames`. Counting from 0 would make the next rename look like a
  repeat. **They can come in either order, and before both are there `onod` writes and reports nothing.** Then:
  - If the `name` came second, `onod` reads the tab again and compares as after a gap. So a rename since the first read is reported.
  - Otherwise the `name` names the tab. So **agents that run already get their names on their tabs** when `onod` is updated, without being opened again.
  - If the `name` is `null` and the tab has one, that is reported instead, so that a tab a person named keeps it. This cannot undo a clearing: only a person clears a name, in Rex, and then the tab has none.

## 4. What the model checks

`specs/adoption-and-rename.spock` has two models without common state. Both assume that messages of one connection arrive in order. Lost and repeated events are in `ono-otp.spock`.

**Adoption:** two agents one after the other in one tab, three turns, people who adopt from an old list, a tab that is hidden for a while, two lost connections, and an older `onod` that runs in between.
**One name:** three renames by either side, two lost connections to Rex or to `ono-worker`, one move, and requests that Rex carries out after their connection is gone. A restart of `onod` is the loss of both.

Ten models are searched in full and hold:

| Model | States | Shows |
|---|--:|---|
| `adoption` | 1,111,301 | An agent that is managed is not adopted again, and only the one that was meant is; no turn from before the line signals, and none after it is lost; an agent in a hidden tab is not given up; an open turn is known; nobody gone is shown alive or holds the role; the role comes with the adoption |
| `adoptions_are_answered` | 66,904 | Each adoption is confirmed or fails, if a hidden tab comes back or is closed. With one turn |
| `rename_sync` | 273,380 | `onod` never takes its own label for a person's; the last rename to reach `ono-worker` decides; at rest the tab and the agent have one name; if only one side renames, its last one stands; after a gap a person's rename wins; a rename without an emoji leaves the agent the one it has |
| `named_at_opening` | 852,714 | The same from `agents_create` or `agents_wake` on, with and without a name, in a tab of its own or a split, if either side renames before `onod` has read the tab, and if the open had to be repeated |
| `named_at_adoption` | 951,447 | The same from an adoption on, with and without a name that comes before or after the line, and with a rename since the list |
| `named_after_an_upgrade` | 163,925 | The same for an agent that an older `onod` has opened or followed, with and without a name on either side, whether Rex or `ono-worker` is there first |
| `the_tab_moves_once` | 3,953,081 | The same if the pane moves to a new window or to one with a name, or the window to another Rex session |
| `both_sides_settle` | 78,002 | When the renames, moves and losses are over, the messages end too: there is no loop, of corrections neither. With two renames and one loss |
| `beside_an_older_worker` | 160,173 | An `ono-worker` that drops the emoji: that is all that differs |
| `beside_an_older_onod` | 203,520 | An `onod` that does not look for what a correction went over: tab and agent still end up with one name, and the emoji stays |

Eight more, `driven_…`, are what the shipped code is driven through: `crates/onod/drive/rename.mjs` runs `onod::names` and `ono-otp` together, with a simulated Rex and a simulated person, for each step of the model. They leave out steps, never rules. What Rex says while a write has no answer is
given to `onod` before that answer, and then counts as one step. Twelve
broken copies of that code must differ from them.

Thirty-one more each drop one rule and must fail:

| Rule dropped | What breaks |
|---|---|
| An adoption names the agent, not the tab | the next agent in the shell is adopted |
| The log starts over at the line | old turns wake the orchestrator |
| The line is drawn once | a repeated command loses a turn |
| The open turn is told | the agent is shown at rest while it works |
| `onod` says that an agent is gone | it stays in the project, and can hold the role, for good |
| `onod` waits for a hidden tab | an agent that comes back is given up |
| `ono-worker` says which agents it has | after an older `onod`, an adopted agent's turns are lost |
| A second adoption changes nothing | one agent is adopted twice |
| The role comes in the same step | the agent is a plain worker first |
| A new tab gets the agent's name | the agent has a name and its tab is called `Window …`, as today |
| `onod` knows what label it opened a tab with | that label undoes an `agents_update` |
| A repeated open keeps its first label | the same |
| A tab with a name keeps it if the agent has none | updating `onod` clears what a person has typed |
| The answer's revision tells whose event it is | an own label comes back as a rename |
| Events wait for the answer | the same |
| Labels without an answer are remembered | the same, after a lost connection |
| Revisions belong to one Rex session | a rename after a move is not seen |
| A refused write waits for the next read | it is tried again without end |
| After a gap, compare with `agreed` (two models) | if the tab always wins, an `agents_update` is undone; if `ono` always wins, a person's rename is |
| A rename counts once | a repeated one undoes a newer name |
| The first read of a tab is no rename | if `ono-worker` is there before Rex, an old label undoes the agent's name |
| A lost count is learned from `ono-worker` | a new rename counts as a repeat, and is undone |
| A name from before a rename is ignored | the rename is lost |
| An early name is kept | the name given with an adoption never reaches the tab |
| A title is not a name | the agent is called what a program printed |
| An agent keeps its emoji | a rename to a name without one takes it away |
| `ono-worker` answers with the emoji | the agent has it and its tab does not |
| A correction gives way | a person's second rename is lost |
| A move is not a rename | the agent gets another window's name |
| A repeated rename says what the first one said | the same, if the pane moved in between |

Eleven show that the interesting cases happen, such as an emoji that comes back, one that a person takes away with the whole label, a rename that a correction went over, a first `name` before and after the first read of the tab, a turn that is open across the line, an orchestrator that is gone before the line, and renames on both sides of a gap.

The model found that a rename has to be repeated as it was first sent, and not with the label of now. A review of the first draft found the early names, the revisions of another Rex session, the lost count and the hidden tab, which
that draft had left out of the model. A second review, by another model, found that Rex and `ono-worker` can be there in either order after an update.

The model also found that a correction can go over two renames in a row, so that one pair of revisions is not enough, and that every write that repeats a person's own name has to give way, not only one that adds an emoji.

**Not modeled:** holds, blocks, resting turns and subagents at the line, which are left to tests; how labels are made and read, which the model takes to be exact (one name stands for "the same without its emoji"); labels that would make Rex refuse an open; two agents in one window; a pane without a window, and more than one move; who supervises whom; `hello` as a message of its own; `promote`; `ono adopt`; linking to another account, so no control
shows that a mark has to be removed; labels that Rex calls bad; restarts of Rex; the four minutes, which are an assumption about Rex. That titles are not read is true by construction, and its model only shows what would happen.

## 5. Questions

The review by another model agreed with these answers:

| | |
|---|---|
| Which rename wins across a gap? | The tab's, even if `agents_update` came hours later. It is the name that the person sees, and without clocks that both sides trust the order cannot be known. One exception: a rename in Rex while an older `onod` ran is overwritten, since that `onod` kept no `agreed` to tell it by |
| Does clearing a label clear the agent's name? | Yes. Otherwise a person cannot take a name away in Rex |
| Does a rename without an emoji take it away? | No, as decided on 2026-12-25. Until then it did. The price is that `ono` corrects a typed label, and that only clearing it takes an emoji away |
| Does the list go to `ono-worker` without being asked for? | Yes. Otherwise only `ono adopt` can adopt, and an orchestrator cannot find the tab that a person means |
| Is the rule for a moved pane worth its price? | Yes. Otherwise dragging a pane renames an agent |
| Can an adopted agent be let go without ending it? | Not in this RFD. It needs an answer to what happens to its mail, its supervision and its role |

Open: **are four minutes enough** for a lost request? RFD 0001 assumes them for `session.new_window`, without a measured limit. It is measured for `session.set_window_label` before any code.

## 6. Found on the way

Rex now keeps a closed tab for up to ten minutes if a client asks for that. `onod` gives up after two (`UNDO_MS`, `ABSENCE_MS`), so a tab could come back after its session has `ended`. RFD 0001 says that two minutes are a margin over
"about a minute", not a measured limit. What the app asks for has to be measured, and is not part of this RFD.

## Alternatives

- **Closing the tab and resuming the conversation in a new one.** `ono` would have an ordinary session. But it ends a turn that is running, loses the person's shell and does not work without a known conversation.
- **Replaying the agent's whole log.** It needs no line, but each old turn would wake the orchestrator.
- **A snapshot message** with the turn, the blocks and the gate. It says the same as the events at the line, and `ono-otp` would need a second way to take them in.
- **`agents_create` with the id of the tab.** Its other fields (prompt, model, placement, workspace) mean nothing here.
- **Suppressing echoes by text or for a time.** Five clients in a race showed the same text from somebody else in 458 of 3,000 renames, and no time is right for a slow machine.
- **Only one direction.** Then the other name is wrong as soon as somebody uses it.
- **Marking `ono`'s tabs in the label.** People could edit the mark away, and labels prove nothing.
