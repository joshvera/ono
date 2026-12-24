# RFD 0007 implementation checklist

Design: [RFD0007-stuck-prompts.md](RFD0007-stuck-prompts.md).

## Before code

- [x] What the alarm does after a prompt was typed into a connection that has died: the next one is 24 hours away.
- [x] What the code of today does with a stored alert after a rollback: `compose()` tells it, with an empty heading.
- [x] `specs/stuck-prompt.spock` checked, with a control for each rule.
- [ ] Review of the RFD and the model by another model. **No code before that.**

## A. The entries

- [ ] `State.stuck`, a map from message to `{ project, cause, since, notBefore, told }`, and its empty value in `transition.ts`. Test in `store.test.mjs`: a database without the field loads, and one with it survives a restart.
- [ ] A new `stuck.ts` with one function for the cause, one that compares and withdraws, one for when an entry is due, and one for the alarm.
- [ ] `transition.ts`: compare before and after `dispatch()`. Unchanged entries keep their reference, so that `Store.commit` writes nothing for them.
- [ ] Tests for each row of the table of causes, with `refusals`, `held`, `dirty` and `submitted`, and with a worker that is in a turn, asks, or is starting. Wakes, timers and prompts to the role have no entry.
- [ ] A turn delivery (`turn`) is never in the mailbox. Test: it is given up on, and is reported as `unconfirmed`.
- [ ] `connect()` in `host.ts`: `notBefore` for every entry of the host, also if it counted as online. Test: online twice, with an old refusal.

## B. The alert

- [ ] The kind `stuck` as a source of mail, with the message and the cause. It is not a value of `on` in `agents_supervise` or of `superviseOn`.
- [ ] Its place in `RANK` and `KINDS` of `compose.ts`, its words in `signals.ts`, and its label in `ono-web`. Test: a wake with each kind has them in the right order.
- [ ] It goes through `place()`, to the role. Tests: a vacant role, a handover before and during the attempt, a full mailbox.
- [ ] `promote()` in `roles.ts` drops the mail about the new holder. An unread alert is then no longer told. Test: the worker gets the role and loses it, and the successor hears once.
- [ ] Tests: each row of "When it goes away", also with an attempt that met `Busy`, and a move to another project.

## C. The alarm

- [ ] `deadline()` and `wake()` in `alarm.ts`. The tests' `pass()` fails if an alarm leaves something due.
- [ ] Test: a prompt is sent, nobody answers, and an alarm comes every 5 minutes until it is settled.
- [ ] With real `workerd`: a host stops answering without closing, and the alert comes without any other request. Another: the process is killed and started again after the alert was due.

## D. Together

- [ ] Drive tests in `specs/stuck-prompt.spock` that run `ono-otp`, with a control in `mutations.mjs` for each rule that it can break alone. Add the file to `drives` in `discover.mjs`.
- [ ] `ORCHESTRATOR_CONTRACT` in `context.rs` names `stuck` and what to do: do not send the prompt again, tell the user what a person has to do, and for an offline host cancel it before giving the work to somebody else. It still has to fit the limit of the hook's context.
- [ ] README and RFD 0001 ("Supervision").
- [ ] Review of the code by another model.
- [ ] With real agents: a draft in a worker's composer for 5 minutes wakes the orchestrator once.
