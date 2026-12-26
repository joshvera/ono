// Orders that cross two rules, which each drive model alone cannot reach.
import assert from "node:assert/strict";
import { test } from "node:test";
import { cancelled, sessionStatus, submission } from "#otp/queries";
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

test("a confirmed erase waits for the end, without resending on reconnect", () => {
  const account = erasing();
  account.result("ok");
  assert.equal(account.kept().ended, null);
  assert.equal(account.state.pendingHostCommands.get(account.command.request).confirmed, true);
  account.offline();
  account.online();
  assert.deepEqual(account.sent("host_command"), []);
  account.end(account.session);
  assert.deepEqual(account.sent("host_command"), []);
  assert.equal(account.kept(), undefined);
  assert.equal(account.waits(), false);
});

test("a second erase success after removal leaves no pending confirmation", () => {
  const account = erasing();
  const { session } = account;
  assert.ok(account.run("agents_delete", { agentId: session, mode: "erase" }));
  const [{ request }] = account.sent("host_command");
  account.result("ok");
  account.end(session);
  assert.equal(account.kept(), undefined);
  account.must({ type: "host_result", request, session, result: { type: "ok" } });
  assert.equal(account.state.pendingHostCommands.size, 0);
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
  const { projectId, orchestrator: a, worker: b } = account;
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
  assert.partialDeepStrictEqual(submission(account.state, a, "m").value, { id: "m", status: "delivered", key, turn, outcome: null });
  assert.equal(account.state.submissions.size, 1);
  account.run("agents_cancel", { agentId: a, submissionId: "m" });
  assert.deepEqual(account.sent("stop"), [{ type: "stop", stop: { session: a, turn } }]);
});

test("the link of the old attempt never counts for the one that won", () => {
  const { account, a, b, turn } = linkedDuringAHandover();
  account.ready(b);
  const won = account.delivery().key;
  account.answer(won, { type: "delivered" });
  const current = () => submission(account.state, a, "m").value;
  assert.partialDeepStrictEqual(current(), { id: "m", status: "delivered", key: won, turn: null, outcome: null });
  assert.equal(account.run("agents_cancel", { agentId: b, submissionId: "m" }), false);
  assert.equal(submission(account.state, b, "m").error.code, "not_found");
  account.run("agents_cancel", { agentId: a, submissionId: "m" });
  assert.deepEqual(account.sent("stop"), []);
  assert.deepEqual(cancelled(account.state, a, "m"), { ok: true, value: { status: "not_linked" } });
  account.tell(a, completed(turn));
  account.must({ type: "turn_linked", key: won, turn });
  assert.equal(current().outcome, null);
  account.tell(b, { ...completed(turn), outcome: "interrupted" });
  assert.equal(current().outcome, "interrupted");
});

test("the link goes with its session", () => {
  const { account, a } = linkedDuringAHandover();
  account.end(a);
  assert.deepEqual(account.state.inFlight, []);
  assert.equal(submission(account.state, a, "m").value.status, "queued");
});

test("a linked turn that ends during the handover is never stopped", () => {
  const { account, a, key, turn } = linkedDuringAHandover();
  account.tell(a, completed(turn));
  account.promote(account.projectId, a);
  account.answer(key, { type: "delivered" });
  assert.equal(submission(account.state, a, "m").value.outcome, "completed");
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
    const { projectId, orchestrator: a, worker: b } = account;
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
  assert.equal(submission(account.state, a, key.attempt).ok, false);
});

// ─── One reader, two supervisions ────────────────────────────────────────────

test("a signal shared with the role uses up the reader's one-time supervision", () => {
  const account = Account.team();
  const { projectId, orchestrator: a, worker } = account;
  const c = account.open(projectId);
  account.run("agents_supervise", { supervisor: a, worker, once: true });
  account.tell(worker, completed("t1"));
  assert.equal(account.state.mailbox.length, 1);
  account.promote(projectId, c);
  account.tell(worker, completed("t2"));
  assert.match(account.state.mailbox[0].text, /t1 completed.*t2 completed/s);
  assert.deepEqual(account.state.mailbox.map(({ target }) => target), [{ orchestratorOf: projectId }]);
});

