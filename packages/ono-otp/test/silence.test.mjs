import assert from "node:assert/strict";
import { test } from "node:test";
import { Account, completed } from "./helpers.mjs";

const silent = account => account.given.filter(text => text.includes("silent"));
const waiting = account => account.state.mailbox.filter(({ source }) => source.kind === "silent");
const told = account => silent(account).length + waiting(account).length;
const reconnect = account => account.must({ type: "connection", host: { id: "h", online: true } });

/** The worker is in a turn. The orchestrator is free to hear of it, unless it is said to be busy. */
function working({ busy = false } = {}) {
  const account = Account.team();
  if (!busy) account.ready(account.orchestrator);
  const turn = account.tell(account.worker, { type: "working" });
  return Object.assign(account, { turn });
}

/** The orchestrator takes what was typed and is free for the next. */
function take(account) {
  account.answer(account.state.inFlight.at(-1).key, { type: "delivered" });
  account.ready(account.orchestrator);
}

test("a worker that has given no event for 30 minutes is reported once", () => {
  const account = working();
  account.pass(29);
  assert.deepEqual(account.given, []);
  account.pass(1);
  assert.deepEqual(account.given, [
    `[Supervision: silent] h:${account.worker}\nnothing heard for 30 minutes in turn ${account.turn} (a long job or a hang)`,
  ]);
  take(account);
  assert.deepEqual(account.state.mailbox, []);
  account.pass(10_000);
  assert.equal(account.given.length, 1);
});

