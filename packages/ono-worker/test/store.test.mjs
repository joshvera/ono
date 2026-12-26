// The shipped Store over a real SQLite database, fed by the shipped ono-otp.
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { inspect } from "node:util";
import { empty, transition } from "ono-otp/transition";
import { Account, completed } from "../../ono-otp/test/helpers.mjs";
import { Machine } from "../src/machine.ts";
import { decode, encode, Store } from "../src/store.ts";

/** Durable Object storage as far as Store uses it. test/restart.test.mjs has the real one. */
class Storage {
  db = new DatabaseSync(":memory:");
  alarm = null;
  writes = 0;
  failAt = Infinity;
  sql = { exec: (query, ...params) => {
    if (/^\s*CREATE/.test(query)) {
      this.db.exec(query);
      return [];
    }
    if (/^INSERT/.test(query) && ++this.writes >= this.failAt) throw new Error("disk full");
    const rows = this.db.prepare(query).all(...params);
    return Object.assign(rows, { toArray: () => rows });
  } };
  transactionSync(work) {
    const { alarm } = this;
    this.db.exec("BEGIN");
    try {
      work();
      this.db.exec("COMMIT");
    } catch (error) {
      this.db.exec("ROLLBACK");
      this.alarm = alarm;
      throw error;
    }
  }
  setAlarm(at) { this.alarm = at; }
}

/** Shows order, null keys and undefined fields, which deepEqual on a Map does not. */
const shown = state => inspect(state, { depth: Infinity, maxArrayLength: null, maxStringLength: null, breakLength: 120 });
const same = (actual, expected) => {
  assert.deepStrictEqual(actual, expected);
  assert.equal(shown(actual), shown(expected));
};
const NO_ALARM = { fired: false, asked: [] };
/** For tests whose alarms are small numbers. */
const stopClock = (t, now = 0) => t.mock.timers.enable({ apis: ["Date"], now });

/** Commits every state and reads all of it back with a new Store. */
function persisted(account) {
  const storage = new Storage();
  const store = new Store(storage);
  store.commit(empty, account.state, NO_ALARM);
  const send = account.send.bind(account);
  account.send = input => {
    const before = account.state;
    const isDone = send(input);
    store.commit(before, account.state, NO_ALARM);
    same(new Store(storage).load(), account.state);
    return isDone;
  };
  return storage;
}

test("a new account starts empty", () => {
  same(new Store(new Storage()).load(), empty);
});

