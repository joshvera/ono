# Claude Code sessions that move to the background

Measured on 2026-12-24 with Claude Code 2.1.358 and Rex on macOS, in a private Rex server, with private homes and a model that ran locally. The model of what `onod` does about it is [`specs/background.spock`](../../specs/background.spock).

## What Claude Code does

There are two ways, and they differ in what becomes of the tab:

| | `←` in an empty composer | `/background` |
|---|---|---|
| The tab's own process | goes on, and shows a list of agents. Enter or Esc opens the moved session in it | exits with 0, so the tab closes |
| The conversation | goes on in a process of Claude Code's daemon, as a copy with a new ID | the same. A running turn is finished there |

**Where the hooks come from.** From the moved session's process: `ono hook` ← `sh` ← `claude bg-spare` ← `claude bg-pty-host` ← `claude daemon run`. The daemon is a child of the `claude` that started it, or of launchd. Both were seen. So `onod` refuses these hooks either as another agent's in the tab or as those of no tab, and which one says nothing about the session. The daemon has no terminal, whether a tab's `claude` started it or `claude --bg` in a terminal did. A session and its host go on for a while when their daemon stops. One daemon serves all sessions of a configuration directory. `REX_BLOCK` is inherited and says nothing either.

**What tells such a process from `claude -p`.** The host gives it a terminal of its own, and has none itself. An agent that ran `claude -p` in four ways:

| | Parent | Terminal |
|---|---|---|
| A session of the daemon, also one that was moved, restarted or began with `claude --bg` | `claude`, whose parent is `claude` | its own |
| `claude -p` in a tool | `zsh` | none |
| `(claude -p … &)` | launchd | none |
| `exec claude -p` | the agent, whose parent is `claude` too | none |

**What they say.**

- `SessionStart` with `source: "fork"` comes at the move. It has the copy's ID, and does not name the old one.
- While that hook runs, `<config>/jobs/<first 8 characters of the new ID>/state.json` has `movedFromSessionId`. After the copy's first turn the field is gone. This file is not documented.
- The copy has no transcript until something happens in it.
- Each prompt, stop and compaction in the copy runs its hooks as usual, with the copy's ID, from the same process. If the tab goes back to the list and in again, that process stays.
- Claude Code stops an idle one after about an hour (its help says so), and starts another when it is opened. That one says `source: "resume"`, with the same ID.
- A session that began with `claude --bg` says `source: "startup"` before its first prompt, from the process that then takes the prompt.

**What Rex says.** The moved session reports its status to the tab while the tab shows it, in the name of the tab's own process. So this also works for an agent that a person started in a shell. While the tab shows the list of agents there is no status, so `onod` types nothing. That matters, because a text typed there would start a new agent.

**`claude --resume <copy>`** opens the running background session in the new tab, so nothing has to be stopped first.

## What went wrong

All hooks of the copy were refused. So a delivery that the agent had taken was reported as unconfirmed about ten seconds later, wakes were sent twice, the assignment came with every prompt, compactions and `Stop` went unheard, and a resume opened the old conversation without anything that came after the move.

## What onod does now

1. **A marker ties the process.** A prompt hook of Claude Code that is refused because of where it comes from is accepted if all of this holds. Then the process that ran the hook belongs to that session.
   - The prompt has the whole marker of the attempt that is in `Slot::Typing` in exactly one open session of Claude Code. An attempt that was given up on does not count, nor one of which a later attempt is being typed.
   - The last Enter that `onod` pressed for it is at most 5 s ago, as long as it waits for a hook. That time is kept apart from `due`, which moves without an Enter. An attempt can stay in `Slot::Typing` for a whole turn if its hook went missing, so the slot alone is not enough. After the events of Rex are caught up with, it is asked again.
   - The process looks like a session of the daemon: its parent and the parent of that run the same program as it does, and it has a terminal while those two have none. The daemon does not run below another such session: an agent there has started one of its own. This proves nothing. It only refuses.
   - `onod` has not heard that process begin a new conversation (`source: "startup"`). It says so only once, so this is on file.