test("the signal names the prompt that the turn took", () => {
  const account = Account.team();
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1");
  const { key } = account.delivery();
  const turn = account.tell(account.worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.pass(30);
  assert.ok(waiting(account)[0].text.includes(`in turn ${turn} for fix-1 (`));
});

const KEEPS = 10;
for (const [name, event, after] of [
  ["a new turn", { type: "working" }, 30],
  ["a rest", { type: "resting", turn: "t" }, 30],
  ["the end of the turn", completed("t"), null],
  ["a tab that is free", { type: "ready" }, null],
  ["a question", { type: "blocked", on: "permission", record: null }, null],
  ["the end of the session", { type: "ended", reason: "normal", stranded: false, evidence: null }, null],
  ["a gap", { type: "gap" }, KEEPS],
  ["the end of an earlier turn's subagents", { type: "subagents_ended", turn: "old", outcome: "finished" }, KEEPS],
  ["an answer to a question that nobody knows", { type: "unblocked", record: "sub/9" }, KEEPS],
]) {
  test(`${name} after 20 minutes: ${after === null ? "nothing is due" : `due ${after} minutes later`}`, () => {
    const account = working({ busy: true });
    account.pass(20);
    account.tick = 0;
    account.tell(account.worker, event);
    if (after === null) {
      account.pass(500);
      assert.equal(told(account), 0);
      return;
    }
    account.pass(after - 1);
    assert.equal(told(account), 0);
    account.pass(1);
    assert.equal(told(account), 1);
  });

  test(`${name} ${after === KEEPS ? "leaves a report where it is" : "withdraws a report that waits"}`, () => {
    const account = working({ busy: true });
    account.pass(30);
    assert.equal(waiting(account).length, 1);
    account.tell(account.worker, event);
    assert.equal(waiting(account).length, after === KEEPS ? 1 : 0);
  });
}

test("the clock begins anew with the answer to the last question, not to the first of two", () => {
  const account = working({ busy: true });
  account.tell(account.worker, { type: "blocked", on: "permission", record: null });
  account.tell(account.worker, { type: "blocked", on: "permission", record: "sub/1" });
  account.pass(100);
  account.tell(account.worker, { type: "unblocked", record: null });
  account.pass(100);
  assert.equal(told(account), 0);
  account.tell(account.worker, { type: "unblocked", record: "sub/1" });
  account.pass(29);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.equal(told(account), 1);
});

test("a report that has only met Busy is not sent again once it is over", () => {
  const account = working();
  account.pass(30);
  const { key } = account.state.inFlight[0];
  account.busy(key, "working");
  account.tell(account.worker, { type: "blocked", on: "permission", record: null });
  assert.deepEqual(account.state.inFlight, []);
  account.tell(account.worker, { type: "unblocked", record: null });
  account.given.length = 0;
  account.ready(account.orchestrator);
  assert.deepEqual(account.given, []);
  // The text may have been typed after all. Its answer matches nothing.
  account.answer(key, { type: "delivered" });
  assert.deepEqual([account.state.inFlight, account.state.unresolved, account.state.past], [[], [], []]);
});

test("an open gate ends the silence, and the next delivery does not bring it back", () => {
  const account = working({ busy: true });
  account.must({ type: "settled", key: { message: "m", session: account.worker, attempt: "a" }, gateOpen: true });
  assert.equal(account.state.sessions.get(account.worker).activeTurn, account.turn);
  account.prompt(account.worker, "next");
  assert.equal(account.sent("deliver").length, 1);
  account.pass(100);
  assert.equal(told(account), 0);
});

test("an open gate withdraws a report that waits, and a shut one does not", () => {
  const account = working({ busy: true });
  account.pass(30);
  const cleared = gateOpen => account.must({ type: "cleared", key: { session: account.worker, attempt: "a" }, gateOpen });
  cleared(false);
  assert.equal(waiting(account).length, 1);
  cleared(true);
  assert.equal(waiting(account).length, 0);
});

// ─── Who hears of it ─────────────────────────────────────────────────────────

test("a reader with two supervisions gets one message, and the alarm rests", () => {
  const account = working();
  account.run("agents_supervise", { supervisor: account.orchestrator, worker: account.worker });
  account.pass(30);
  assert.equal(silent(account).length, 1);
  const { since } = account.state.sessions.get(account.worker).silence;
  assert.deepEqual([...account.state.supervisions.values()].filter(({ worker }) => worker === account.worker)
    .map(({ toldSilence }) => toldSilence), [since, since]);
  take(account);
  account.pass(1_000);
  assert.equal(silent(account).length, 1);
});

test("a second supervisor hears of a silence that has been reported, and the first not again", () => {
  const account = working();
  account.pass(30);
  take(account);
  const second = account.open(account.projectId);
  account.ready(second);
  const watch = () => account.run("agents_supervise", { supervisor: second, worker: account.worker });
  watch();
  account.pass(0);
  assert.equal(silent(account).length, 2);
  assert.equal(account.state.inFlight[0].key.session, second);
  account.answer(account.state.inFlight[0].key, { type: "delivered" });
  account.ready(second);
  // The same link again, which keeps what it was told.
  watch();
  account.pass(100);
  assert.equal(silent(account).length, 2);
});

function watchedByName() {
  const account = working();
  const named = account.open(account.projectId);
  account.run("agents_unsupervise", { supervisor: account.orchestrator, worker: account.worker });
  account.run("agents_supervise", { supervisor: named, worker: account.worker });
  return Object.assign(account, { named });
}

test("a named supervisor that was told and ends leaves the orchestrator to be told, once", () => {
  const account = watchedByName();
  account.ready(account.named);
  account.pass(30);
  assert.equal(silent(account).length, 1);
  account.answer(account.state.inFlight[0].key, { type: "delivered" });
  account.end(account.named);
  account.pass(0);
  assert.equal(silent(account).length, 2);
  assert.equal(account.state.inFlight[0].key.session, account.orchestrator);
  take(account);
  account.pass(1_000);
  assert.equal(silent(account).length, 2);
});

test("a report that moves to the role is not doubled, and the alarm rests", () => {
  const account = watchedByName();
  account.tell(account.orchestrator, { type: "working" });
  account.pass(30);
  assert.equal(waiting(account).length, 1);
  account.end(account.named);
  account.pass(0);
  assert.deepEqual(waiting(account).map(({ target }) => target), [{ orchestratorOf: account.projectId }]);
  account.pass(1_000);
  assert.equal(waiting(account).length, 1);
});

test("the orchestrator of the project that a worker is moved to hears of it", () => {
  const account = working();
  account.pass(30);
  take(account);
  const other = account.project("Other");
  const boss = account.open(other);
  account.promote(other, boss);
  account.ready(boss);
  account.run("projects_move", { sessions: [account.worker], projectId: other });
  account.pass(0);
  assert.equal(account.state.inFlight[0].key.session, boss);
  assert.equal(silent(account).length, 2);
});

test("a silent orchestrator asks for no alarm, and its successor hears of it at once", () => {
  const account = Account.team();
  account.tell(account.orchestrator, { type: "working" });
  account.ready(account.worker);
  assert.equal(account.alarmAt, Infinity);
  account.pass(300);
  account.promote(account.projectId, account.worker);
  account.pass(0);
  assert.equal(silent(account).length, 1);
  assert.equal(account.state.inFlight[0].key.session, account.worker);
});

test("a worker that gets the role does not hear of its own silence", () => {
  const account = working({ busy: true });
  account.pass(30);
  account.promote(account.projectId, account.worker);
  assert.equal(waiting(account).length, 0);
  account.pass(1_000);
  assert.equal(told(account), 0);
});

test("a report that nobody had read is told again if its worker gets the role and loses it", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const next = account.open(projectId);
  account.tell(worker, { type: "working" });
  account.pass(30);
  account.promote(projectId, worker);
  account.pass(10);
  account.promote(projectId, next);
  account.pass(1);
  account.ready(next);
  account.ready(orchestrator);
  assert.equal(account.given.filter(text => text.includes("nothing heard")).length, 1);
  assert.match(account.given[0], /nothing heard for 4\d minutes/);
});

