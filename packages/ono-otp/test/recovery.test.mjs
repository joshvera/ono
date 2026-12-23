// What happens after onod has given up on an attempt: late prompts, repeated sends, clears that fail,
// and composers that nothing is typed into.
import assert from "node:assert/strict";
import { test } from "node:test";
import { Account } from "./helpers.mjs";

const RECOVERY = ["effort", "recovery"];
const connect = (account, features = RECOVERY) =>
  account.must({ type: "connection", host: { id: "h", online: true, ...(features && { features }) } });

/** A worker's prompt that onod has given up on. */
function lost(features) {
  const account = Account.team();
  connect(account, features);
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "m");
  const { key } = account.delivery();
  account.busy(key, "typing");
  account.must({ type: "unresolved", key });
  assert.equal(account.status("m"), "unconfirmed");
  return { account, worker, key };
}
const settle = (account, key, action, seen) =>
  account.must({ type: "settle", settle: { ...key, action, ...(seen !== undefined && { seen }) } });
/** onod has the answer, and the tab takes prompts again. */
function freed(account, key) {
  account.must({ type: "settled", key, gateOpen: true });
  const [{ delivery: { text, seen, ...sent } }] = account.sent("deliver");
  return { sent, seen, text };
}
const submission = (account, key) => account.state.submissions.get(key.message);

test("a prompt taken late delivers its message while a person is still asked about it", () => {
  const { account, key } = lost();
  account.must({ type: "taken", key });
  assert.partialDeepStrictEqual(submission(account, key), { status: "delivered", key });
  assert.deepEqual(account.state.unresolved, []);
  assert.deepEqual(account.effects.map(({ type }) => type), ["confirm"], "nothing to settle: onod knows");
  assert.equal(account.send({ type: "settle", settle: { ...key, action: "resend" } }), false);
});

test("a prompt taken late delivers a message that waits to be sent again", () => {
  const { account, worker, key } = lost();
  settle(account, key, "resend", 1);
  account.must({ type: "taken", key });
  assert.equal(account.status("m"), "delivered");
  account.must({ type: "settled", key, gateOpen: false });
  account.ready(worker);
  assert.deepEqual(account.sent("deliver"), []);
});

test("a prompt taken late delivers a message whose new attempt is out, and that attempt is settled by itself", () => {
  const { account, key } = lost();
  settle(account, key, "resend", 1);
  const { sent: newer } = freed(account, key);
  account.busy(newer, "typing");
  account.must({ type: "taken", key });
  assert.partialDeepStrictEqual(submission(account, key), { status: "delivered", key });
  account.must({ type: "unresolved", key: newer });
  assert.deepEqual(account.state.unresolved, [], "nobody is asked");
  assert.deepEqual(account.sent("settle"), [{ type: "settle", settle: { ...newer, action: "release" } }]);
});

test("a prompt taken late also ends the question about the attempt that followed it", () => {
  const { account, key } = lost();
  settle(account, key, "resend", 1);
  const { sent: newer } = freed(account, key);
  account.must({ type: "unresolved", key: newer });
  assert.equal(account.state.unresolved.length, 1);
  account.must({ type: "taken", key });
  assert.deepEqual(account.state.unresolved, []);
  assert.deepEqual(account.sent("settle"), [{ type: "settle", settle: { ...newer, action: "release" } }]);
});

test("a prompt taken late changes nothing after read, and nothing for a session that has the message now", () => {
  const first = lost();
  settle(first.account, first.key, "read", 1);
  const before = submission(first.account, first.key);
  first.account.must({ type: "taken", key: first.key });
  assert.deepEqual(submission(first.account, first.key), before);
  assert.equal(first.account.sent("confirm").length, 1);

  const account = Account.team();
  connect(account);
  const { projectId, orchestrator, worker } = account;
  account.ready(orchestrator);
  account.prompt(orchestrator, "m");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.promote(projectId, worker);
  account.must({ type: "taken", key });
  assert.equal(account.status("m"), "queued", "the new orchestrator has not read it");
  account.ready(worker);
  assert.equal(account.delivery().key.session, worker);
});

test("a resend carries what the page showed on every delivery of the new attempt", () => {
  const { account, worker, key } = lost();
  account.tell(worker, { type: "working" });
  settle(account, key, "resend", 1);
  const { sent, seen } = freed(account, key);
  assert.equal(seen, 1, "what was shown, not the newest event");
  account.busy(sent, "typing");
  connect(account);
  assert.deepEqual(account.sent("deliver").map(({ delivery }) => [delivery.attempt, delivery.seen]), [[sent.attempt, 1]]);
  account.must({ type: "unresolved", key: sent });
  settle(account, sent, "resend", 2);
  assert.equal(freed(account, sent).seen, 2, "the newer answer covers the earlier attempts too");
});

test("what a person saw in one tab says nothing about another, and comes back with the role", () => {
  const account = Account.team();
  connect(account);
  const { projectId, orchestrator, worker } = account;
  account.ready(orchestrator);
  account.prompt(orchestrator, "m");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.must({ type: "settle", settle: { ...key, action: "release", seen: 1 } });
  account.promote(projectId, worker);
  account.ready(worker);
  const [{ delivery: elsewhere }] = account.sent("deliver");
  assert.deepEqual([elsewhere.session, "seen" in elsewhere], [worker, false]);
  account.busy(elsewhere, "working");
  account.promote(projectId, orchestrator);
  account.must({ type: "settled", key, gateOpen: true });
  const [{ delivery: back }] = account.sent("deliver");
  assert.deepEqual([back.session, back.seen], [orchestrator, 1]);
});

