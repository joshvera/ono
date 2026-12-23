// Orders that cross two rules, which each drive model alone cannot reach.
import assert from "node:assert/strict";
import { test } from "node:test";
import { cancelled, submission } from "#otp/queries";
import { Account, completed } from "./helpers.mjs";

// ─── Erasing needs both the end and onod's success ───────────────────────────

function erasing() {
  const account = Account.team();
  const { worker: session } = account;
  account.run("agents_delete", { agentId: session, mode: "erase" });
  const [command] = account.sent("host_command");
  return Object.assign(account, {
    command, session,
    result: type => account.must({
      type: "host_result", request: command.request, session,
      result: type === "ok" ? { type } : { type, reason: "Rex refused" },
    }),
    kept: () => account.state.sessions.get(session),
    waits: () => account.state.pendingHostCommands.has(command.request),
  });
}

test("an end before the answer keeps the session until onod confirms the erase", () => {
  const account = erasing();
  account.end(account.session);
  assert.ok(account.kept().ended);
  assert.ok(account.waits());
  account.result("ok");
  assert.equal(account.kept(), undefined);
  assert.equal(account.waits(), false);
});

test("an end before a failed erase keeps the session for good", () => {
  const account = erasing();
  account.end(account.session);
  account.result("failed");
  assert.ok(account.kept().ended);
  assert.equal(account.kept().archived, false);
  assert.equal(account.waits(), false);
});

test("a confirmed erase waits for the end, then asks onod for its stored answer", () => {
  const account = erasing();
  account.result("ok");
  assert.equal(account.kept().ended, null);
  account.end(account.session);
  assert.ok(account.kept().ended);
  assert.deepEqual(account.sent("host_command"), [account.command]);
  account.result("ok");
  assert.equal(account.kept(), undefined);
  assert.equal(account.waits(), false);
});

test("a failed erase before the end leaves an ordinary session, which can then end", () => {
  const account = erasing();
  account.result("failed");
  assert.equal(account.kept().archived, false);
  assert.equal(account.waits(), false);
  account.end(account.session);
  assert.ok(account.kept().ended);
  assert.deepEqual(account.sent("host_command"), []);
});

// ─── A late settle against a clear and a snapshot ────────────────────────────

function clearedAcrossAReconnect(holds) {
  const account = Account.team();
  const { worker: session } = account;
  account.ready(session);
  account.prompt(session, "m");
  const { key } = account.delivery();
  const a = { session, attempt: key.attempt };
  account.must({ type: "unresolved", key });
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "tab_hold", state: "dirty", key: a });
  account.must({ type: "clear", clear: a });
  account.online();
  account.must({ type: "tab_holds", host: "h", holds: holds(session) });
  account.must({ type: "cleared", key: a, gateOpen: false });
  return { account, settled: () => account.must({ type: "settled", key, gateOpen: false }) };
}

test("a cleared attempt stays cleared when its row went with a snapshot", () => {
  const { account, settled } = clearedAcrossAReconnect(() => []);
  settled();
  assert.deepEqual(account.state.uncleared, []);
  assert.deepEqual(account.state.pendingSettles, []);
});

test("a late settle does not replace a newer attempt", () => {
  const b = session => ({ state: "submitted", key: { session, attempt: "b" } });
  const { account, settled } = clearedAcrossAReconnect(session => [b(session)]);
  settled();
  assert.deepEqual(account.state.uncleared, [b(account.worker)]);
});

test("nor without any clear: the snapshot already says whose tab it is", () => {
  const account = Account.team();
  const { worker: session } = account;
  account.ready(session);
  account.prompt(session, "m");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  const b = { state: "submitted", key: { session, attempt: "b" } };
  account.must({ type: "tab_holds", host: "h", holds: [b] });
  account.must({ type: "settled", key, gateOpen: false });
  assert.deepEqual(account.state.uncleared, [b]);
});

test("clearing a hold does not drop the settle of an attempt that was never shown", () => {
  const account = Account.team();
  const { worker: session } = account;
  account.ready(session);
  account.prompt(session, "m");
  const { key } = account.delivery();
  account.must({ type: "unresolved", key });
  account.must({ type: "tab_hold", state: "held", key: { session, hold: "h1" } });
  account.must({ type: "clear", clear: { session, attempt: key.attempt, hold: "h1" } });
  const [{ clear }] = account.sent("clear");
  assert.deepEqual(clear, { session, hold: "h1" });
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "cleared", key: clear, gateOpen: false });
  assert.equal(account.state.pendingSettles.length, 1);
});

test("a turn that frees its submitted attempt says nothing about a settle", () => {
  const account = Account.team();
  const { worker: session } = account;
  account.ready(session);
  account.prompt(session, "m");
  const { key } = account.delivery();
  const attempt = { session, attempt: key.attempt };
  account.must({ type: "tab_hold", state: "submitted", key: attempt });
  account.must({ type: "unresolved", key });
  account.must({ type: "settle", settle: { ...key, action: "read" } });
  account.must({ type: "tab_hold", state: "freed", key: attempt });
  assert.deepEqual(account.state.uncleared, []);
  assert.deepEqual(account.state.pendingSettles, [{ ...key, action: "read" }]);
});

// ─── A link that arrives while another session has the role ──────────────────