test("a supervisor whose copy was the role's hears of it when that is dropped", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  account.run("agents_supervise", { supervisor: orchestrator, worker });
  account.tell(worker, { type: "working" });
  account.pass(30);
  account.promote(projectId, worker);
  account.pass(1);
  account.ready(orchestrator);
  assert.equal(account.given.filter(text => text.includes("nothing heard")).length, 1);
});

test("a report that was read is not told again after such a handover", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const next = account.open(projectId);
  account.tell(worker, { type: "working" });
  account.pass(30);
  account.ready(orchestrator);
  account.answer(account.state.inFlight[0].key, { type: "delivered" });
  account.promote(projectId, worker);
  account.promote(projectId, next);
  account.pass(60);
  account.ready(next);
  assert.equal(account.given.length, 1);
});

for (const [read, promoted] of [["first", "second"], ["first", "first"]]) {
  test(`the ${read} of two silent workers was read about, and the ${promoted} gets the role and loses it: only the unread one is told`, () => {
    const account = Account.team();
    const { projectId, orchestrator } = account;
    const workers = { first: account.worker, second: account.open(projectId) };
    const next = account.open(projectId);
    account.tell(workers.first, { type: "working" });
    account.pass(10);
    account.tell(workers.second, { type: "working" });
    account.pass(20);
    account.ready(orchestrator);
    account.answer(account.state.inFlight[0].key, { type: "delivered" });
    account.pass(10);
    account.given.length = 0;
    account.promote(projectId, workers[promoted]);
    account.promote(projectId, next);
    account.pass(60);
    account.ready(next);
    assert.equal(account.given.length, 1);
    assert.match(account.given[0], /^\[Supervision: silent\]/);
    assert.ok(account.given[0].includes(workers.second) && !account.given[0].includes(workers.first), account.given[0]);
  });
}

test("a supervision that lists its events gets only those, and silence does not use up one for a single completion", () => {
  const account = working();
  const watch = options => account.run("agents_supervise", { supervisor: account.orchestrator, worker: account.worker, ...options });
  account.run("agents_unsupervise", { supervisor: account.orchestrator, worker: account.worker });
  watch({ on: ["completed"] });
  account.pass(100);
  assert.equal(told(account), 0);
  watch({ on: ["completed", "silent"], once: true });
  account.pass(0);
  assert.equal(silent(account).length, 1);
  assert.equal([...account.state.supervisions.values()].filter(({ worker }) => worker === account.worker).length, 1);
});

test("a wake names a silence after a failure and before a completion", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const [failing, done] = [account.open(projectId), account.open(projectId)];
  account.tell(done, completed("one"));
  account.tell(worker, { type: "working" });
  account.pass(30);
  account.tell(failing, { ...completed("two"), outcome: "errored" });
  account.ready(orchestrator);
  assert.deepEqual(account.delivery().text.split("\n").map(line => line.replace(/ h:.*/, "")),
    ["[Supervision: failed, silent, completed] 3 agents", "- failed", "- silent", "- completed"]);
});

// ─── The connection ──────────────────────────────────────────────────────────

test("nothing is reported while the host is offline, nor in the minute after", () => {
  const account = working({ busy: true });
  account.pass(20);
  account.offline();
  account.pass(60);
  assert.equal(told(account), 0);
  reconnect(account);
  account.pass(0.9);
  assert.equal(told(account), 0);
  account.pass(0.1);
  assert.match(waiting(account)[0].text, /nothing heard for 81 minutes/);
});