test("every field of a busy account is read back as it was, after every input", () => {
  const account = Account.team();
  const storage = persisted(account);
  const machine = new Machine(new Store(storage));
  const record = machine.issue(account.worker, "turn", "request", "completed");
  assert.ok(record);
  account.state = machine.state;
  same(new Store(storage).load(), account.state);
  const { projectId, orchestrator, worker } = account;
  const other = account.open(projectId);
  const seen = new Set();
  const note = () => {
    for (const [field, value] of Object.entries(account.state)) {
      if ((value.size ?? value.length ?? value) > 0) seen.add(field);
    }
  };
  const send = account.send;
  account.send = input => {
    const isDone = send(input);
    note();
    return isDone;
  };

  // An attempt with a link and an outcome that waits out a handover.
  account.ready(orchestrator);
  account.prompt(orchestrator, "linked");
  const { key } = account.state.inFlight.at(-1);
  account.promote(projectId, other);
  const turn = account.tell(orchestrator, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  assert.equal(account.state.inFlight.find(pending => pending.key.attempt === key.attempt).turn, turn);
  account.tell(orchestrator, completed(turn));

  // A block on the main record has null as its key, next to one with a name.
  account.tell(worker, { type: "working" });
  account.tell(worker, { type: "blocked", on: "permission", record: null });
  account.tell(worker, { type: "blocked", on: "review", record: "sub/1" });
  assert.deepEqual([...account.state.sessions.get(worker).blocks.keys()], [null, "sub/1"]);

  // A turn that ends before anyone links it.
  account.ready(worker);
  account.prompt(worker, "short");
  const short = account.state.inFlight.at(-1).key;
  const early = account.tell(worker, { type: "working" });
  account.tell(worker, { type: "turn_ended", turn: early, outcome: "errored", subagents: 2, asked: true });
  assert.equal(account.state.endedTurns.get(worker).get(early), "errored");
  assert.equal(account.state.sessions.get(worker).awaitingSubagents.get(early), 2);
  assert.equal(account.state.sessions.get(worker).unexplained.turn, early);
  account.tell(worker, { type: "failure_explained", turn: early, cause: { type: "usage_limit", resets_at: 1_798_138_528 } });

  // An unresolved delivery, its settle, a dirty tab, a hold and a clear.
  account.must({ type: "unresolved", key: short });
  account.must({ type: "settle", settle: { ...short, action: "resend" } });
  account.must({ type: "tab_hold", state: "dirty", key: { session: worker, attempt: short.attempt } });
  account.must({ type: "tab_hold", state: "held", key: { session: worker, hold: "h1" } });
  account.must({ type: "clear", clear: { session: worker, attempt: short.attempt, hold: "h1" } });
  account.tell(other, { type: "working" });
  account.run("agents_cancel", { agentId: other });

  // A confirmed erase that waits for the end, and mail that nobody is left to get.
  const loose = account.open(null);
  account.prompt(loose, "for nobody");
  account.run("agents_delete", { agentId: loose, mode: "erase" });
  const [{ request }] = account.sent("host_command");
  account.must({ type: "host_result", request, session: loose, result: { type: "ok" } });
  assert.equal(account.state.pendingHostCommands.get(request).confirmed, true);
  account.end(loose);

  // A clear that failed, and a composer with a draft in it.
  account.must({ type: "clear_failed", key: account.state.pendingClears[0] });
  account.must({ type: "composer_refusal", session: worker, refused: true });

  const lost = account.open(null);
  account.ready(lost);
  account.prompt(lost, "unconfirmed");
  account.must({ type: "unresolved", key: account.state.inFlight.at(-1).key });

  // A wake that was given up on, and then one that is told of a failure.
  const boss = account.open(null);
  const failing = account.open(null);
  account.run("agents_supervise", { worker: failing, supervisor: boss });
  account.tell(failing, { ...completed("one"), outcome: "errored" });
  account.ready(boss);
  account.must({ type: "unresolved", key: account.delivery().key });
  account.ready(boss);
  account.answer(account.delivery().key, { type: "delivered" });

  // A prompt behind a turn, of which the orchestrator has read.
  const queueing = account.project("Queueing");
  const [lead, busy] = [account.open(queueing), account.open(queueing)];
  account.promote(queueing, lead);
  account.tell(busy, { type: "working" });
  account.prompt(busy, "behind");
  account.pass(20);
  account.ready(lead);
  account.answer(account.state.inFlight.find(pending => pending.key.session === lead).key, { type: "delivered" });
  assert.equal(account.state.toldWaits.size, 1);

  account.run("projects_timer_set", { projectId, name: "ci", minutes: 1, note: "look" });

  // Agents that a person started, one of them adopted.
  account.must({ type: "connection", host: { id: "h", online: true, features: ["effort", "names", "adopt"] } });
  account.must({ type: "found", host: "h", agents: ["s", "t"].map(session => ({ session, harness: "pi", workspace: null, label: null })) });
  account.run("agents_adopt", { host: "h", agentId: "s" });
  assert.deepEqual(Object.keys(empty).filter(field => !seen.has(field)), [], "fields this test never filled");
});

test("a session stored before it had a request, a count of renames or an adoption reads as one without", () => {
  const account = Account.team();
  const storage = persisted(account);
  const old = structuredClone(account.state.sessions.get(account.worker));
  delete old.requested;
  delete old.renamesTaken;
  delete old.adoption;
  storage.db.prepare("UPDATE entries SET value = ? WHERE field = 'sessions' AND key = ?").run(encode(old), account.worker);
  const loaded = new Store(storage).load();
  assert.deepEqual(loaded.sessions.get(account.worker), { ...old, requested: { model: null, effort: null }, renamesTaken: 0, adoption: null });
  same([...loaded.sessions.keys()], [...account.state.sessions.keys()]);
});

test("a project stored before it had instructions for a role goes on as it was, and can get some", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  account.run("projects_update", { projectId, instructions: "Keep builds green." });
  const storage = persisted(account);
  const { value } = storage.db.prepare("SELECT value FROM entries WHERE field = 'projects' AND key = ?").get(projectId);
  assert.doesNotMatch(value, /orchestratorInstructions|workerInstructions/);
  account.state = new Store(storage).load();
  const told = id => account.state.sessions.get(id).assignment.instructions;
  account.run("projects_orchestrate", { projectId, session: worker });
  assert.deepEqual([told(orchestrator), told(worker)], ["Keep builds green.", "Keep builds green."]);
  account.run("projects_update", { projectId, orchestratorInstructions: "Merge." });
  assert.deepEqual(account.sent("assign").map(({ session }) => session), [worker]);
  assert.match(told(worker), /^Keep builds green\.\n\n.*orchestrator only:\nMerge\.$/);
  assert.equal(told(orchestrator), "Keep builds green.");
});

