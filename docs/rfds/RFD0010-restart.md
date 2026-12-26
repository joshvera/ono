# RFD 0010: `ono restart`

- Status: Built
- Date: 2026-12-24
- Model: [`specs/restart.spock`](../../specs/restart.spock)
- Review: by another model (Gemini, through `agy`): `REVISE`, with seven P1, five P2 and three P3 findings. They are worked in, except that no `vacatedBy` is stored (section 7)

## Summary

An orchestrator loads mods and MCP servers when it starts. `ono restart <project>` and `ono restart --all-orchestrators` restart orchestrator sessions from outside: wait until the session is at rest, close its tab, wait for `onod` to report the end, reopen the same conversation with the worker's `agents_wake`, and give it the role again. There is no `--fresh`.

`ono open --resume` is not used: the worker would not know the new session.

## 1. Who may do it

Today `ono` on the local socket can stop nothing and give no role (`onod/src/ipc.rs`). A restart does both, so it follows `ono settle`:

- **`onod` restarts nothing that an administrator has not approved.** `ono restart` shows which sessions it means and asks for one password. The file that `sudo` writes (`/etc/ono-sendai/<uid>.restart.json`) has an ID of its own, the session IDs, how long to wait (at most an hour), and a time two minutes ahead.
- **An approval starts one restart.** One request names all its sessions. `onod` writes the approval's ID down in its state directory before it does anything, and never takes that ID again, also after Ctrl+C, a timeout or a restart of `onod`. So a restart that closed nothing leaves nothing behind that an agent could use. `onod` runs one restart at a time.
- If `sudo` asks for no password, `ono restart` refuses. `--no-sudo` prints the command for another terminal and exits with 2; the command then has to be run again within the two minutes.
- The worker takes a restart only from the host of the session, and only for a session that has held the role. It never takes the role from another session.

So an agent gains nothing from this command.

**From outside.** `onod` refuses to restart a session whose tab's root process is an ancestor of the caller, or whose caller it cannot identify. This is a guard against closing the tab that one is typing in, not the gate. The password is.

## 2. Which sessions

`<project>` is a project's name (compared without case) or ID. `onod` knows the role and project of each of its sessions from their assignments. Only sessions of this machine can be restarted.

Before the password, `ono` lists the orchestrators that match, and for each one that cannot be restarted why not. Nothing that can be known beforehand is found out after the close:

| Refused | Why |
|---|---|
| Claude Code has moved the conversation to a background session (section 2a) | resuming it would leave the newer conversation, and whatever it runs, behind |
| Started by hand (also if adopted) | `ono` does not know how to resume it and does not close a person's tab |
| No conversation yet | nothing to resume |
| Working folder gone, harness without program | the reopen would fail |
| The hooks file no longer has ono's hooks in it | the new agent would run unheard, and `onod` could not resume it later |
| The harness is now opened with another config directory | its conversation is not there |
| No transcript | `--resume` finds nothing. Claude Code writes none before the first prompt (found by trying: the restart closed such a session and left the role vacant), and deletes old ones |
| Not connected to a worker, or one that does not know `restart` | the role could not be restored |
| The worker says no: not the role's holder, project gone or archived | the same |
| A prompt to it waits for a person's decision | ending a session gives such an attempt up and sends the prompt again: only `ono settle` may decide that |
| A prompt for this session alone is on its way to it (from before it had the role) | it would be cancelled with the session |
| Placed beside a session that has ended | the reopen would fail |

The worker answers the ones that are about its own state, and is asked again right before the close.

Names and projects are printed as `ono settle` prints them: nothing that an agent chose can move the cursor before the password is asked for.

## 2a. A conversation that Claude Code moved to the background

Found in use. The left arrow on an empty composer moves the conversation to a background session, a fork with a new ID that Claude Code's own service runs. The tab's process shows that service's list, or the fork once it is entered, which looks like the conversation it was. `onod` goes on seeing an idle session with the old conversation: hooks of the fork are refused as another agent's. A restart closed the tab, resumed the old conversation and left the fork running (reproduced with 2.1.358).

