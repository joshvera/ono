# RFD 0007 implementation checklist

Design: [RFD0007-stuck-prompts.md](RFD0007-stuck-prompts.md).

## Before code

- [x] What the alarm does after a prompt was typed into a connection that has died: the next one is 24 hours away.
- [x] What the code of today does with a stored alert after a rollback: `compose()` tells it, with an empty heading.
- [x] `specs/stuck-prompt.spock` checked, with a control for each rule.
- [x] Review of the RFD and the model by another model (Gemini Neon): accepted, with three clarifications that are in the RFD now.

## A. The entries

- [x] `State.stuck`, a map from message to `{ worker, project, cause, since, notBefore, told }`, and its empty value in `transition.ts`. Test in `store.test.mjs`: a database without the field loads, and one with it survives a restart.
- [x] A new `stuck.ts` with one function for the cause, one that compares and withdraws, one for when an entry is due, and one for the alarm.
- [x] `transition.ts`: compare before and after `dispatch()`. Unchanged entries keep their reference, so that `Store.commit` writes nothing for them.
- [x] Tests for each row of the table of causes, with `refusals`, `held`, `dirty` and `submitted`, and with a worker that is in a turn, asks, or is starting. A turn that is long over does not hide a draft, and a question of a subagent outlasts the turn. Wakes, timers and prompts to the role have no entry.
- [x] A turn delivery (`turn`) is never in the mailbox. Test: it is given up on, and is reported as `unconfirmed`.
- [x] `connect()` in `host.ts`: `notBefore` for every entry of the host, also if it counted as online. Test: online twice, with an old refusal.

## B. The alert

- [x] The kind `stuck` as a source of mail, with the message and the cause. It is not a value of `on` in `agents_supervise` or of `superviseOn`.
- [x] Its place in `RANK` and `KINDS` of `compose.ts`, its words in `signals.ts`, and its label in `ono-web`. Test: a wake with each kind has them in the right order.
- [x] It goes through `place()`, to the role. Tests: a vacant role, a handover before and during the attempt, a full mailbox.
- [x] `promote()` in `roles.ts` drops the mail about the new holder. `stuck.untell()` comes before that, so that an unread alert no longer counts as told. Test: the worker gets the role and loses it, and the successor hears once.
- [x] Tests: each row of "When it goes away", also with an attempt that met `Busy`, and a move to another project.
- [x] A worker without a project: no alarm for it, neither while it stays so nor before it gets a project, and then it is reported there.

## C. The alarm

- [x] `deadline()` and `wake()` in `alarm.ts`. The tests' `pass()` fails if an alarm leaves something due.
- [x] Test: a prompt is sent, nobody answers, and an alarm comes every 5 minutes until it is settled.
- [x] With real `workerd`: a host stops answering without closing, and the alert comes without any other request. Another: the process is killed and started again after the alert was due.

## D. Together

- [x] Drive tests in `specs/stuck-prompt.spock` that run `ono-otp`, with a control in `mutations.mjs` for each rule that it can break alone. Add the file to `drives` in `discover.mjs`.
- [x] `ORCHESTRATOR_CONTRACT` in `context.rs` names `stuck` and what to do: do not send it again, tell the user, and cancel it if the host is offline. It fits the limit of the hook's context with 3 characters to spare, so whatever is added next has to replace something.
- [x] README and RFD 0001 ("Supervision").
- [ ] Review of the code by another model.
- [ ] With real agents: a draft in a worker's composer for 5 minutes wakes the orchestrator once.