test("a one-time supervision survives a signal that its filter leaves out or that is dropped", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  account.run("agents_supervise", { supervisor: orchestrator, worker, once: true, on: ["failed"] });
  account.tell(worker, completed("t1"));
  const role = [...account.state.supervisions.values()].find(({ target, worker: of }) => "orchestratorOf" in target && of === worker);
  account.state = { ...account.state, supervisions: new Map(account.state.supervisions).set(role.id, { ...role, once: true }) };
  account.promote(projectId, worker);
  account.tell(worker, completed("t2"));
  assert.ok(account.state.supervisions.has(role.id));
  assert.equal([...account.state.supervisions.values()].filter(({ target, once }) => once && "session" in target).length, 1);
});

test("one requestId fans out to two addressed agents with distinct receipts", () => {
  const account = Account.team();
  const { orchestrator, worker } = account;
  for (const agent of [orchestrator, worker]) assert.ok(account.prompt(agent, "shared"));
  assert.equal(account.state.mailbox.length, 2);
  const [first, second] = account.state.mailbox;
  assert.notEqual(first.message, second.message);
  assert.ok(account.run("agents_cancel", { agentId: worker, submissionId: "shared" }));
  assert.deepEqual(account.state.mailbox, [first]);
  assert.equal(submission(account.state, worker, "shared").value.status, "cancelled");
  assert.equal(submission(account.state, orchestrator, "shared").value.status, "queued");
});

