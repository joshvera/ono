import assert from "node:assert/strict";
import { test } from "node:test";
import { Account, completed } from "./helpers.mjs";

function once() {
  const a = Account.team();
  a.worker = a.open(null);
  a.command({ name: "agents_supervise", args: { worker: a.worker, supervisor: a.orchestrator, once: true } });
  return a;
}

function start(a, requestId, quiet = true) {
  a.ready(a.worker);
  a.command({ name: "agents_prompt", args: { agentId: a.worker, text: requestId, requestId, quiet } });
  const { key } = a.delivery();
  const turn = a.tell(a.worker, { type: "working" });
  return { type: "turn_linked", key, turn };
}

function requested(a) {
  const link = start(a, "next", false);
  a.must(link);
  a.tell(a.worker, completed(link.turn));
  assert.match(a.state.mailbox.at(-1).text, /for next$/m);
  assert.ok(![...a.state.supervisions.values()].some(s => s.worker === a.worker));
}

test("quiet suppresses only its linked plain completion and preserves once", () => {
  const a = once();
  const link = start(a, "first");
  a.must(link);
  a.tell(a.worker, completed(link.turn));
  assert.deepEqual(a.state.mailbox, []);
  requested(a);
});

for (const action of ["read", "resend", "release", "late", "linked"]) {
  test("quiet attempt survives " + action, () => {
    const a = once();
    const link = start(a, "first");
    a.must({ type: "unresolved", key: link.key });
    const settle = { ...link.key, action: ["late", "linked"].includes(action) ? "resend" : action };
    a.must({ type: "settle", settle });
    if (action === "linked") a.must(link);
    a.tell(a.worker, completed(link.turn));
    if (action === "late") a.must(link);
    assert.equal(a.state.mailbox.some(m => m.text.includes("turn " + link.turn)), action !== "linked");
    if (action !== "read") {
      a.ready(a.worker);
      const retry = a.delivery().key;
      a.must({ type: "turn_linked", key: retry, turn: "retry" });
      a.tell(a.worker, completed("retry"));
    }
    requested(a);
  });
}

test("a late link after another send cannot resolve the new attempt", () => {
  const a = once();
  const link = start(a, "first");
  a.must({ type: "unresolved", key: link.key });
  a.must({ type: "settle", settle: { ...link.key, action: "resend" } });
  a.tell(a.worker, completed(link.turn));
  a.ready(a.worker);
  const { key } = a.delivery();
  assert.notEqual(key.attempt, link.key.attempt);
  a.must(link);
  a.answer(key, { type: "delivered" });
  a.tell(a.worker, completed("second"));
  assert.match(a.state.mailbox[0].text, /second completed/);
  requested(a);
});

test("Busy cannot clear the doubt surrounding a quiet attempt", () => {
  const a = once();
  const link = start(a, "first");
  a.busy(link.key, "working");
  a.tell(a.worker, completed(link.turn));
  assert.ok([...a.state.supervisions.values()].some(s => s.worker === a.worker));
  a.must(link);
  requested(a);
});

test("three plain completions wait together", () => {
  const a = Account.team();
  for (const t of ["one", "two", "three"]) a.tell(a.worker, completed(t));
  assert.equal(a.state.mailbox.length, 1);
  assert.match(a.state.mailbox[0].text, /one.*two.*three/s);
});

for (const fields of [{ outcome: "errored" }, { asked: true }, { subagents: "unknown" }, { subagents: 1 }]) {
  test("quiet still signals and keeps once for " + JSON.stringify(fields), () => {
    const a = once();
    const link = start(a, "first");
    a.must(link);
    a.tell(a.worker, { ...completed(link.turn), ...fields });
    assert.match(a.state.mailbox[0].text, /for first/);
    requested(a);
  });
}

test("quiet does not suppress blocks or rests, neither consumes once", () => {
  const a = once();
  const link = start(a, "first");
  a.must(link);
  a.tell(a.worker, { type: "blocked", record: null, on: "permission" });
  assert.match(a.state.mailbox[0].text, /blocked/);
  a.tell(a.worker, { type: "unblocked", record: null });
  a.tell(a.worker, { type: "resting", turn: link.turn });
  assert.match(a.state.mailbox[0].text, /background jobs/);
  assert.equal(a.state.sessions.get(a.worker).activeTurn, link.turn);
  a.tell(a.worker, completed(link.turn));
  requested(a);
});