function linkedDuringAHandover() {
  const account = Account.team();
  const { projectId, coordinator: a, worker: b } = account;
  account.ready(a);
  account.prompt(a, "m");
  const { key } = account.delivery();
  account.promote(projectId, b);
  const turn = account.tell(a, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  assert.equal(account.status("m"), "queued");
  return { account, a, b, key, turn };
}

test("the link counts if the role returns and that attempt is the one delivered", () => {
  const { account, a, key, turn } = linkedDuringAHandover();
  account.promote(account.projectId, a);
  account.answer(key, { type: "delivered" });
  assert.deepEqual(account.state.submissions.get("m"), { id: "m", status: "delivered", key, turn });
  assert.equal(account.state.submissions.size, 1);
  account.run("agents_cancel", { agentId: a, submissionId: "m" });
  assert.deepEqual(account.sent("stop"), [{ type: "stop", stop: { session: a, turn } }]);
});

test("the link of the old attempt never counts for the one that won", () => {
  const { account, b } = linkedDuringAHandover();
  account.ready(b);
  const won = account.delivery().key;
  account.answer(won, { type: "delivered" });
  assert.deepEqual([...account.state.submissions.values()], [{ id: "m", status: "delivered", key: won, turn: null }]);
  account.run("agents_cancel", { agentId: b, submissionId: "m" });
  assert.deepEqual(account.sent("stop"), []);
  assert.deepEqual(cancelled(account.state, b, "m"), { ok: true, value: { status: "not_linked" } });
});

test("the link goes with its session", () => {
  const { account, a } = linkedDuringAHandover();
  account.end(a);
  assert.deepEqual(account.state.inFlight, []);
  assert.deepEqual([...account.state.submissions.keys()], ["m"]);
});

test("a linked turn that ends during the handover is never stopped", () => {
  const { account, a, key, turn } = linkedDuringAHandover();
  account.tell(a, completed(turn));
  account.promote(account.projectId, a);
  account.answer(key, { type: "delivered" });
  account.tell(a, { type: "working" });
  account.run("agents_cancel", { agentId: a, submissionId: "m" });
  assert.deepEqual(account.sent("stop"), []);
  assert.deepEqual(cancelled(account.state, a, "m"),
    { ok: true, value: { status: "stop", stop: { session: a, turn }, result: "already_over" } });
});

// Callers choose request IDs, so one can equal any ID that ono-otp allocates.
for (const order of ["before", "after"]) {
  const collision = () => {
    const account = Account.team();
    const { projectId, coordinator: a, worker: b } = account;
    account.ready(a);
    account.prompt(a, "m");
    const { key } = account.delivery();
    account.promote(projectId, b);
    const turn = account.tell(a, { type: "working" });
    const link = () => account.must({ type: "turn_linked", key, turn });
    if (order === "after") link();
    account.prompt(b, key.attempt);
    if (order === "before") link();
    return { account, b, key };
  };

  test(`a prompt named like an attempt and sent ${order} its link is cancelled as itself`, () => {
    const { account, b, key } = collision();
    assert.equal(account.status(key.attempt), "queued");
    assert.equal(account.state.mailbox.length, 2);
    account.run("agents_cancel", { agentId: b, submissionId: key.attempt });
    assert.deepEqual(account.sent("stop"), []);
    assert.equal(account.status(key.attempt), "cancelled");
    assert.deepEqual(account.texts(), ["m"]);
  });

  test(`a prompt named like an attempt and sent ${order} its link outlives the message`, () => {
    const { account, b, key } = collision();
    account.ready(b);
    account.answer(account.delivery().key, { type: "delivered" });
    assert.equal(account.status("m"), "delivered");
    assert.equal(account.status(key.attempt), "queued");
    account.ready(b);
    assert.equal(account.delivery().text, key.attempt);
  });
}

test("a link waiting for its attempt is no submission that anyone can look up or cancel", () => {
  const { account, a, key } = linkedDuringAHandover();
  const command = { name: "agents_cancel", args: { agentId: a, submissionId: key.attempt } };
  assert.equal(account.send({ type: "command", command }), false);
  assert.equal(account.refused, "not_found");
  assert.equal(submission(account.state, key.attempt).ok, false);
});

// ─── One reader, two supervisions ────────────────────────────────────────────

test("a signal shared with the role uses up the reader's one-time supervision", () => {
  const account = Account.team();
  const { projectId, coordinator: a, worker } = account;
  const c = account.open(projectId);
  account.run("agents_supervise", { supervisor: a, worker, once: true });
  account.tell(worker, completed("t1"));
  assert.equal(account.state.mailbox.length, 1);
  account.promote(projectId, c);
  account.tell(worker, completed("t2"));
  assert.deepEqual(account.state.mailbox.map(({ target }) => target), [{ coordinatorOf: projectId }, { coordinatorOf: projectId }]);
});

test("a one-time supervision survives a signal that its filter leaves out or that is dropped", () => {
  const account = Account.team();
  const { projectId, coordinator, worker } = account;
  account.run("agents_supervise", { supervisor: coordinator, worker, once: true, on: ["failed"] });
  account.tell(worker, completed("t1"));
  const role = [...account.state.supervisions.values()].find(({ target, worker: of }) => "coordinatorOf" in target && of === worker);
  account.state = { ...account.state, supervisions: new Map(account.state.supervisions).set(role.id, { ...role, once: true }) };
  account.promote(projectId, worker);
  account.tell(worker, completed("t2"));
  assert.ok(account.state.supervisions.has(role.id));
  assert.equal([...account.state.supervisions.values()].filter(({ target, once }) => once && "session" in target).length, 1);
});