test("a question dismissed after a gap ends the published turn without a ready event", () => {
  const account = Account.team();
  const { worker } = account;
  account.prompt(worker, "m", "turn");
  const { key } = account.delivery();
  const turn = account.tell(worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.offline();
  account.online();
  account.tell(worker, { type: "blocked", record: null, on: "permission" });
  account.tell(worker, { type: "unblocked", record: null });
  // onod never published a new working ID while the question was open.
  account.hears(worker, "fresh", { ...completed("fresh"), outcome: "unknown" });
  const session = account.state.sessions.get(worker);
  assert.equal(session.activeTurn, null);
  assert.equal(sessionStatus(session), "idle");
  assert.equal(submission(account.state, worker, "m").value.outcome, "unknown");
  assert.ok(account.run("agents_cancel", { agentId: worker }));
  assert.deepEqual(account.sent("stop"), []);
});

for (const online of [true, false]) {
  test(`cancelling a late link answers already_over locally (online=${online})`, () => {
    const account = Account.team();
    const { worker } = account;
    account.prompt(worker, "m", "turn");
    const { key } = account.delivery();
    account.answer(key, { type: "delivered" });
    const turn = account.tell(worker, { type: "working" });
    account.tell(worker, completed(turn));
    account.must({ type: "turn_linked", key, turn });
    if (!online) account.offline();
    assert.ok(account.run("agents_cancel", { agentId: worker, submissionId: "m" }), account.refused);
    assert.deepEqual(account.sent("stop"), []);
    assert.deepEqual(cancelled(account.state, worker, "m"), {
      ok: true, value: { status: "stop", stop: { session: worker, turn }, result: "already_over" },
    });
  });
}

test("a delayed link uses only its own end and releases history after the last link", () => {
  const account = Account.team();
  const { worker } = account;
  const read = id => submission(account.state, worker, id).value;
  const send = id => {
    account.prompt(worker, id, "turn");
    const { key } = account.delivery();
    account.answer(key, { type: "delivered" });
    return key;
  };
  account.tell(worker, completed("before"));
  const first = send("one");
  const second = send("two");
  const turn = account.tell(worker, { type: "working" });
  account.hears(worker, "other", { type: "working" });
  account.tell(worker, { ...completed("other"), outcome: "errored" });
  account.ready(worker);
  assert.equal(read("one").outcome, null);
  assert.equal(account.state.endedTurns.get(worker).has("before"), false);
  account.must({ type: "turn_linked", key: first, turn });
  assert.equal(read("one").outcome, "unknown");
  account.must({ type: "turn_linked", key: second, turn: "other" });
  assert.equal(read("two").outcome, "errored");
  assert.equal(account.state.endedTurns.size, 0);
  const third = send("three");
  account.must({ type: "turn_linked", key: third, turn: "open" });
  send("four");
  account.end(worker);
  assert.deepEqual(["one", "two", "three", "four"].map(id => read(id).outcome),
    ["unknown", "errored", "unknown", "unknown"]);
  assert.equal(account.state.endedTurns.size, 0);
});

test("prompt replay compares normalized arguments across handover and keeps the first timestamps", () => {
  const account = Account.team();
  const { orchestrator: agentId, worker, projectId } = account;
  const args = { agentId, requestId: "one", text: "x".repeat(100_000) };
  assert.ok(account.run("agents_prompt", args));
  const { submission: first, duplicate } = account.response;
  assert.equal(duplicate, false);
  assert.equal(first.createdAt, first.updatedAt);
  account.promote(projectId, worker);
  assert.ok(account.run("agents_prompt", { ...args, delivery: "followUp" }));
  assert.deepEqual(account.response, { submission: first, duplicate: true, waitsBehind: null });
  assert.equal(account.state.mailbox.length, 1);
  for (const change of [{ delivery: "turn" }, { text: "different" }]) {
    assert.equal(account.run("agents_prompt", { ...args, ...change }), false);
    assert.equal(account.refused, "idempotencyConflict");
  }
  account.ready(worker);
  const { key } = account.delivery();
  account.answer(key, { type: "delivered" });
  const stored = account.state.submissions.get(key.message);
  assert.equal(stored.digest.length, 64);
  assert.equal(JSON.stringify(stored).includes(args.text), false);
  assert.equal(stored.createdAt, first.createdAt);
  assert.ok(stored.updatedAt > first.updatedAt);
});

test("create replay detects changes and refuses an erased session deterministically", () => {
  const account = Account.team();
  const args = { idempotencyKey: "one", harness: "claude", workspace: "file://h/w", prompt: "go" };
  assert.ok(account.run("agents_create", args));
  const { session, created } = account.response;
  assert.ok(created && session.createdAt > 0);
  const [{ request }] = account.sent("host_command");
  account.must({ type: "host_result", request, session: session.id, result: { type: "ok" } });
  assert.ok(account.run("agents_create", args));
  assert.deepEqual(account.response, { session, created: false });
  assert.equal(account.run("agents_create", { ...args, prompt: "stop" }), false);
  assert.equal(account.refused, "idempotencyConflict");
  account.end(session.id);
  account.run("agents_delete", { agentId: session.id, mode: "erase" });
  assert.equal(account.run("agents_create", args), false);
  assert.equal(account.refused, "not_found");
  assert.deepEqual(account.effects, []);
});

test("supervision reports insertion, replacement and actual removal by pair", () => {
  const account = Account.team();
  const pair = { supervisor: account.worker, worker: account.orchestrator };
  account.run("agents_supervise", pair);
  const { supervision: first, created } = account.response;
  assert.equal(created, true);
  assert.equal(first.createdAt, first.updatedAt);
  account.run("agents_supervise", { ...pair, once: true });
  const { supervision } = account.response;
  assert.equal(account.response.created, false);
  assert.equal(supervision.createdAt, first.createdAt);
  assert.ok(supervision.updatedAt > first.updatedAt);
  for (const removed of [true, false]) {
    assert.ok(account.run("agents_unsupervise", pair));
    assert.deepEqual(account.response, { removed });
  }
});
