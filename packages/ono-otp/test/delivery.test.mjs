import { prepare } from "#drive/world";
import assert from "node:assert/strict";
import { test } from "node:test";
import { transition } from "#otp/transition";
import { cancelled } from "#otp/queries";
import { Account, completed, DAY } from "./helpers.mjs";

const delivered = { type: "delivered" };

test("the first answer is always busy typing, and the message is settled by a later one", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "m");
  const { key } = account.delivery();
  account.busy(key, "typing");
  // onod pushes nothing if it gives up, so ask again once its deadlines are over.
  const [alarm] = account.sent("alarm");
  assert.ok(alarm);
  assert.equal(account.status("m"), "queued");
  account.must({ type: "alarm" });
  assert.deepEqual(account.delivery().key, key);
  account.answer(key, delivered);
  assert.equal(account.status("m"), "delivered");
  assert.deepEqual(account.state.mailbox, []);
  assert.deepEqual(account.sent("confirm"), [{ type: "confirm", key }]);
});

test("a prompt that the agent took is asked about at once", () => {
  const account = Account.team();
  const { worker: session } = account;
  account.ready(session);
  account.prompt(session, "m");
  const { key } = account.delivery();
  account.must({ type: "tab_hold", state: "submitted", key: { session, attempt: key.attempt } });
  assert.deepEqual(account.delivery().key, key);
});

test("a link that comes before the answer settles the message and is kept", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "m");
  const { key } = account.delivery();
  const turn = account.tell(worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.answer(key, delivered);
  assert.partialDeepStrictEqual(account.state.submissions.get(key.message), { id: "m", status: "delivered", key, turn });
  account.run("agents_cancel", { agentId: worker, submissionId: "m" });
  assert.deepEqual(account.sent("stop"), [{ type: "stop", stop: { session: worker, turn } }]);
});

test("a delivered message without a link stops nothing, whatever runs", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "m");
  account.answer(account.delivery().key, delivered);
  account.tell(worker, { type: "working" });
  account.run("agents_cancel", { agentId: worker, submissionId: "m" });
  assert.deepEqual(account.effects, []);
  assert.deepEqual(cancelled(account.state, worker, "m"), { ok: true, value: { status: "not_linked" } });
});

test("cancelling a linked message whose turn ended stops no later turn", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "m");
  const { key } = account.delivery();
  const turn = account.tell(worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.tell(worker, completed(turn));
  account.tell(worker, { type: "working" });
  account.run("agents_cancel", { agentId: worker, submissionId: "m" });
  assert.deepEqual(account.effects, []);
  assert.deepEqual(cancelled(account.state, worker, "m"),
    { ok: true, value: { status: "stop", stop: { session: worker, turn }, result: "already_over" } });
});

test("an immediate turn never waits in the mailbox", () => {
  const account = Account.team();
  const { worker } = account;
  account.prompt(worker, "now", "turn");
  const { key } = account.delivery();
  assert.deepEqual(account.state.mailbox, []);
  account.busy(key, "working");
  assert.partialDeepStrictEqual(account.state.submissions.get(key.message), { id: "now", status: "busy", state: "working" });
  assert.deepEqual(account.state.inFlight, []);
  account.ready(worker);
  assert.deepEqual(account.sent("deliver"), []);
});

test("a turn that only Rex keeps back is sent again as the same attempt when the tab is ready", () => {
  const account = Account.team();
  const { worker } = account;
  account.prompt(worker, "now", "turn");
  const { key } = account.delivery();
  account.busy(key, "rex_unavailable");
  assert.equal(account.status("now"), "queued");
  account.ready(worker);
  assert.deepEqual(account.delivery().key, key);
  account.busy(key, "typing");
  account.answer(key, { type: "delivered" });
  assert.equal(account.status("now"), "delivered");
});

test("a turn is refused if Rex stays away for three seconds, however often it is sent", () => {
  const account = Account.team();
  const { worker } = account;
  account.prompt(worker, "now", "turn");
  const { key } = account.delivery();
  account.tick = 0;
  const start = account.clock;
  account.busy(key, "rex_unavailable");
  assert.equal(account.alarmAt, start + 3_000);
  account.clock = start + 2_000;
  account.ready(worker);
  account.busy(key, "rex_unavailable");
  assert.equal(account.status("now"), "queued");
  account.clock = start + 3_000;
  account.must({ type: "alarm" });
  assert.deepEqual(account.delivery().key, key);
  account.busy(key, "rex_unavailable");
  assert.partialDeepStrictEqual(account.state.submissions.get(key.message), { status: "busy", state: "rex_unavailable" });
  assert.deepEqual(account.state.inFlight, []);
});

test("a turn that waited for Rex is refused at once if the agent works by then", () => {
  const account = Account.team();
  const { worker } = account;
  account.prompt(worker, "now", "turn");
  const { key } = account.delivery();
  account.busy(key, "rex_unavailable");
  account.ready(worker);
  account.busy(key, "working");
  assert.partialDeepStrictEqual(account.state.submissions.get(key.message), { status: "busy", state: "working" });
});