test("a message that a handover released was shown to nobody", () => {
  const account = Account.team();
  connect(account);
  const { projectId, orchestrator, worker } = account;
  account.ready(orchestrator);
  account.prompt(orchestrator, "m");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.promote(projectId, worker);
  account.promote(projectId, orchestrator);
  const { sent, seen } = freed(account, key);
  assert.notEqual(sent.attempt, key.attempt);
  assert.equal(seen, undefined);
});

test("an onod from before recovery gets neither seen nor a state, and its closed gate still means dirty", () => {
  const { account, worker, key } = lost(null);
  settle(account, key, "resend", 1);
  account.must({ type: "settled", key, gateOpen: false });
  const attempt = { session: worker, attempt: key.attempt };
  assert.deepEqual(account.state.uncleared, [{ state: "dirty", key: attempt }]);
  account.must({ type: "clear", clear: { ...attempt, state: "dirty" } });
  assert.deepEqual(account.sent("clear"), [{ type: "clear", clear: attempt }]);
  account.must({ type: "cleared", key: attempt, gateOpen: true });
  assert.equal("seen" in account.sent("deliver")[0].delivery, false);
});

test("a tab that freed itself and works again is not taken for a dirty one", () => {
  const { account, key } = lost();
  settle(account, key, "read", 1);
  account.must({ type: "settled", key, gateOpen: false });
  assert.deepEqual(account.state.uncleared, []);
});

test("a clear names the state it was given for, and is stale once that has changed", () => {
  const { account, worker, key } = lost();
  const attempt = { session: worker, attempt: key.attempt };
  account.must({ type: "tab_hold", state: "dirty", key: attempt });
  assert.equal(account.send({ type: "clear", clear: { ...attempt, state: "submitted" } }), false);
  assert.equal(account.refused, "stale_clear");
  account.must({ type: "clear", clear: attempt });
  assert.deepEqual(account.sent("clear"), [{ type: "clear", clear: { ...attempt, state: "dirty" } }]);
});

test("a clear that failed leaves the tab dirty, is not repeated, and can be given again", () => {
  const { account, worker, key } = lost();
  const attempt = { session: worker, attempt: key.attempt };
  account.must({ type: "tab_hold", state: "dirty", key: attempt });
  account.must({ type: "clear", clear: attempt });
  account.must({ type: "clear_failed", key: { ...attempt, state: "dirty" } });
  assert.deepEqual([...account.state.failedClears], [[worker, key.attempt]]);
  assert.equal(account.state.uncleared.length, 1);
  connect(account);
  assert.deepEqual(account.sent("clear"), []);
  account.must({ type: "clear", clear: attempt });
  assert.equal(account.sent("clear").length, 1);
  assert.equal(account.state.failedClears.size, 0);
});

test("a refusal is kept with its start until it is over, and a list replaces those of its host only", () => {
  const account = Account.team();
  connect(account);
  account.must({ type: "connection", host: { id: "g", online: true, features: RECOVERY } });
  const far = account.open(null, "g");
  const { orchestrator, worker } = account;
  const refuse = (session, refused) => account.must({ type: "composer_refusal", session, refused });
  refuse(worker, true);
  refuse(far, true);
  const since = account.state.refusals.get(worker);
  refuse(worker, true);
  assert.equal(account.state.refusals.get(worker), since, "a repeat is not a new one");
  account.must({ type: "composer_refusals", host: "h", sessions: [orchestrator, worker, far] });
  assert.deepEqual(new Set(account.state.refusals.keys()), new Set([worker, far, orchestrator]));
  assert.equal(account.state.refusals.get(worker), since);
  account.must({ type: "composer_refusals", host: "h", sessions: [] });
  assert.deepEqual([...account.state.refusals.keys()], [far]);
  refuse(worker, true);
  account.end(worker);
  assert.deepEqual([...account.state.refusals.keys()], [far], "an ended tab refuses nothing");
  refuse(worker, true);
  assert.equal(account.state.refusals.has(worker), false);
});

test("a prompt that must go now is refused by a composer that is not empty, and other mail waits", () => {
  const account = Account.team();
  connect(account);
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "now", "turn");
  account.busy(account.delivery().key, "composer");
  assert.partialDeepStrictEqual([...account.state.submissions.values()], [{ id: "now", status: "busy", state: "composer" }]);
  account.ready(worker);
  account.prompt(worker, "later");
  const { key } = account.delivery();
  account.busy(key, "composer");
  account.ready(worker);
  assert.deepEqual(account.delivery().key, key, "the same attempt, since nothing was typed");
});

test("typing is timed from its first answer, and no longer once anything else is the matter", () => {
  const account = Account.team();
  connect(account);
  const { worker } = account;
  account.ready(worker);
  account.prompt(worker, "m");
  const { key } = account.delivery();
  account.busy(key, "typing");
  const [{ typingSince }] = account.state.inFlight;
  assert.equal(typeof typingSince, "number");
  account.busy(key, "typing");
  assert.equal(account.state.inFlight[0].typingSince, typingSince);
  account.busy(key, "working");
  assert.equal(account.state.inFlight[0].typingSince, undefined);
});

test("a gap takes a number and counts as a possible turn, but tells the orchestrator nothing", () => {
  const account = Account.team();
  connect(account);
  const { worker } = account;
  account.ready(worker);
  account.tell(worker, { type: "gap" });
  assert.partialDeepStrictEqual(account.state.sessions.get(worker), { sequence: 2, lastTurn: 2 });
  assert.deepEqual(account.state.mailbox, []);
  account.tell(worker, { type: "blocked", on: "permission", record: null });
  assert.partialDeepStrictEqual(account.state.sessions.get(worker), { sequence: 3, lastTurn: 2 });
});
