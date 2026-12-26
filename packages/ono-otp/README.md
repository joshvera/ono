# ono-otp

The state machine of RFD 0001, sections 3 and 4, and the worker's half of section 2. `transition(state, input,
context)` is pure: it returns the next state and the effects, or an error and nothing else.

## What the caller does

- Give every input its own `inputId`. IDs are derived from it, so replaying an input allocates the same ones.
- Call `withDigest` from `ono-otp/request` on normalized create and prompt arguments before entering the synchronous
  transition. Retry with the original addressed agent. A create replay after erasure returns `not_found`.
- Read `response` for create, prompt, supervise and unsupervise flags. A prompt's status can change while waiting
  for a host reply. Read it again by agent and submission ID after the reply.
- Persist the state, then carry out the effects in order.
- Keep the earliest `alarm` asked for. Each alarm input asks for the next one.
- Send a `connection` input on every connect, before anything the host reports. Everything without an answer is sent
  again, assignments first.
- Do not acknowledge an event that was refused. After `sequence_gap`, onod has to send the missing one first.
- After `agents_cancel`, ask `cancelled` in `queries.ts` for the answer. `null` means that the `stop_result` is the answer.

## Where the contract left room

- **`Busy { typing }` never refuses a `turn`.** onod's first answer to a paste is always that, and it does not say whose
  attempt is being typed. ono-otp asks again 11 seconds later. So a `turn` that meets another attempt can be
  delivered or refused a few seconds late.
- **A `turn` has one copy on its way at a time.** A refusal is final for the caller, and a second copy could still be typed after it. So while
  `Pending.asked` is set, `ready`, an alarm or a taken prompt sends nothing. Any answer ends that, and so does a new connection, which has no answer to the last copy.
  Until then no other prompt is sent to that tab either, also if `ready`, `confirmed`, `settled` or `cleared` says that its gate is open. After the answer `onod` says again how the gate is.
- **A cancel answers `unconfirmed` while an attempt has no final answer**, also after a `Busy` that typed nothing. `Pending.refused`
  does not prove that nothing is typed: a `Busy` can belong to an earlier copy of the same attempt.
- **`turn_linked` settles an attempt in flight**, as only a confirming hook links a turn. The link often comes before `Delivered`.
- **A cancel with no open turn answers `not_linked`.**
- **A link during handover belongs to its attempt.** Persist `Pending.turn` and `Pending.outcome` until an attempt wins.
- **An erase needs onod's success and the ended event.** A confirmed request waits for the end without being sent again.
- **A clear is sent with only the parts on show.** onod's answer repeats the whole key, also for an attempt it did not free.
- `seenEvents` only grows. Resent events of an erased session need it.

## Signals and wakes

RFD 0004. A signal waits in `mailbox` until a session that is its reader has confirmed a wake that names it. A wake is an attempt whose
source is a list of event IDs, so nothing has to be put back if it fails.

| File | |
|---|---|
| `units.ts` | What a stored signal says, and taking it out of the mailbox |
| `compose.ts` | Which signals fit in a wake, and its text. No state. |
| `wakes.ts` | Which signals may be told, and what an answer, a person or a handover does to them |
| `runs.ts` | Failures that repeat each other, and for how long they wake nobody |
| `upgrade.ts` | State stored before there were wakes. Call it on what is loaded. |

`past` keeps the wakes that are over while some of their signals wait. It is how a late prompt still counts, how a returning orchestrator is
not told twice, and how a second try is known.

## Silence, timers and the alarm

RFD 0005. `alarm.ts` asks for one alarm for everything that is due later. What an alarm handles must not be due afterwards, or it comes again at once,
for ever. `silence.ts` has the clock of a worker's turn and says which supervisions are due a report. `timers.ts` has the messages to the
orchestrator role that are due later.

`stuck.ts` (RFD 0007) has an entry for every prompt to a worker that nobody has taken. It is compared with the state after each input, so no other file has to start or
stop its clock. Two have to help: `connect()` lets a report wait after a reconnect, and `promote()` takes back an alert before it drops the mail.

`waiting.ts` (RFD 0012) is about the prompts that only wait for a turn to end. Their clock is their age, and no notice is stored: whenever a
wake is written, `withPrompts()` adds what is true then. An event `<message>.waiting.<project>` in a wake stands for a prompt it names. `toldWaits` has those of which
the role's holder has taken a wake, and `catchingUp` the hosts that have just come back. A wake with such words is dropped on `Busy` and written anew.

## Drive models

From the repository root:

```sh
"$(node tools/spock/ensure-spock.mjs)" test packages/ono-otp/drive/*.spock specs/supervision-v2.spock specs/wake-batching.spock specs/role-timer.spock specs/stuck-prompt.spock specs/waiting-prompts.spock specs/failure-causes.spock specs/one-copy.spock specs/role-instructions.spock
```

Spock picks steps, `drive/fixtures.ts` turns them into inputs, and every field is read back from the state or the effects.
A control names the rule it breaks. `drive/mutations.mjs` patches that one expression as Node loads the shipped source, and
fails if it no longer occurs exactly once.

| Model | Design model | Left out, because ono-otp cannot show it |
|---|---|---|
| `mailbox` | `specs/ono-otp.spock` | What onod does while it is down, boot ids, what the harness really took |
| `delivery` | `specs/delivery.spock`, from `choose_attempt` to `role_returns` | The composer, hooks, Enter and receipts |
| `cancel` | `specs/cancel.spock`, `specs/stop.spock` | How onod finds the link, and the key itself |
| `holds` | `specs/holds.spock` | When onod reports. Adds a second host and the attempts beside a hold. |
| `resting` | `specs/resting.spock` | When onod says that an agent rests or goes on, a person's text in the composer, an offline host |
| `blocks` | none | Several records in one tab. `mailbox` replaces blocks by worker, like the design. Every wake is given up on. |
| `specs/wake-batching.spock` | itself, through `drive/wakes.mjs` | Texts and their length, prompts for the reader, and time |
| `specs/role-timer.spock` | itself, through `drive/role-timer.mjs` | The runtime's alarm and what `ono-worker` stores about it, handovers during an attempt, a silence that is given up on |
| `specs/waiting-prompts.spock` | itself, through `drive/waiting.mjs` | The exact words, stuck prompts, wakes that are given up on, a worker that asks a person or rests |
| `specs/failure-causes.spock` | itself, through `drive/causes.mjs` | Everything onod does to find a cause, failed attempts, wakes that are given up on, a handover while a wake is open |
| `specs/one-copy.spock` | itself, through `drive/copies.mjs` | Every reason to refuse but `working`, `settled` and `cleared` (as `confirmed`), a socket that is replaced without a break, attempts that are given up on, links, time, the end of the session |
| `specs/role-instructions.spock` | itself, through `drive/role-instructions.mjs` | The exact words, the project's name, a second project, the limit on the length, adoptions, and how `onod` brings the text into the conversation (`specs/assignment.spock`) |
| `placement` | `specs/placement.spock` | A person dragging a tab: ono-otp never hears of it |

Each model is a bounded projection, and none covers what crosses two of them:

- `delivery` follows one tab. The successor's tab never opens, so no second attempt wins there.
- `cancel` has one session, so no handover comes between a link and its answer.
- `holds` starts each reconnect without attempts, so no settle or clear is open across it.
- No model erases a session or gives one reader two supervisions.
- `mailbox` has no wake that is given up on, and in `wake-batching` every event arrives once and in order.

`test/races.test.mjs` and `test/wakes.test.mjs` cover those orders. `disabled_every` samples steps the host could not have sent, and
`test/refusals.test.mjs` tries each refusal by ono-otp itself.

Controls keep the name of the design's control where it breaks the same rule. These differ, because the effect does:

| Here | In `specs/` | Why |
|---|---|---|
| `resent_event_is_not_recognized` | `resent_event_enqueued_twice` | The sequence check refuses the repeat, so it is never acknowledged instead of stored twice |
| `lifting_is_not_shown` | `lifting_is_not_told` | onod tells, ono-otp shows |
| `retry_is_a_new_attempt` | `retry_pastes_again` | ono-otp's half: a new attempt ID is what would make onod paste again |

Every other name that is not in `specs/` has no control there.