test("quiet defaults to false and changing it conflicts", () => {
  const a = once();
  const args = { agentId: a.worker, requestId: "repeat", text: "hello" };
  a.command({ name: "agents_prompt", args });
  a.command({ name: "agents_prompt", args: { ...args, quiet: false } });
  assert.equal(a.response.duplicate, true);
  assert.equal(a.run("agents_prompt", { ...args, quiet: true }), false);
  assert.equal(a.refused, "idempotencyConflict");
});

test("the opening prompt consumes once without an attempt", () => {
  const a = Account.team();
  a.command({ name: "agents_create", args: { projectId: a.projectId, superviseOnce: true,
    idempotencyKey: "initial", prompt: "go", harness: "claude", workspace: "file://h/w" } });
  const worker = a.response.session.id;
  a.tell(worker, completed("one"));
  a.tell(worker, completed("two"));
  assert.match(a.state.mailbox[0].text, /one completed/);
  assert.doesNotMatch(a.state.mailbox[0].text, /two completed/);
});

test("a failure splits completions and no message exceeds twenty lines", () => {
  const a = Account.team();
  for (let n = 1; n <= 21; n++) a.tell(a.worker, completed(String(n)));
  a.tell(a.worker, { ...completed("22"), outcome: "interrupted" });
  a.tell(a.worker, completed("23"));
  assert.deepEqual(a.state.mailbox.map(m => m.source.lines.length), [20, 1, 1, 1]);
  assert.deepEqual(a.state.mailbox.map(m => m.source.kind), ["completed", "completed", "failed", "completed"]);
});

function issued(a, turn) {
  const record = "[ono record] worker=" + a.worker + " turn=" + turn + " outcome=completed request=q token=random";
  a.state = { ...a.state, records: new Map([[record, { worker: a.worker, turn, expiresAt: 86400000 }]]) };
  return record;
}

test("only the exact record at the current recipient strikes the named plain line", () => {
  const a = Account.team();
  const next = a.open(a.projectId);
  a.tell(a.worker, completed("older"));
  a.tell(a.worker, { type: "resting", turn: "two" });
  a.tell(a.worker, completed("two"));
  const record = issued(a, "two");
  const receive = (session, record) => a.must({ type: "received", session, record });
  a.promote(a.projectId, next);
  receive(a.orchestrator, record);
  for (const field of ["worker", "turn", "outcome", "request", "token"])
    receive(next, record.replace(field + "=", field + "=x"));
  for (const bad of ["random", record.slice(0, -1), record + " trailing"]) receive(next, bad);
  assert.match(a.state.mailbox[0].text, /two completed/);
  receive(next, record);
  assert.doesNotMatch(a.state.mailbox[0].text, /two completed/);
  assert.match(a.state.mailbox[0].text, /older completed.*background jobs/s);
  receive(next, issued(a, "older"));
  assert.match(a.state.mailbox[0].text, /background jobs/);
});

test("busy freezes the text through handover, including reads", () => {
  const a = Account.team();
  const next = a.open(a.projectId);
  a.tell(a.worker, completed("one"));
  a.ready(a.orchestrator);
  const { key, text } = a.delivery();
  a.busy(key, "working");
  a.promote(a.projectId, next);
  a.tell(a.worker, completed("two"));
  a.must({ type: "received", session: next, record: issued(a, "one") });
  assert.equal(a.state.mailbox[0].text, text);
  assert.equal(a.state.mailbox.length, 2);
});

test("released groups retain all events and disappear on own promotion", () => {
  const a = Account.team();
  a.tell(a.worker, completed("one"));
  a.tell(a.worker, completed("two"));
  a.ready(a.orchestrator);
  const first = a.delivery();
  a.must({ type: "unresolved", key: first.key });
  a.tell(a.worker, completed("three"));
  a.ready(a.orchestrator);
  const { key, text } = a.delivery();
  assert.equal(text, first.text.replace("\n", " (again)\n") + "\n+1 more signal of this agent in the next wake.");
  a.must({ type: "unresolved", key });
  a.must({ type: "settle", settle: { ...key, action: "release" } });
  assert.deepEqual(a.state.mailbox.map(mail => mail.source.lines.length), [2, 1]);
  a.promote(a.projectId, a.worker);
  assert.deepEqual(a.state.mailbox, []);
});
