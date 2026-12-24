# Shared project state, and what others do

Researched on 2026-12-23 for two questions: whether `ono-sendai` should own a shared board like vrai's `TASKS.md`, and how its supervision
compares with other tools. Source was read at the commits listed under [Sources](#sources); nothing from those projects was run.

## Answer

1. **Do not build a board now. Keep the convention, and fix it.** Vrai's board fails today because it copies facts that Git, GitHub and
   `agents_list` already know. Moving the same text into `ono-worker` would keep every one of those errors and give them an API.
2. **Shrink it to what no command can print:** decisions, interface handoffs, ownership, declared bases, and where the evidence is. Give
   every file one writer, commit it, and push it. That adds history and reaches other hosts, with nothing to build.
3. **If that stops being enough, build `projects_notes`:** a few small keyed notes per project, read all at once, each written only against the
   revision that was read. Never injected, never a wake. The shape and the triggers are [below](#if-we-build-it).
4. **Spend the effort on supervision instead.** The best thing to take from others is a watch on a pull request that wakes the orchestrator
   *role*. After that come the role timer RFD 0001 already wants, and a required last line in worker reports.
5. **We are not in new territory on wakeups.** T3 Code and Plannotator both wake a coordinator without polling. Plannotator even hands the
   coordinator from one agent to another, so RFD 0001's "nobody else here addresses results to a role" needs a footnote.

## The case study: vrai's board

Vrai keeps a `TASKS.md` next to the product repository. It was read twice on 2026-12-23; the second copy was about 22,000 bytes. The board lives in a
private repository and this one is public, so its text, lane names and commits are left out.

**What is wrong in it.** At least eight entries disagreed with GitHub, all of the same kind:

- merged pull requests still shown as open, some of them listed as merged at the top of the same file;
- pull requests closed and replaced, still marked "open, merge after" another one;
- a lane shown as starting whose fix had already merged;
- a review shown as pending on a pull request that had merged more than six hours before the board was last saved;
- a "merged" list with three missing.

Some of those rows may be meant as history. A new reader cannot tell, and the new reader is who the board is for.

**What is right in it, and exists nowhere else.** Interface handoffs between lanes (commit, file digest, what changed, how to check it), work that
needs an owner, the declared base of a wave, which commit another lane must stay paired with, and why a design was exceeded and when that was
approved. No transcript search gives you these in one read.

**What is about to be lost.** Some evidence is cited as a checksum file under `/private/tmp`. That is one machine's temporary directory: a digest
of something that will not be there.

**How it is stored.** The directory is a Git repository with a remote, but the board is untracked in it. So there is no history, no conflict check,
and no copy on another host. An older append-only log beside it passed a megabyte. A shared file fails both ways: overwrite it and you lose history,
append to it and nobody can read it.

So the load on the board is real, but it is two loads. One is a cache of other systems, and it is stale. The other is a handoff record, and it works.

## Which layer holds what

The test for the third row: **if a command can print it, do not write it down.**

| Layer | Holds | Changes | Who reads it | Where |
|---|---|---|---|---|
| Instructions | Policy: how we work | Rarely, by a person | Every member, injected | `project.instructions`, 8,000 characters with the name |
| Transcript | What one session said and did | Append only | A person; an agent looking into one session | `agents_history` (Phase 4) |
| **Handoffs** | Decisions, contracts, ownership, declared bases, open questions, pointers to evidence | Overwritten | Whoever joins, reviews, integrates or takes over | A pushed Git repository now; `projects_notes` if needed |
| Evidence | Command output, review reports, checksums | Never; a new run is new evidence | Reviewers | Git, or a pull request comment. Not `/private/tmp` |
| Signals | "This turn ended", "this agent is blocked" | Consumed once | The orchestrator role | The mailbox |
| Live facts | Pull request state, branch head, checks, which agents run | Constantly | Anyone | Nowhere. Ask `gh`, `git`, `agents_list` |

Three boundaries matter most:

- **`agents_history` will not replace the board.** It answers "what did this session do?". A successor asks "what is true now?", and would have to
  read every session and work out which statement came last. It will remove one use of the board: copying a worker's final report into it.
- **Handoffs are not instructions.** Instructions reach every member on purpose. An edit re-assigns every session in the project
  (`packages/ono-otp/src/projects.ts`), so a SHA changed there is injected into every worker. Vrai's board is also 2.7 times over the limit.
  Claude Projects draws the same line: instructions (up to 16,000 characters) go to every thread, while project memory is files, with an index read at
  the start and the rest opened when needed ([docs][cc-projects]).
- **A pointer needs something durable behind it.** A digest proves a file did not change. It does not keep the file.

## Convention or primitive

| | Untracked file (today) | Committed and pushed file | `projects_notes` |
|---|---|---|---|
| Other worktrees, same host | Yes | Yes | Yes |
| Other hosts | No | Yes, after a pull | Yes |
| Two writers, one checkout | Last one wins, silently | **Last one wins, silently** | Write refused, current text returned |
| Two writers, two clones | Not possible | Push refused if *anything* on the branch moved | Write refused only if *that note* moved |
| Relies on agents remembering | To update it | To update, commit and push it | To update it |
| History | None | Full | Last writer only |
| Stale facts | Yes | **Yes** | **Yes** |
| Works when `ono-worker` is down | Yes | Yes | No |
| Readable from the phone | No | On GitHub | In `ono-web` |
| Cost to us | None | None | Tools in every session's list, storage, limits, a view, a model |

The primitive is the better mechanism. It checks the right thing, and it needs no clone and no commit discipline. But it does not fix the failure we
have, which is stale copies, and we have not seen the failure it does fix, which is two agents overwriting each other. RFD 0001 asks two things of a
new tool: coordination needs it, and the agent cannot do it well itself. A board passes the first. On the second, one writer per file is enough for now.

**Pull or inject?** Pull. Repeating 2,180 characters on each wake cost about 54,000 tokens per hundred wakes
([measured](2026-12-23-orchestrator-rename-and-contract.md)). At the same rate vrai's board would cost about 550,000, and it does not fit in Claude
Code's 10,000-character hook limit anyway. Most wakes do not need it. Taking over the role does, and so does starting a review.

**Is single host enough?** For now, by accident. `ono-sendai` exists to run a project across hosts, and a file at a local path breaks on the first
worker elsewhere. Pushing the file fixes that before it happens.

### The convention to use now

~~~text
fleet/                       a small private repository, not a branch of the product
  STATE.md                   written by the orchestrator only: declared base, ownership, open decisions, "needs an owner"
  handoffs/parser-api.md     one file per handoff, written by the lane that hands over
~~~

A handoff has six lines, and more only if the interface needs it:

~~~text
From / for:   the parser lane, for the CLI lane
Commit:       full SHA (say so if it is not pushed)
Contract:     what the next agent may rely on, and what changed
Check with:   the exact command
Evidence:     a committed path or a pull request comment, plus a digest
Still open:   blockers, and who owns them
~~~

- **Never write** pull request state, checks, "review pending", which agent is running, or a branch head. Write a SHA only when it is *declared*: a
  base, a pairing, a pin. Those stay true when the branch moves.
- **One writer per file.** This, not Git, is what prevents overwrites on one host. To change someone else's file, prompt them.
- **Read** the whole directory. That keeps the single deterministic read. On another host, `git pull --ff-only` first.
- **Write** by committing and pushing in the same step. If the push is refused, fetch, read what changed, rebase and push again. Do not force. Git
  only says that the branch moved, not that the text you relied on did, so read before you rebase.
- **The orchestrator prunes** at the end of each wave: used handoffs go, and Git remembers them. Uncommitted files are the first thing it checks.
- **A host that cannot push** sends its handoff in its final report, and the orchestrator commits it.
- **Print live facts** with a small `status` recipe (`gh pr list`, `git worktree list`) next to `agents_list`.
- Keep it out of the product repository. There, each SHA update would need a pull request, or sit in one worktree where nobody else sees it.

For vrai this is mostly deletion: drop the finished waves and the status columns, move the handoffs into files, commit.

### If we build it

Build it when one of these happens, not before:

1. A project has workers on two hosts, and one of them cannot use the Git repository.
2. An agent acts on a handoff that was overwritten or never committed. Once is enough.
3. Handoffs are found uncommitted at the end of two waves. Then the discipline does not hold, and a tool should replace it.

The whole shape:

~~~ts
type Note = { key: string; text: string; revision: number; updatedAt: string; by?: string };

projects_notes({ projectId }): { notes: Note[] }                          // all of them, sorted by key
projects_note_put({ projectId, key, text, ifRevision, by? }): Note        // ifRevision 0: must not exist yet
projects_note_delete({ projectId, key, ifRevision }): { key, deleted }    // an absent key succeeds
~~~

- **`ifRevision` is required.** On a mismatch nothing is written, and the error carries the current note. If the stored text already equals the new
  text, the write succeeds, so a retry after a lost reply is harmless.
- **The revision belongs to the note,** and comes from a counter per project that never goes back. So a note deleted and written again cannot be
  overwritten with a revision from its earlier life. The existing `ifRevision` on projects checks one counter for the whole account, so an unrelated
  change
  elsewhere would refuse the write. Beads has the row-sized version of this problem: every change touches `updated_at`, so edits to different fields
  of one issue still conflict between replicas ([bucket federation][bd-fed]).
- **Limits:** keys like `handoffs/parser-api` (lowercase, 64 characters), 4,000 characters a note, 32 notes, 32,000 characters in total. A full read
  has to stay one read. A full board is refused, never trimmed.
- **`by` is a claim, not proof.** MCP callers share the account's token, so `ono-worker` does not know who asks (RFD 0002).
- **Every read shows each note's age.** The tool cannot know that a note is false, only that it is old.
- **Archived with the project,** then read-only. `ono-web` shows it. Export is one read.
- **Moving over** is one put per file, with the path as the key. That is the reason for the file layout above.
- The orchestrator contract gains one fixed line: read the notes when you take the role. No note text or revision goes into the assignment.

**Not in it:** statuses, dependencies, assignees, claims or leases, comments, search, history, merging, attachments, transcripts, injection, or a wake
when a note changes. To make someone act, use `agents_prompt`. Each of these is reasonable by itself. Together they are Beads, which exists and is good
at it. Its own charter keeps the layers apart from the other side: "Beads should not know about orchestration layers built on top of it"
([charter][bd-charter]).

It is a behavior change with concurrent writers, so it would go through the usual probe, Spock model and review first.

## How others share state

| | Shared state between agents | What breaks, or what it costs |
|---|---|---|
| **Claude Code agent teams** | Task files and a mailbox file per agent, on one machine | "Task status can lag": a teammate forgets to mark a task done and its dependents stay blocked. The lead is fixed for life ([docs][cc-teams]) |
| **Claude Projects** (beta) | Instructions for every thread; memory as files; threads grouped by state (ready for review, waiting on you, landing) | The closest match to our split. The coordinator "sees what threads report back, not every step they take" ([docs][cc-projects]) |
| **Beads** | An issue graph in Dolt, a SQL database with Git-like history | A review of one fleet's scripts found check-then-act on assignee and status to be the most common bug ([proposal][bd-cas]). Now has `--if-revision`, which writes nothing and exits 13 on a mismatch ([source][bd-ifrev]). The JSONL file is an export, not the sync channel ([docs][bd-sync]) |
| **Gas Town** | Beads plus typed mail; each mail is a Dolt commit | Volume, so agents are told "Default to `gt nudge`" and given mail budgets. 45 leftover processes held 7 GB ([storage design][gt-dolt]) |
| **T3 Code** | The parent thread, pull requests linked to threads, and a key-value store shared between workflow runs ([docs][t3-wf]). No project board found | Durable, but a thread is the unit; a new thread starts from what it is told |
| **Plannotator** | See [below](#plannotator) | Experimental, off by default; each coordinator's record is on one computer |
| **Paradev** (was Superset) | "Keep a table in your context" ([skill][pd-skill]) | Gone after compaction or a restart. This is the trap `TASKS.md` avoids |
| **Codex** | Subagent results go to the parent. An agent message board is in the source, marked under development and off by default ([flag][cx-flag]) | Append-only channels and threads: no lost updates, but "what is true now?" means reading the thread |
| **Conductor** | `.context`, a gitignored folder in each workspace, for "uncommitted handoffs"; todos that block a merge ([docs][conductor]) | Stays in one workspace, so it does not reach a parallel one |
| **Vibe Kanban** | A board of issues in a hosted service | The company closed in April 2026; hosted issues, comments and projects were given 30 days, local workspaces went on ([post][vk-post]) |
| **Claude Squad** | None. A worktree and a tmux session each | Coordination is the person ([README][cs-readme]) |

Four patterns repeat:

- **State that agents must remember to update goes stale.** Agent teams document it, vrai shows it. The systems that hold up *compute* status:
  Plannotator's "a held thread's state is computed, never stored" ([coordinator guide][pl-coord]), and the thread groups in Claude Projects.
- **Shared mutable state needs compare-and-set.** Beads added it verb by verb after losing races. If we build notes, start with it.
- **Replicated trackers cost operations.** Beads tells its users that "staleness is the interval" and that a merge conflict should alert a person, never
  be resolved automatically ([bucket federation][bd-fed]). One authority avoids that whole chapter.
- **Policy and memory are kept apart,** and memory is read on demand.

### Plannotator

Plannotator started as a browser page for reviewing one plan. It has grown into the closest relative of what we do.

- **Plans.** A hook opens the plan for review. Each revision is saved, so the next one can be compared with it. On current Claude Code versions the
  review no longer holds the tool call: the decision arrives later as a new turn
  ([mod guide][pl-mod]).
- **Annotations.** There are three types: deletion, comment, and a comment on the whole document ([types][pl-ann]). Each keeps the text it was made
  on, an
  author, an optional reply link, and whether it was made on added or removed text. The agent gets them back as written feedback. This is a model for a
  person reviewing a document. It is not state that agents share with each other.
- **Projects.** A project is the Git repository, or the folder. A linked worktree is filed under its main repository ([foundation guide][pl-found]).
  Sessions join by reporting their path. So an open Claude session belongs to a project because of where it runs. In `ono-sendai` membership is
  explicit.
- **Coordinators,** experimental and off by default. The record holds a person's instructions, the threads it looks after, one status line per thread
  (120 characters), a summary (1,200 characters), and the last 100 activities. The status line is the coordinator's words. The *state* beside it
  (moving, quiet, stale, needs you, failed) is computed.
- **Succession.** "No session id is kept: the chat's agent is the thread's owner." The person can switch a coordinator to another agent, and its
  threads, instructions, reminders and summary stay. That is a role, by another name ([coordinator guide][pl-coord]).
- **Several machines.** The record lives on one computer, but its coordinator can also hold threads that it started on a linked one.

## How others supervise

| | How the coordinator learns | When it is busy | Proof that it arrived | Pull requests | Silence |
|---|---|---|---|---|---|
| **`ono-sendai`** | Signal to the role's mailbox | Waits; completions of one worker merge, up to twenty | A hook confirms the prompt was taken; read receipts in progress | No | No (timer planned) |
| **T3 Code** | Wake on the parent thread | Queued | Reading the result marks it delivered | Watch, checks every 30 s | Not found |
| **Plannotator** | Batched note to the coordinator's chat | Waits for the turn to end, 5 minutes at most | Delivery tracked per message | "Ship" watch, every 2 minutes | 30 minutes |
| **Claude Projects** | Threads report back to the project conversation | Not stated | Not stated | An idle thread wakes on failed checks or a review comment | Not stated |
| **Agent teams** | Idle notice with the final answer | Mailbox | Not stated | No | Not stated |
| **Claude Code sessions** | `notify_when_idle`, once, same machine | Between tool calls | Delivered, held or refused | No | Expires after 12 hours |
| **Codex** | Message to the parent; `wait_agent` | Mailbox | Board: accepted "does not guarantee that the model has consumed" it | Not in the agent tools | Wait timeout |
| **Gas Town** | Patrol agents and tmux keystrokes | Queue, can expire unseen | "No delivery confirmation" | Merge queue agent | Three heartbeat stores |
| **Paradev** | Coordinator waits on each worker, 120 s at a time | It is always busy: it is waiting | Text on the screen | Command to list them | The wait times out |
| **Vibe Kanban** | Polls `get_execution` | Same | `final_message` is always empty in this version ([source][vk-exec]) | In the app | No |

Sources for the table: T3 [wake text][t3-wake], [read marks delivered][t3-status], [PR watch][t3-watch]; Plannotator [coordinators][pl-coord] and
[Ship][pl-ship]; [Claude Projects][cc-projects]; Claude Code [teams][cc-teams] and [cross-session messages][cc-xsess]; Codex [board host][cx-host]; Gas Town
[agent API inventory][gt-api] and [heartbeats][gt-hb]; Paradev [skill][pd-skill].

**T3 Code is ahead of us on some of this.** It commits the event, the projection, the receipt and the outgoing effect in one transaction, and runs the
effect afterwards ([architecture][t3-arch]). Its delegate tool ends with "Completion wakes this thread. Do not wait on it or poll it." It also knows
that
"a finished turn with live child work is not done". It drives agents through their APIs, so it does not have our terminal problem.

**Gas Town shows where the terminal path ends.** Its delivery is an eight-step tmux routine with a 600 ms pause after Escape and no receipt, and its own
design proposes replacing it with a `POST /prompt` ([factory worker API][gt-factory]). Its witness agent found completions by patrol, 30 to 90 seconds a
cycle, and became the bottleneck ([completion design][gt-poly]).

## What is different here

Said narrowly, because the broad version is not true:

- **Not new:** waking instead of polling, merging completions, a durable outbox, a coordinator that survives a change of agent.
- **Uncommon:** all of that for *unmodified interactive terminals* of four different agents, with the wake confirmed by the agent's own hook instead
  of assumed. The price is that it needs Rex and installed hooks. Working across hosts is *not* the difference: T3 Code delegates to linked machines
  ([docs][t3-remote]), and Plannotator's coordinators reach them too.
- **Uncommon:** the delivery and succession rules are modeled and checked. Plannotator tests its Inbox state against an independent model, which is the
  nearest thing we found.
- **Not proven yet:** RFD 0001 is a draft. Its checklist still has open the end-to-end handover tests and a deployed worker.
- **Our choice, not an advantage by itself:** the person works in the same tab as the agent, so there is no second interface, and also no structured
  channel to fall back on.

## What to take

In this order. Each is a proposal, not part of this change.

1. **A pull request watch addressed to the role.** T3 Code and Plannotator both read a watched pull request every two minutes and wake an agent once per
   *change*. They differ in whom they wake. T3 Code wakes the watching thread on failed or passed checks, new comments, conflicts, and once on merge
   or close, unless that thread did it through the CLI. Plannotator wakes the agent that ships the pull request, and not on merge. Waking a *role* on
   merge would be our addition. It passes our test for a tool, for the reason the role timer does: an agent cannot wait without spending a turn, and
   the watch must outlive the orchestrator that asked. It also replaces the part of the board that goes stale. Take the details with it:
   - The first read is a baseline and wakes nobody.
   - The agent's own pushes and comments are not news.
   - "A wake is not a merge decision. Check readiness yourself."
   - Open question: `onod` on the asking host could use that host's `gh` login, but then the watch sleeps when the laptop does.
2. **The role timer, with silence as its first use.** RFD 0001 already lists it. Plannotator reports a worker that looks busy but has not moved for 30
   minutes, once.
3. **A required last line in worker reports.** T3 Code's is "PR <full URL>, head <SHA>, checks and reviews <state>" ([source][t3-last]). It costs one
   sentence in the project instructions and replaces most of the board's status columns.
4. **Limits on a flood.** Plannotator's note is as long for ten events as for two thousand: at most 8 lines and 1,500 characters, then counts and the
   command that lists the rest. A worker that crashes again without doing anything is reported every 15 minutes, not every time. We merge
   waiting completions of the *same* worker, up to twenty, so ten workers finishing together are still ten messages, and failures never merge.
5. **Pointers in wakes, not results.** T3 Code sends task ids and says to read each one, and the read is the receipt. Our receipts in RFD 0002 aim at
   the
   same thing. When `agents_history` ships, long results could go this way too.

## What to avoid

- **A supervisor that patrols.** Gas Town's witness and Paradev's wait loop both spend turns to learn what an event would have told them.
- **Completion as text on a screen.** Paradev's report is "only text on the screen", and it has to warn against waiting for that text, because the
  prompt that asks for it is echoed there too ([skill][pd-skill]).
- **Task status that unlocks other work, kept by hand.** One forgotten update stops the fleet.
- **Several sources for "is it alive?".** Gas Town has three and has to tell scripts never to trust only one. Keep program status as the one answer.
- **Coordination state only in the orchestrator's context.** It is lost exactly when a successor needs it.
- **Becoming a tracker.** Every row above that has statuses, claims and dependencies also has a list of ways they drift.

## Not verified

- No other tool was run. Behavior is from source and documentation at the commits below; "not found" and "not stated" mean only that.
- Conductor and Claude Projects are closed source, so only their documentation was read. Emdash was cloned and skimmed; it showed no shared state
  between agents and is left out of the tables.
- One project was studied. Whether other projects need a board, or would fail the same way, is unknown.
- The Git behavior was checked by the reviewer in a scratch repository, not with agents.
- We did not observe two agents overwriting each other on vrai's board. An untracked file would not show it.
- The 550,000-token figure is scaled from an earlier measurement, not measured. The limits proposed for `projects_notes` are estimates.
- Whether every vrai worker can push to the fleet repository was not checked.

## Decisions for Josh

1. Agree to keep the convention and not build `projects_notes` until a trigger is met?
2. Should vrai move its board to the new form? Nothing in vrai was changed for this note.
3. Should the pull request watch become an RFD, and should RFD 0001 section 8 mention Plannotator's coordinators?

## Sources

Read on 2026-12-23, at these commits: T3 Code `d9cf66e`, Plannotator `a939a3f`, Beads `d021f43`, Gas Town `c781c12`, Paradev `030cc7a`, Codex `968b740`,
Vibe Kanban `09576b3`, Claude Squad `070eb93`, Emdash `b6290c7`. Web documentation has no version and may change.

[cc-projects]: https://code.claude.com/docs/en/claude-projects
[cc-teams]: https://code.claude.com/docs/en/agent-teams#limitations
[cc-xsess]: https://code.claude.com/docs/en/cross-session-messaging
[conductor]: https://www.conductor.build/llms-full.txt
[vk-post]: https://www.vibekanban.com/blog/shutdown
[vk-exec]: https://github.com/BloopAI/vibe-kanban/blob/09576b3e6589abe3ee11d090fc1abd506bc39272/crates/mcp/src/task_server/tools/sessions.rs#L320-L355
[cs-readme]: https://github.com/smtg-ai/claude-squad/blob/070eb9387cda2be2e64aa1a32ee81be160c457a1/README.md
[bd-fed]: https://github.com/gastownhall/beads/blob/d021f43ba033056bf87a02768f85747f418f96b8/docs/multi-agent/bucket-federation.md
[bd-charter]: https://github.com/gastownhall/beads/blob/d021f43ba033056bf87a02768f85747f418f96b8/engdocs/PROJECT_CHARTER.md#L31
[bd-cas]: https://github.com/gastownhall/beads/blob/d021f43ba033056bf87a02768f85747f418f96b8/PROPOSAL-cas-conditional-update.md
[bd-ifrev]: https://github.com/gastownhall/beads/blob/d021f43ba033056bf87a02768f85747f418f96b8/cmd/bd/if_revision.go#L23
[bd-sync]: https://github.com/gastownhall/beads/blob/d021f43ba033056bf87a02768f85747f418f96b8/docs/core-concepts/sync-concepts.md
[gt-dolt]: https://github.com/gastownhall/gastown/blob/c781c1204077a55db0f0a5413293d518ca69ee43/docs/design/dolt-storage.md
[gt-api]: https://github.com/gastownhall/gastown/blob/c781c1204077a55db0f0a5413293d518ca69ee43/docs/design/agent-api-inventory.md
[gt-hb]: https://github.com/gastownhall/gastown/blob/c781c1204077a55db0f0a5413293d518ca69ee43/docs/concepts/heartbeats.md
[gt-poly]: https://github.com/gastownhall/gastown/blob/c781c1204077a55db0f0a5413293d518ca69ee43/docs/design/polecat-self-managed-completion.md
[gt-factory]: https://github.com/gastownhall/gastown/blob/c781c1204077a55db0f0a5413293d518ca69ee43/docs/design/factory-worker-api.md
[t3-arch]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/docs/internals/01_architecture.md
[t3-wf]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/docs/user/workflows.md
[t3-wake]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/packages/contracts/src/orchestratorMcp.ts#L286
[t3-status]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/apps/server/src/mcp/toolkits/orchestrator/tools.ts#L116
[t3-watch]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/apps/server/src/orchestration-v2/PullRequestWatchReactor.ts#L85-L86
[t3-last]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/apps/server/src/mcp/toolkits/pullRequests/tools.ts#L301
[pl-coord]: https://github.com/backnotprop/plannotator/blob/a939a3f04c27054269a30ebf6e12ad9cd2b88a0e/docs/agent-guides/inbox-coordinator.md
[t3-remote]: https://github.com/pingdotgg/t3code/blob/d9cf66e4930a00de1519d28febd58b2e52c36650/docs/user/remote-access.md
[pl-ann]: https://github.com/backnotprop/plannotator/blob/a939a3f04c27054269a30ebf6e12ad9cd2b88a0e/packages/ui/types.ts#L28-L116
[pl-ship]: https://github.com/backnotprop/plannotator/blob/a939a3f04c27054269a30ebf6e12ad9cd2b88a0e/docs/agent-guides/inbox-ship.md
[pl-mod]: https://github.com/backnotprop/plannotator/blob/a939a3f04c27054269a30ebf6e12ad9cd2b88a0e/docs/agent-guides/claude-code-mod.md
[pl-found]: https://github.com/backnotprop/plannotator/blob/a939a3f04c27054269a30ebf6e12ad9cd2b88a0e/docs/agent-guides/inbox-foundation.md
[pd-skill]: https://github.com/ParadevAI/Paradev/blob/030cc7a1449c01952ced91cc685036e1a4fbfd4c/plugins/paradev/skills/orchestrate/SKILL.md
[cx-flag]: https://github.com/openai/codex/blob/968b7400427309832ef8574308d3b51673a34d49/codex-rs/features/src/lib.rs#L2100-L2105
[cx-host]: https://github.com/openai/codex/blob/968b7400427309832ef8574308d3b51673a34d49/codex-rs/message-board/src/host.rs#L17-L23