test("a prompt that was stuck before there was a clock for it is reported after a deploy, and its clock survives the next", () => {
  const account = Account.team();
  const { worker, orchestrator } = account;
  const storage = persisted(account);
  account.must({ type: "composer_refusal", session: worker, refused: true });
  account.prompt(worker, "old");
  account.pass(4);
  // As the version before this one has left it.
  storage.db.exec("DELETE FROM entries WHERE field = 'stuck'");
  account.state = new Store(storage).load();
  assert.deepEqual([account.state.stuck.size, account.state.mailbox.length], [0, 1]);
  // Every deploy closes the connections.
  account.offline();
  account.online();
  const since = account.clock;
  const restarted = () => { account.state = new Store(storage).load(); };
  const clock = () => [...account.state.stuck.values()].map(entry => [entry.cause, entry.since]);
  account.pass(2);
  assert.deepEqual(account.state.mailbox.map(({ source }) => source.type), ["prompt"], "nothing is told at once");
  restarted();
  assert.equal(clock()[0][0], "composer");
  assert.ok(clock()[0][1] <= since && clock()[0][1] >= since - 1000);
  account.pass(3);
  restarted();
  account.ready(orchestrator);
  assert.match(account.given.at(-1), /prompt old has been stuck for 5 minutes/);
  account.answer(account.delivery().key, { type: "delivered" });
  restarted();
  account.pass(100);
  assert.deepEqual(account.state.mailbox.map(({ source }) => source.type), ["prompt"], "it is told once");
});

test("the copy that the rename to orchestrator kept is dropped, and nothing else", () => {
  const account = Account.team();
  const storage = persisted(account);
  storage.db.exec("CREATE TABLE entries_before_rename (position INTEGER PRIMARY KEY, value TEXT NOT NULL)");
  same(new Store(storage).load(), account.state);
  const tables = storage.db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").all();
  assert.deepEqual(tables.map(({ name }) => name), ["entries", "meta"]);
});

test("lists shrink from the front and maps keep their order", () => {
  const account = Account.team();
  persisted(account);
  for (const id of ["a", "b", "c"]) account.prompt(account.worker, id);
  account.run("agents_cancel", { agentId: account.worker, submissionId: "a" });
  account.prompt(account.worker, "d", "interrupt");
  assert.deepEqual(account.state.mailbox.map(({ text }) => text), ["d", "b", "c"]);
});

test("a map entry that is removed and added again in one step moves to the end", () => {
  const storage = new Storage();
  const store = new Store(storage);
  const host = id => [id, { id, online: true }];
  const before = { ...empty, hosts: new Map([host("a"), host("b"), host("c")]) };
  const after = { ...empty, hosts: new Map([host("b"), host("c"), host("a")]) };
  store.commit(empty, before, NO_ALARM);
  store.commit(before, after, NO_ALARM);
  same(new Store(storage).load(), after);
});