test("a refusal does not end a turn that was sent once more and can still be typed", () => {
  const account = Account.team();
  const { worker } = account;
  account.prompt(worker, "now", "turn");
  const { key } = account.delivery();
  account.ready(worker);
  assert.deepEqual(account.delivery().key, key);
  account.busy(key, "working");
  assert.equal(account.status("now"), "queued");
  account.busy(key, "typing");
  account.answer(key, { type: "delivered" });
  assert.equal(account.status("now"), "delivered");
});

test("what was sent before a reconnect gets no answer, and the next refusal counts", () => {
  const account = Account.team();
  account.prompt(account.worker, "now", "turn");
  const { key } = account.delivery();
  account.offline();
  account.online();
  assert.deepEqual(account.delivery().key, key);
  account.busy(key, "working");
  assert.equal(account.status("now"), "busy");
});

test("a queued prompt that Rex keeps back waits as before", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "later");
  const { key } = account.delivery();
  account.busy(key, "rex_unavailable");
  account.pass(1);
  assert.equal(account.status("later"), "queued");
});

test("a turn that waits for Rex is cancelled when its session ends, unless it may have been typed", () => {
  const ended = typed => {
    const account = Account.team();
    const { worker } = account;
    account.prompt(worker, "now", "turn");
    account.busy(account.delivery().key, "rex_unavailable");
    if (typed) account.ready(worker);
    account.end(worker);
    return account.status("now");
  };
  assert.deepEqual([ended(false), ended(true)], ["cancelled", "unconfirmed"]);
});

test("busy typing does not refuse a turn, which may be the one being typed", () => {
  const account = Account.team();
  account.prompt(account.worker, "now", "turn");
  const { key } = account.delivery();
  account.busy(key, "typing");
  assert.equal(account.status("now"), "queued");
  account.busy(key, "unconfirmed");
  assert.equal(account.status("now"), "unconfirmed");
  account.must({ type: "settle", settle: { ...key, action: "resend" } });
  assert.equal(account.state.mailbox[0].delivery, "followUp");
});

test("an interrupt stops the open turn once and goes ahead of all the session's mail", () => {
  const account = Account.team();
  const { orchestrator, worker } = account;
  const turn = account.tell(orchestrator, { type: "working" });
  account.tell(worker, completed("t"));
  account.prompt(orchestrator, "later");
  account.prompt(orchestrator, "urgent", "interrupt");
  assert.deepEqual(account.effects, [{ type: "stop", stop: { session: orchestrator, turn } }]);
  account.prompt(orchestrator, "urgent too", "interrupt");
  assert.deepEqual(account.effects, []);
  assert.deepEqual(account.texts().map(text => text.slice(0, 12)), ["urgent", "urgent too", "[Supervision", "later"]);
  account.tell(orchestrator, { ...completed(turn), outcome: "interrupted" });
  assert.deepEqual(account.sent("deliver"), []);
  account.ready(orchestrator);
  assert.equal(account.delivery().text, "urgent");
});

test("more messages than the mailbox holds reach an idle orchestrator one at a time", () => {
  const account = Account.team();
  const { orchestrator } = account;
  const limited = input => {
    const n = account.events++;
    const result = transition(account.state, prepare(input), { now: 1e6 + n, inputId: `limited${n}`, mailboxLimit: 1 });
    assert.ok(result.ok);
    account.state = result.value.state;
    account.effects = result.value.effects;
  };
  for (const requestId of ["a", "b", "c"]) {
    account.ready(orchestrator);
    limited({ type: "command", command: { name: "agents_prompt", args: { agentId: orchestrator, requestId, text: requestId } } });
    limited({ type: "reply", key: account.delivery().key, result: delivered });
    assert.equal(account.status(requestId), "delivered");
  }
});

test("a prompt for an offline host waits, and its assignment goes first", () => {
  const account = Account.team();
  const { worker } = account;
  account.ready(worker);
  account.offline();
  account.prompt(worker, "m");
  // Only the alarm for the report that it is stuck.
  assert.deepEqual(account.effects.map(({ type }) => type), ["alarm"]);
  account.online();
  const order = account.effects.filter(({ type }) => type === "assign" || type === "deliver").map(({ type }) => type);
  assert.deepEqual(order, ["assign", "assign", "deliver"]);
});

test("a reconnect repeats every request without an answer, for its own host only", () => {
  const account = Account.team();
  const { worker } = account;
  account.online("other");
  account.ready(worker);
  account.prompt(worker, "m");
  const { key } = account.delivery();
  account.busy(key, "unconfirmed");
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "tab_hold", state: "held", key: { session: worker, hold: "h1" } });
  account.must({ type: "clear", clear: { session: worker, hold: "h1" } });
  account.tell(worker, { type: "working" });
  account.run("agents_cancel", { agentId: worker });
  const repeated = () => account.effects.map(({ type }) => type).filter(type => type !== "assign");
  account.online();
  assert.deepEqual(repeated(), ["settle", "clear", "stop"]);
  account.online("other");
  assert.deepEqual(repeated(), []);
});