The one thing that tells is `parkedJobId` in `$CLAUDE_CONFIG_DIR/sessions/<pid>.json`, the record of the tab's process. It stays after re-entering the fork, after a turn in it and after `claude stop`. `onod` refuses a restart when a running process's record names the session's conversation and has it, and says how to finish by hand. It does not stop or resume the fork: `onod` does not know that conversation until it follows it, and the job is not its to stop. The record is not documented, so a later Claude Code could drop it without notice. The ignored test with a real Claude Code would show that.

`/bg` differs: the tab's program ends, so the session has ended and there is nothing to restart. Its role is vacant, as with any ended orchestrator.

`onod` can also follow such a session (RFD 0001), once a prompt of its own has shown where it went. A restart still refuses it, before and after it is followed: closing the tab does not end the background process, so a resume would run the conversation twice. `onod` cannot stop that process for the person. Once it has ended by itself, `agents_wake` resumes the newer conversation.

## 2b. Never by hand

A conversation resumed by hand (`claude --resume` in a tab) is a session that `ono` cannot wake, close or resume, also once adopted, and the old one stays ended with the role vacant. So a restart refuses before the close whatever it can see would stop the reopen, and no message tells a person to resume by hand. What it cannot see (the tab does not open, Rex or the worker goes away after the close) can still leave the role vacant. The ended session is then one that `agents_wake` opens, which the message says, with a warning not to do it by hand.

**Timers** belong to the project and go on while the role is vacant: one that falls due waits as a message, shown as `waiting` by `projects_get`, and goes to whoever holds the role next. It leaves the list once that agent has it. Only archiving the project or cancelling removes one.

## 3. At rest

`onod` closes a tab only when all of these hold, at two looks at least a second apart, the second one right before the close:

1. The gate is open: no turn, question or approval, no prompt on its way or unconfirmed, no hold, Rex in sight.
2. **No** status record says `working` or `blocked`, not only the main one, and no subagent is owed.
3. No prompt hook in the last five seconds. A person's prompt leaves the composer empty before the agent says that it works.
4. The composer is clearly empty (the same reading as before a paste).
5. No background work that `onod` can see:

| Harness | Background work | Seen by |
|---|---|---|
| Claude Code | shells, subagents | it reports `working` with a record for each (measured, 2.1.358). The gate can be open beside shells, monitors and MCP tasks ([RFD 0001](RFD0001-ono-sendai-architecture.md#a-turn-that-rests-beside-its-jobs)), but the tab is not at rest |
| Codex | background terminals | **it reports `done`** (measured). `onod` reads the line "N background terminal(s) running" in the few rows above its composer |
| `agy` | `fullyIdle: false` | the last `Stop` hook, which `onod` now keeps. Not measured here |
| Pi | none known | not measured |

6. It is still the orchestrator of its project.

What `onod` cannot see is lost by a restart: session-scoped schedules (Claude Code's `session_crons`), timers of a mod, and programs that a tool has left running in a way that its harness does not track. A Codex line that is worded otherwise, or cut off in a narrow pane, is not seen either.

While it waits, **`onod` types nothing new into the sessions of this restart that it is working on**: a delivery is answered `busy(closing)`, or a busy orchestrator would never be at rest. Its mail waits in the mailbox, and goes to the role afterwards. This hold is separate from the gate, and from `closing` (a tab out of sight). When it is lifted without a close and the gate is open, `onod` reports `ready` again, so that the worker sends what waited.

It waits `--wait` seconds for each session (default 600, at most 3600). The checks of section 2 are made again right before the close, and what Rex has said during the last look is taken in and checked once more. However short the wait, the tab is looked at. If `ono` goes away while `onod` waits (Ctrl+C), nothing is closed.

**A gap remains**, as with a paste: a person who types between the last look and the close loses that text.

## 4. The restart

1. **Look** (section 3).
2. **Close** the tab through Rex.
3. **Wait for the end**, up to 3 minutes (Rex can keep a closed tab for one or two), and for the worker to acknowledge it. Ending vacates the role, and its mail waits.
4. **Ask the worker** to restore it. This is one step of `ono-otp`, so nothing comes between: it wakes the conversation as `agents_wake` does and, if the role is vacant and the project is not archived, gives it to the new session, without the supervision of itself that a wake would leave. `onod` gets the assignment as orchestrator along with the command that opens the tab, long before the agent can ask for it. If somebody else has the role by now, the conversation is still reopened, as a worker. If somebody else has already woken it, that session gets the vacant role. Asking twice finds the session that the first opened, so `onod` asks again if the connection breaks.
5. **Wait for the new session** to come up, up to 2 minutes, asking the worker meanwhile whether it still has it (a failed open drops it, and the role with it): Rex has a status of it and it does not wait for a person. It may be at work already, on the mail that waited.

From step 2 on, `onod` finishes by itself, whether or not `ono` is still there, and writes the outcome to its log.

## 5. What is said when it fails

Nothing is said to be open unless its tab is known to be. Otherwise the commands begin with `agents_wake`, and `ono` does not repeat the worker's word that the conversation was reopened.

Every failure says where the role stands: **held by the same session**, **held by the new one**, **held by another**, **vacant**, or **not known**.

| Fails | Role | Also said |
|---|---|---|
| any check, or the wait for rest | unchanged | nothing was closed |
| Rex does not confirm the close | not known, unless the session ends after all | look at `ono ls` |
| the end is not reported in time | not known | look at `ono ls` |
| the worker does not answer | not known | the commands to finish by hand |
| the worker refuses after the close | vacant | why, and the commands |
| the tab does not open, or the new session ends | vacant | why |
| Rex does not answer the open | held by the new one | `ono settle --no-tab` |
| the new session does not come up | held by the new one | what it waits for |
| no hook of a new Claude Code is heard (they are disabled in the project's settings, say) | held by the new one | that its hooks do not run |
| another session has the role | held by another | the conversation is open again as a worker |
| `onod` stops | not known | the commands |

Before a role is named after a failure, the worker is asked. If `onod` goes away, `ono` says "not known" and prints the commands for each session that it has not heard of.

The commands to finish by hand are `agents_wake` with the old session, then `projects_orchestrate` with the project, the new session and `mode: "assign"`, so that a role that somebody else has taken is left alone.

`--all-orchestrators` takes them one at a time, goes on after a failure, and exits with 1 if any failed or was refused.

## 6. What was tried

`crates/ono/tests/restart.rs` runs the real worker in `workerd`, the real `onod` and a Rex server of its own, with the approval written by the test in place of `sudo`. Its ignored test does the same with Claude Code 2.1.358 and a stand-in for its model: the new tab goes on with the same conversation, and a background shell keeps the tab open. Another sends a conversation to the background with the left arrow and finds the restart refused. Three drop the connection of `ono`: while `onod` waits for rest and while it asks the worker for the last time, after which nothing is closed, and once the tab is closed, after which the new session still comes up with the role.

Not tried: the password itself (`sudo` and `/etc/ono-sendai`), a restart of Codex, `agy` or Pi, the footer of Codex in a restart (only its reading has a test), `agy`'s `fullyIdle`, `--all-orchestrators` with several, and a deployed worker.

Two drive tests replay models against the shipped code, and each has mutants of that code that have to diverge. [`crates/onod/drive/restart.spock`](../../crates/onod/drive/restart.spock) steps the delivery log: what rest is, what is kept back during a restart, what keeps the conversation from being reopened (moved, no transcript, hooks gone, another config directory), a turn that the agent starts itself, work that agy leaves running, the check that is made again at the close, and what is said when the new tab does not come up. [`packages/ono-otp/drive/restart.spock`](../../packages/ono-otp/drive/restart.spock) steps the worker's restore, and its answer before the close, also while a prompt waits for a person's decision. Neither replays the sequence between them (close, wait, ask, open), which the tests above run. The check at the close is replayed with the delivery log in place of the engine. Nor do they cover held text or what `onod` itself sees of an unconfirmed prompt, subagents, background work of agy or Codex, any harness but Claude Code, a missing program, or a new agent that no hook is heard of (only an ignored test with a real Claude Code does, so CI does not).

## 7. Not included

- `--fresh` (a new conversation).
- Restarting workers.
- Recovery across a restart of `onod`: the restart is not stored. Doing it by hand is two tool calls, and the message says which.
- Remembering who vacated a role. A restart fills a vacancy. If somebody took the role and lost it again during the few seconds of the restart, it still does.
- The same Rex tab or place. The new tab goes where `agents_wake` puts it.