test("a connection that breaks often does not hide a hang", () => {
  const account = working({ busy: true });
  for (let n = 0; n < 4; n++) {
    account.pass(10);
    account.offline();
    reconnect(account);
  }
  assert.equal(told(account), 1);
});

test("a turn that ended while the host was offline is not reported", () => {
  const account = working({ busy: true });
  account.offline();
  account.pass(60);
  reconnect(account);
  account.tell(account.worker, completed(account.turn));
  account.pass(100);
  assert.equal(told(account), 0);
});

test("a session from before there was silence gets a clock when its host connects", () => {
  const account = working({ busy: true });
  const { silence: _none, ...old } = account.state.sessions.get(account.worker);
  account.state = { ...account.state, sessions: new Map(account.state.sessions).set(account.worker, old) };
  account.pass(100);
  assert.equal(told(account), 0);
  reconnect(account);
  account.pass(29);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.equal(told(account), 1);
});

test("a silence that is over does not come back with the connection", () => {
  const account = working({ busy: true });
  account.must({ type: "settled", key: { message: "m", session: account.worker, attempt: "a" }, gateOpen: true });
  account.prompt(account.worker, "next");
  account.offline();
  reconnect(account);
  account.pass(100);
  assert.equal(told(account), 0);
});

test("an adopted agent that was working before the answer to its adoption came is watched", () => {
  const account = Account.team();
  account.must({ type: "connection", host: { id: "h", online: true, features: ["adopt"] } });
  account.must({ type: "found", host: "h", agents: [{ session: "s", harness: "pi", workspace: null, label: null }] });
  account.run("agents_adopt", { host: "h", agentId: "s", projectId: account.projectId });
  const [{ request }] = account.sent("host_command");
  account.tell("s", { type: "working" });
  account.must({ type: "host_result", request, session: "s", result: { type: "ok" } });
  account.pass(30);
  assert.equal(told(account), 1);
});

// ─── Writes to the transcript (RFD 0009) ─────────────────────────────────────

const writes = (account, quietSeconds = 0) =>
  account.must({ type: "activity", host: "h", sessions: [{ session: account.worker, quietSeconds }] });
/** It writes every 10 minutes for so long. */
function writesFor(account, minutes) {
  for (let passed = 0; passed < minutes; passed += 10) {
    account.pass(10);
    writes(account);
  }
}
function writing(options) {
  const account = working(options);
  account.tick = 0;
  return account;
}

test("a worker that writes to its transcript is not reported until 3 hours have passed without an event", () => {
  const account = writing();
  writesFor(account, 170);
  account.pass(9);
  assert.deepEqual(silent(account), []);
  account.pass(1);
  assert.deepEqual(account.given, [
    `[Supervision: silent] h:${account.worker}\nstill busy after 180 minutes in turn ${account.turn} (a long job or a loop)`,
  ]);
  take(account);
  writesFor(account, 1_000);
  assert.equal(silent(account).length, 1);
});

test("the limit counts from the last write, and so does the text", () => {
  const account = writing();
  writesFor(account, 60);
  account.pass(29);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.match(silent(account)[0], /\nnothing heard for 30 minutes in turn /);
});

test("a report that comes late counts from the write, and an older one changes nothing", () => {
  const account = writing({ busy: true });
  account.pass(25);
  writes(account, 15 * 60);
  const { sessions } = account.state;
  writes(account, 20 * 60);
  writes(account, 1_000_000);
  assert.equal(account.state.sessions, sessions);
  account.pass(14);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.equal(told(account), 1);
});

test("a worker that writes again after it was reported is not reported again, and a report that waits stays", () => {
  for (const busy of [false, true]) {
    const account = writing({ busy });
    account.pass(30);
    if (!busy) take(account);
    writes(account);
    assert.equal(waiting(account).length, busy ? 1 : 0);
    account.pass(1_000);
    assert.equal(told(account), 1);
  }
});

test("an event begins a new silence, whatever was written before", () => {
  const account = writing({ busy: true });
  writesFor(account, 170);
  account.tell(account.worker, { type: "resting", turn: account.turn });
  assert.equal("written" in account.state.sessions.get(account.worker).silence, false);
  writesFor(account, 170);
  assert.equal(told(account), 0);
  account.pass(10);
  assert.equal(told(account), 1);
});