test("a write that fails half way changes nothing, the alarm included", t => {
  stopClock(t);
  const account = Account.team();
  const storage = persisted(account);
  const store = new Store(storage);
  store.commit(account.state, account.state, { fired: false, asked: [500] });
  const before = account.state;
  account.send = Account.prototype.send;
  account.prompt(account.worker, "x");
  storage.writes = 0;
  storage.failAt = 2;
  assert.throws(() => store.commit(before, account.state, { fired: false, asked: [100] }), /disk full/);
  same(new Store(storage).load(), before);
  assert.equal(storage.alarm, 500);
  storage.failAt = Infinity;
  store.commit(before, account.state, { fired: false, asked: [100] });
  same(new Store(storage).load(), account.state);
  assert.equal(storage.alarm, 100);
});

test("an alarm that is overdue is set again, since the runtime may have given up on it", t => {
  stopClock(t);
  const storage = new Storage();
  const store = new Store(storage);
  store.commit(empty, empty, { fired: false, asked: [300] });
  storage.alarm = null;
  t.mock.timers.setTime(299);
  store.commit(empty, empty, NO_ALARM);
  assert.equal(storage.alarm, null, "it is not due, so it is taken to be there");
  t.mock.timers.setTime(400);
  store.commit(empty, empty, { fired: false, asked: [5_000] });
  assert.equal(storage.alarm, 400, "a time that has passed is not asked for");
  storage.alarm = null;
  new Store(storage).commit(empty, empty, NO_ALARM);
  assert.equal(storage.alarm, 400, "also by a new Store");
});

test("the earliest alarm is kept, also by a new Store, until it fires", t => {
  stopClock(t);
  const storage = new Storage();
  const commit = (store, alarm) => {
    store.commit(empty, empty, alarm);
    return storage.alarm;
  };
  const store = new Store(storage);
  assert.equal(commit(store, { fired: false, asked: [300] }), 300);
  assert.equal(commit(store, { fired: false, asked: [400] }), 300);
  assert.equal(commit(new Store(storage), { fired: false, asked: [400] }), 300);
  assert.equal(commit(store, { fired: false, asked: [200, 250] }), 200);
  assert.equal(commit(store, { fired: true, asked: [900] }), 900);
  // Used up, and none asked for: a later one must not be measured against it.
  store.commit(empty, empty, { fired: true, asked: [] });
  assert.equal(commit(store, { fired: false, asked: [5_000] }), 5_000);
});

test("only what changed is written", () => {
  const account = Account.team();
  const storage = persisted(account);
  for (let n = 0; n < 20; n++) account.prompt(account.worker, `m${n}`);
  storage.writes = 0;
  account.run("agents_update", { agentId: account.worker, name: "new" });
  assert.equal(storage.writes, 1);
});

test("maps and sets survive at any depth", () => {
  const value = new Map([["a", { inner: new Map([[null, new Set([1, "2"])]]), list: [new Map()] }]]);
  same(decode(encode(value)), value);
});

test("receipt limits count bytes, and the one-day alarm survives restart", () => {
  const storage = new Storage();
  const machine = new Machine(new Store(storage));
  assert.equal(machine.issue("worker", "turn", "é".repeat(256), "completed"), undefined);
  const record = machine.issue("worker", "turn", "request", "completed");
  assert.ok(record);
  const restored = new Store(storage).load();
  assert.equal(restored.records.get(record).expiresAt, storage.alarm);
  const after = now => transition(restored, { type: "alarm" }, { now, inputId: "tick", mailboxLimit: 50 });
  assert.equal(after(storage.alarm - 1).value.state.records.size, 1);
  assert.equal(after(storage.alarm).value.state.records.size, 0);
});

test("an unresolved signal from before there were wakes is stored as one, and only once", () => {
  const account = Account.team();
  account.tell(account.worker, completed("one"));
  const [mail] = account.state.mailbox;
  const key = { message: mail.message, session: account.orchestrator, attempt: "old" };
  const old = { ...account.state, mailbox: [], unresolved: [{ mail, key, startedAt: 1, turn: null, outcome: null }] };
  const storage = new Storage();
  new Store(storage).commit(empty, old, NO_ALARM);
  const loaded = new Store(storage).load();
  assert.deepEqual(loaded.unresolved[0].mail.source, { type: "wake", events: ["ev1"], workers: [account.worker] });
  assert.deepEqual(loaded.mailbox.map(({ message }) => message), [mail.message]);
  storage.writes = 0;
  same(new Store(storage).load(), loaded);
  assert.equal(storage.writes, 0);
});