test("an attempt without a final answer for a day goes to a person, and is not sent again", () => {
  const account = Account.team();
  account.ready(account.worker);
  account.prompt(account.worker, "m");
  const { key } = account.delivery();
  const [look] = account.sent("alarm");
  assert.equal(look.at, account.clock + 5 * 60_000);
  const expiry = account.state.inFlight[0].startedAt + DAY;
  const at = now => transition(account.state, { type: "alarm" }, { now, inputId: "late", mailboxLimit: 9 });
  const early = at(expiry - 1);
  assert.deepEqual(early.value.effects.map(({ type }) => type), ["deliver", "alarm"]);
  assert.equal(early.value.effects[1].at, expiry);
  const late = at(expiry);
  assert.deepEqual(late.value.state.unresolved.map(pending => pending.key), [key]);
  assert.deepEqual(late.value.effects.map(({ type }) => type), ["alarm"]);
});

test("a cancel removes waiting mail, but not one that may be in the composer", () => {
  const account = Account.team();
  const { worker: agentId } = account;
  account.prompt(agentId, "a");
  account.run("agents_cancel", { agentId, submissionId: "a" });
  assert.equal(account.status("a"), "cancelled");
  account.ready(agentId);
  account.prompt(agentId, "b");
  account.run("agents_cancel", { agentId, submissionId: "b" });
  assert.deepEqual(cancelled(account.state, agentId, "b"), { ok: true, value: { status: "unconfirmed" } });
  assert.equal(account.state.mailbox.length, 1);
});

test("a repeated request id sends nothing twice", () => {
  const account = Account.team();
  account.prompt(account.worker, "m");
  const before = account.state;
  account.prompt(account.worker, "m");
  assert.deepEqual(account.state, before);
});

// ─── Settling and clearing ───────────────────────────────────────────────────

function abandonedAttempt() {
  const account = Account.team();
  account.ready(account.worker);
  account.prompt(account.worker, "m");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  return { account, key, attempt: { session: key.session, attempt: key.attempt } };
}

test("a settle closes the tab until the person's clear is confirmed, then resends once", () => {
  const { account, key, attempt } = abandonedAttempt();
  assert.deepEqual(account.sent("ack_unresolved"), [{ type: "ack_unresolved", key }]);
  account.must({ type: "settle", settle: { ...key, action: "resend" } });
  assert.deepEqual(account.sent("deliver"), []);
  account.must({ type: "settled", key, gateOpen: false });
  assert.deepEqual(account.state.uncleared, [{ state: "dirty", key: attempt }]);
  account.must({ type: "clear", clear: attempt });
  assert.deepEqual(account.sent("deliver"), []);
  account.must({ type: "cleared", key: attempt, gateOpen: true });
  const again = account.delivery();
  assert.notEqual(again.key.attempt, key.attempt);
  assert.deepEqual(account.state.uncleared, []);
});

test("a settle answered late never shows a freed attempt as dirty again", () => {
  const { account, key, attempt } = abandonedAttempt();
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "tab_hold", state: "dirty", key: attempt });
  account.must({ type: "tab_hold", state: "freed", key: attempt });
  account.must({ type: "settled", key, gateOpen: false });
  assert.deepEqual(account.state.uncleared, []);
});

test("the same if the clear's answer was lost with the connection", () => {
  const { account, key, attempt } = abandonedAttempt();
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "tab_hold", state: "dirty", key: attempt });
  account.must({ type: "clear", clear: attempt });
  account.online();
  account.must({ type: "tab_holds", host: "h", holds: [] });
  account.must({ type: "settled", key, gateOpen: false });
  assert.deepEqual(account.state.uncleared, []);
});

test("late news about an attempt nobody waits for is answered and moves nothing", () => {
  const { account, key } = abandonedAttempt();
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "settled", key, gateOpen: false });
  const { submissions } = account.state;
  account.must({ type: "unresolved", key });
  assert.deepEqual(account.effects.map(({ type }) => type), ["settle", "ack_unresolved"]);
  account.answer(key, delivered);
  assert.deepEqual(account.effects.map(({ type }) => type), ["confirm"]);
  assert.deepEqual(account.state.submissions, submissions);
  assert.deepEqual(account.state.mailbox, []);
});

test("a transition leaves the old state alone and repeats itself exactly", () => {
  const { account, key } = abandonedAttempt();
  const before = structuredClone(account.state);
  const run = () => transition(account.state, { type: "settle", settle: { ...key, action: "release" } },
    { now: 5e6, inputId: "again", mailboxLimit: 9 });
  assert.deepEqual(run(), run());
  assert.deepEqual(account.state, before);
});