test("a write does not begin a silence, nor count for the agent of another host", () => {
  const account = writing({ busy: true });
  account.online("other");
  account.pass(20);
  account.must({ type: "activity", host: "other", sessions: [{ session: account.worker, quietSeconds: 0 }] });
  account.must({ type: "activity", host: "h", sessions: [{ session: "nobody", quietSeconds: 0 }] });
  account.pass(10);
  assert.equal(told(account), 1);
  account.tell(account.worker, completed(account.turn));
  writes(account);
  account.pass(1_000);
  assert.equal(account.state.sessions.get(account.worker).silence, null);
  assert.equal(told(account), 0);
});

for (const [limit, text] of [[200, /still busy after 200 minutes/], [null, null]]) {
  test(`with a limit of ${limit}, a worker that writes is ${text ? "reported after that and not after 3 hours" : "never reported"}`, () => {
    const account = writing({ busy: true });
    account.run("projects_update", { projectId: account.projectId, silentAfterMinutes: limit });
    writesFor(account, 190);
    account.pass(9);
    assert.equal(told(account), 0);
    account.pass(1);
    if (text) assert.match(waiting(account)[0].text, text);
    else {
      account.pass(1_000);
      assert.equal(told(account), 0);
    }
  });
}

for (const limit of [180, 240]) {
  test(`with a limit of ${limit}, a worker that writes once and hangs was not busy`, () => {
    const account = writing({ busy: true });
    account.run("projects_update", { projectId: account.projectId, silentAfterMinutes: limit });
    account.pass(1);
    writes(account);
    account.pass(limit - 2);
    assert.equal(told(account), 0);
    account.pass(1);
    assert.ok(waiting(account)[0].text.includes(`nothing heard for ${limit - 1} minutes`));
  });
}

test("a pause that the project allows is no hang when the 3 hours are over", () => {
  const account = writing({ busy: true });
  account.run("projects_update", { projectId: account.projectId, silentAfterMinutes: 60 });
  writesFor(account, 140);
  account.pass(39);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.match(waiting(account)[0].text, /still busy after 180 minutes/);
});

test("a busy turn is named with the prompt that it took", () => {
  const account = Account.team();
  account.ready(account.worker);
  account.prompt(account.worker, "fix-1");
  const { key } = account.delivery();
  const turn = account.tell(account.worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.tick = 0;
  writesFor(account, 180);
  assert.ok(waiting(account)[0].text.includes(`still busy after 180 minutes in turn ${turn} for fix-1 (`));
});

test("after a sleep past the 3 hours, a worker that had stopped writing was not busy", () => {
  const account = writing({ busy: true });
  writesFor(account, 160);
  account.offline();
  account.pass(40);
  reconnect(account);
  account.pass(1);
  assert.match(waiting(account)[0].text, /nothing heard for 41 minutes/);
});

// ─── Deleting, and the limit ─────────────────────────────────────────────────

test("a delete withdraws the report, and one that fails begins a new silence", () => {
  const account = working({ busy: true });
  account.pass(30);
  account.run("agents_delete", { agentId: account.worker, mode: "archive" });
  const [{ request }] = account.sent("host_command");
  assert.equal(waiting(account).length, 0);
  account.pass(100);
  assert.equal(told(account), 0);
  account.must({ type: "host_result", request, session: account.worker, result: { type: "failed", reason: "no" } });
  account.pass(29);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.equal(told(account), 1);
});

test("the limit is the project's, and a new one counts at once", () => {
  const account = working({ busy: true });
  const limit = silentAfterMinutes => account.run("projects_update", { projectId: account.projectId, silentAfterMinutes });
  limit(null);
  account.pass(100);
  assert.equal(told(account), 0);
  limit(200);
  account.pass(90);
  assert.equal(told(account), 0);
  limit(5);
  account.pass(0);
  assert.equal(told(account), 1);
});

test("a worker in no project has 30 minutes", () => {
  const account = Account.team();
  const loose = account.open(null);
  account.run("agents_supervise", { supervisor: account.orchestrator, worker: loose });
  account.tell(loose, { type: "working" });
  account.pass(29);
  assert.equal(told(account), 0);
  account.pass(1);
  assert.equal(told(account), 1);
});