2. **From then on that process counts like the root of a tab**, in a list of its own. `is_nested` judges its hooks as it judges any other, so a `claude -p` below it is refused, and so is anything else there, however much it looks like a session of a daemon. The process is tied and not the conversation's ID, since `claude -p --continue` can have the same ID. `/clear` changes the ID and keeps the process.
3. **A marker moves a tie.** If a tied process takes the prompt of another session, by the same rule about the attempt, that session has it from then on. Two tabs can open the same moved session one after the other. If the prompt of another session does not move the tie, because it came too late for example, the hook is refused. The first session does not take it for its own.
4. **A new tie forgets what the conversation was believed to hold**, unless this very prompt had the assignment. A compaction before it went unheard. The answer to the hook that ties adds the assignment.
5. **The tie ends** with the session, when another process proves itself, or when the tab's own process starts, clears or takes a prompt. Its other hooks are refused until then, for example at the end of an old job, also if another session has the process by now. The tie is on file, like the process of an agent that a person started, so a restart of `onod` keeps it.
6. **The move is noted for a resume, and for nothing else.** At a refused `SessionStart` with `fork`, `onod` reads `movedFromSessionId`. The session that was moved is one with that conversation, open or ended, unless another one was resumed from it after it ended. If that is exactly one, the pair of IDs is stored with it. If there are two, nobody can say which it was. The directories come from the transcript on file and not from the hook, and an ID has to be a UUID. A noted copy gets no context, and its hooks are still refused.
7. **A resume opens the copy** if the conversation on file is still the one that it was made from, and the copy has a transcript. Otherwise it opens the one on file, which holds the same if nothing happened in the copy. The note is dropped when the tab's own process starts, clears or takes a prompt, and when the conversation on file becomes another one. A session that was resumed and never said which conversation it has, because it only opened one that still ran, is resumed like the session before it, however far back that is.

## What is left

- **A `claude --bg` can be taken for the moved session** if two hooks miss `onod`, the one of the agent's own prompt and the one at the start of the new session, and the agent passes on the whole text with both markers within those 5 s. Normally the agent's own hook comes first, and the harness waits for it before the model sees the text. `a_job_can_be_followed_if_two_hooks_miss` in the model shows it. One that says something else at its start, as `claude --bg --resume` may, is not known to be new, so then the first miss is enough. It is also enough if the tab shows a session that began with `claude --bg`, whose own prompt is refused.
- **A session that began with `claude --bg`, or in the list of agents, is never tied**, also if a person opens it in the tab. Deliveries to it are unconfirmed, as before.
- **Until the first delivery after a move, hooks are refused as before.** Approvals, a `Stop` with background jobs and compactions in that time are not heard. The same goes for the time between the daemon's restart of a session and the next delivery. If the hook takes longer than 5 s, or an update of Claude Code changes how its daemon starts sessions, the delivery is unconfirmed, as before.
- **A move is not noted if two sessions have the conversation**, for example because a person opened it again by hand. Without a delivery after the move, a resume opens the old conversation.
- **The sessions of a daemon that a moved session has started are never tied.** That can be Claude Code's own next daemon, if the first one stopped. Deliveries to them are unconfirmed, as before.
- **An agent that outlives its tab is not supervised.** `onod` says that the session has ended, while the agent may still work. Only the resume is right.
- **A move that `onod` did not hear of**, because it was down, is known only once a delivery ties the copy. Without one, a resume opens the old conversation.
- If a person opens another moved session from the list, or the same one in a tab without `ono`, the old process stays tied until the next delivery. It is still the agent that has this session's assignment.
- `ono adopt` inside a moved session is still refused.
- `agents_history` reads the copy once it is tied. Before that it ends at the move.
