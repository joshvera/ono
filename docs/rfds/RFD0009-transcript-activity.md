# RFD 0009: a busy worker is not silent

- Status: Implemented. Checks with real agents are open (section 7)
- Date: 2026-12-24
- Model: [`specs/role-timer.spock`](../../specs/role-timer.spock), the models with `HAS_ACTIVITY`
- Measurements: [2026-12-24-transcript-activity.md](../research/2026-12-24-transcript-activity.md)
- Changes [RFD 0005](RFD0005-role-timer-and-silence.md), section 1

## Summary

A worker that gives no event for 30 minutes in a turn is reported as `silent`. Between the start and the end of a turn there is no event, so this reports every long turn, and most of these are healthy.

1. **`onod` tells when the agent's transcript was last written**, at most every 2 minutes and only during a turn. All four harnesses write it as they go. No hook is added.
2. **That puts the report off.** It is due once nothing has been written for as long as the limit says.
3. **But not for ever.** After 3 hours without an event the turn is reported all the same, or an agent that calls tools in a loop would stay hidden.
4. **There is still one report for each silence.** The orchestrator's contract now says to set a timer for a job that it leaves running.

The rule behind 2 and 4: **activity is no event.** It can put a report off. It never begins a new silence, so it cannot cause a second report.

## 1. What `onod` tells

```json
{ "type": "activity", "host": "mac", "sessions": [{ "session": "4f1c…", "quietSeconds": 12 }] }
```

This is a `HostReport`, beside `renamed` and `found`. It has no sequence number, is not in `onod`'s log, is not acknowledged and is not repeated.

| | |
|---|---|
| **When** | Every 2 minutes, and at once after the `hello` of a new connection, `onod` looks at when the transcripts were last modified. It sends one report for the whole host, and none if nothing was written |
| **Which** | Sessions in a turn that do not wait for a person. Not those whose events `ono-worker` has refused: it has an old turn of theirs, or none |
| **What** | How long ago the write was, by the machine's own clock, and not when. The clocks of the machine and of `ono-worker` need not agree |
| **To whom** | Only to an `ono-worker` whose `hello` names `activity` |
| **If it cannot** | Without a transcript, or if it cannot be looked at, nothing is said. The worker is then reported as before |

- **Why it says how long ago.** A report can come long after the write: the connection was broken, or `onod` was not running. If it counted from its arrival, a hang behind a bad connection would look like work.
- **Why every 2 minutes.** The lowest limit of a project is 5. With that limit, a worker can be reported wrongly if it pauses for more than 3 minutes and writes again just before the report is due. With 30 minutes, that takes a pause of more than 28.
- **The 2 minutes go on while the machine sleeps**, or a short sleep would stretch them.
- **What it costs.** Each report wakes `ono-worker`'s object, which then loads its whole state, and stores the sessions named in it. That is at most 30 times an hour for a host, and never while no agent on it is in a turn.
- **A hook could name any file.** So the file has to be where this harness keeps its transcripts, must be a regular file and no link, as for `agents_history`. Nothing in it is read. `onod` looks without the lock that every hook waits for.
- **Any other time counts as a write, not only a later one.** A clock that was set back would otherwise hide all writes until it has caught up. A time more than 2 seconds ahead says nothing, since nobody knows how long ago that was.
- **Why the `hello`.** `ono-worker` closes the connection of the whole host over a message that it does not know.

**One report can be too many after a reconnect.** The `hello` comes before `ono-worker` has answered the events that are sent again. If it then refuses them, the old turn that it has is put off once, by the limit at most.

What is kept is the path and one time for each session, in the memory of the connection. A new connection says it again, which changes nothing.

## 2. When a worker is reported

`silence` gets a third, optional field: `{ since, notBefore, written }`. `since` is still the last event. A report sets `written` to the time of the write, if there is a silence and that is later than what is known.

```text
due = max(notBefore, min(max(since, written) + limit, since + max(limit, 3 h)))
```

- **`since` stays**, and so do the signal's ID and `toldSilence`, which are made of it. So a supervision hears of a silence once, whatever is written afterwards.
- **An event ends or begins the silence as before**, and removes `written`.
- **With a limit of `null` nothing is reported**, also not after 3 hours. With one of 3 hours or more, activity changes only the text.
- **A signal that waits is not withdrawn** if the agent writes again. It was true when it was stored. To withdraw it, it would have to count as untold, and an attempt that may have been read could then be told twice. The price is one look too many, if the orchestrator was busy when the worker went on.

The text says which of the two it is. If nothing was heard for the limit, it is the first one (from a limit of 3 hours on: for 30 minutes), with the minutes since the last write or event. Otherwise it is the second, with the minutes since the last event:

```text
nothing heard for 34 minutes in turn 9a2e… (a long job or a hang)
still busy after 180 minutes in turn 9a2e… (a long job or a loop)
```

**3 hours is a guess.** Of about 9,600 turns in 14 days, 25 were longer than that, and 47 longer than 2 hours. It is counted from the last event, so an answer to a question begins it anew. It is no setting: `silentAfterMinutes` is there, and nobody has asked for a second one.

## 3. What the orchestrator is told to do

There is no second report, so an orchestrator that looks and leaves the job running has to come back by itself. The contract gets this instruction. Claude Code's limit leaves 17 characters, so other text makes room:

> "silent": a long job, a loop or a hang. Look once. "stuck": do not resend it. Tell the user, or cancel it if the host is offline. If you leave a silent job running, or to look later, use projects_timer_set. Its [Timer] note goes to whoever orchestrates by then.

Everything that was in the old text is still there, except the words "no event for long in a turn", which the signal says itself.

## 4. Versions and deploy order

| `onod` | `ono-worker` | |
|---|---|---|
| old | new | Nothing is sent. Reported as before |
| new | old | The `hello` does not name `activity`, so nothing is sent |
| new | new | As described |

Either can go first, and either can go back. A stored `written` means nothing to an older `ono-worker`, which copies it or drops it with the silence. The new contract comes with `onod`.

## 5. What the model checks

`specs/role-timer.spock` gets an action for a write, one for a report that comes after a reconnect, and the longest time. The models without activity have exactly the states that they had.

| Model | States | Shows |
|---|--:|---|
| `active_silence` | 2,046,974 | All of RFD 0005's rules for silence hold. A report is only about a worker that has written nothing for the limit, or has been without an event for the longest time |
| `active_silence_is_reported` | 2,980,396 | Whoever should hear of a silence does, also if the agent writes all the time |
| `late_activity_is_reported` | 2,052,983 | The same if it wrote before the connection broke and then hung |

| Rule dropped | What breaks | In the shipped code too |
|---|---|---|
| Activity counts | a busy worker is reported | yes |
| Not for ever | a loop is never reported | yes |
| A report says when | a hang behind a broken connection is reported too late | yes |
| Activity is no event | one turn is reported again and again | yes |

"In the shipped code" means that the drive of `ono-otp` notices when the rule is taken out of it. Two more models show that the interesting cases happen: a busy worker is left alone, and one writes again after it was reported.

**Not modeled:** the 2 minutes in which a write goes unnoticed; the `hello`; the text; a limit above 3 hours; a file that something else writes. Tests cover the text, the limits and the `hello`.

## 6. What it does not do

- **A single command of more than 30 minutes** is still reported in Claude Code and Pi, which write nothing until it ends. The signal says "a long job or a hang", which is right.
- **A subagent of Claude Code** writes a file of its own. If the agent waits for it without a word for 30 minutes, it is reported. That was so in 2 of 135 long turns.
- **A write need not come from the model.** A prompt that is queued during a turn is written too, for example. The longest it can hide is 3 hours.

## Alternatives

- **A hook for each tool.** It starts a process for each call, needs new hooks on every machine, and says nothing during a long command either.
- **An event with a sequence number.** Each is a write with `fsync` in `onod`, stays in `ono-worker`'s `seenEvents` for good, and is sent again after a reconnect.
- **Activity begins a new silence.** Then each long pause of a turn is reported by itself. The project has decided against repeated notices.
- **`onod` decides that a worker is silent.** It knows neither the limit nor the supervisors (RFD 0005).
- **Reading the transcript.** The time of the last write is enough, and the text stays where it is.

## 7. Review, and what is open

A Gemini model reviewed the draft and the model against the code: `REVISE`, with two P1, five P2 and two P3 findings. All nine were checked and worked in. The larger ones: where the file may be and that no lock is held, the refused sessions, one report for a host instead of one for each session, the exact rule for the text, clocks that are set back, and a check in the model that could not fail for the right reason.

It then reviewed the code: `REVISE`, with four P2 and three P3 findings, all worked in. With a limit of 3 hours or more, a worker that wrote once and then hung was called busy. The time was also taken before the files were looked at, a session refused meanwhile was still told, and some checks had no test. A second look at the fixes found one more case of the wrong text, which has a test now.

- [ ] A turn of more than 30 minutes with a real agent, from `onod` to a deployed `ono-worker`: no report.
- [ ] A real agent that runs one command for more than 30 minutes: one report.
- [ ] Whether 3 hours is right, after some weeks of use.
