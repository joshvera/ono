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

  const lost = account.open(null);
  account.ready(lost);
  account.prompt(lost, "unconfirmed");
  account.must({ type: "unresolved", key: account.state.inFlight.at(-1).key });
  assert.deepEqual(Object.keys(empty).filter(field => !seen.has(field)), [], "fields this test never filled");
});

test("a session stored before it had a request reads as one that asked for nothing", () => {
  const account = Account.team();
  const storage = persisted(account);
  const old = structuredClone(account.state.sessions.get(account.worker));
  delete old.requested;
  storage.db.prepare("UPDATE entries SET value = ? WHERE field = 'sessions' AND key = ?").run(encode(old), account.worker);
  const loaded = new Store(storage).load();
  assert.deepEqual(loaded.sessions.get(account.worker), { ...old, requested: { model: null, effort: null } });
  same([...loaded.sessions.keys()], [...account.state.sessions.keys()]);
});

// ─── Rows from before the rename to orchestrator ─────────────────────────────

const dump = (storage, table = "entries") =>
  storage.db.prepare(`SELECT position, field, key, value FROM ${table} ORDER BY position`).all().map(row => ({ ...row }));
const plant = (storage, rows) => {
  const insert = storage.db.prepare("INSERT INTO entries (position, field, key, value) VALUES (?, ?, ?, ?)");
  for (const [position, field, key, value] of rows) insert.run(position, field, key, JSON.stringify(value));
};
/** The tables as the version before the rename left them. */
const before = rows => {
  const storage = new Storage();
  storage.db.exec(`
    CREATE TABLE entries (
      position INTEGER PRIMARY KEY, field TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, UNIQUE (field, key)
    );
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
  `);
  plant(storage, rows);
  return storage;
};

// What a person wrote may contain the old name, also as if it were a field.
const WORDS = 'coordinator {"coordinatorOf":"p"} "role":"coordinator"';
const mailTo = (target, message) => ({ delivery: "followUp", message, target, text: WORDS, createdAt: 1, source:
  { type: "prompt", agentId: "boss", requestId: WORDS, digest: "d" } });
const pendingTo = (target, attempt) => ({ mail: mailTo(target, "m"), key: { message: "m", session: "boss", attempt }, startedAt: 1,
  turn: null, outcome: null });
const sessionWith = (id, role) => ({ id, name: WORDS, requested: { model: null, effort: null },
  assignment: { role, projectId: "p", projectName: WORDS, instructions: WORDS, revision: 4 },
  blocks: { $: "map", of: [[null, { on: "coordinator", eventId: "e" }]] } });
/** Every kind of row that names the role, not in the order of their keys, between rows that do not. */
const rowsWith = ({ holder, role, of }) => [
  [2, "revision", "", 7],
  [3, "projects", "p", { id: "p", name: WORDS, instructions: WORDS, [holder]: { session: "boss" }, vacancyReason: null }],
  [5, "projects", "a", { id: "a", name: "coordinator", instructions: "", [holder]: "vacant", vacancyReason: "crashed" }],
  [6, "sessions", "w", sessionWith("w", "worker")],
  [7, "sessions", "boss", sessionWith("boss", role)],
  [8, "supervisions", "s2", { id: "s2", worker: "w", target: { [of]: "p" }, createdAt: 1, updatedAt: 1 }],
  [9, "supervisions", "s1", { id: "s1", worker: "w", target: { session: "boss" }, createdAt: 1, updatedAt: 1 }],
  [12, "mailbox", "1", mailTo({ [of]: "p" }, "first")],
  [13, "mailbox", "0", mailTo({ session: "w" }, "second")],
  [14, "mailbox", "2", mailTo({ [of]: "a" }, "third")],
  [15, "inFlight", "0", pendingTo({ [of]: "p" }, "in flight")],
  [16, "unresolved", "0", pendingTo({ [of]: "p" }, "unresolved")],
  [17, "retained", "0", { mail: mailTo({ [of]: "p" }, "retained"), expiresAt: 9 }],
  [18, "seenEvents", "coordinator", true],
];
const OLD = rowsWith({ holder: "coordinator", role: "coordinator", of: "coordinatorOf" });
const NEW = rowsWith({ holder: "orchestrator", role: "orchestrator", of: "orchestratorOf" });
const asRows = rows => rows.map(([position, field, key, value]) => ({ position, field, key, value: JSON.stringify(value) }));

test("rows that say coordinator are converted in place, and what people wrote stays", () => {
  const storage = before(OLD);
  const state = new Store(storage).load();
  assert.deepEqual(dump(storage), asRows(NEW));
  assert.deepEqual(state.mailbox.map(({ message }) => message), ["first", "second", "third"]);
  assert.deepEqual([...state.projects.values()].map(({ orchestrator }) => orchestrator), [{ session: "boss" }, "vacant"]);
  assert.equal(state.sessions.get("boss").assignment.role, "orchestrator");
  assert.equal(state.sessions.get("boss").blocks.get(null).on, "coordinator");
  assert.equal(state.projects.get("p").instructions, WORDS);
});

test("the old rows are kept as they were", () => {
  const storage = before(OLD);
  new Store(storage);
  const touched = new Set(["projects", "sessions", "supervisions", "mailbox", "inFlight", "unresolved", "retained"]);
  assert.deepEqual(dump(storage, "entries_before_rename"), asRows(OLD).filter(({ field }) => touched.has(field)));
});

test("rows are converted once: a later start changes neither them nor the copy", () => {
  const storage = before(OLD);
  new Store(storage);
  // No version writes this any more. It shows whether anyone looks.
  storage.db.prepare("DELETE FROM entries WHERE field = 'supervisions'").run();
  plant(storage, OLD.filter(([, field]) => field === "supervisions"));
  const [rows, copy] = [dump(storage), dump(storage, "entries_before_rename")];
  new Store(storage);
  assert.deepEqual(dump(storage), rows);
  assert.deepEqual(dump(storage, "entries_before_rename"), copy);
});

test("a row that cannot be converted leaves everything to the version before, and a later start converts it", () => {
  const damaged = OLD.map(row => row[1] === "retained" ? [...row.slice(0, 3), { expiresAt: 9 }] : row);
  const storage = before(damaged);
  assert.throws(() => new Store(storage), /a stored mail is not an object/);
  assert.deepEqual(dump(storage), asRows(damaged));
  const tables = storage.db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").all();
  assert.deepEqual(tables.map(({ name }) => name), ["entries", "meta"]);
  assert.deepEqual(storage.db.prepare("SELECT key FROM meta").all(), []);

  storage.db.prepare("DELETE FROM entries WHERE field = 'retained'").run();
  plant(storage, OLD.filter(([, field]) => field === "retained"));
  new Store(storage);
  assert.deepEqual(dump(storage), asRows(NEW));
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

test("a write that fails half way changes nothing, the alarm included", () => {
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

test("the earliest alarm is kept, also by a new Store, until it fires", () => {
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
