// RFD 0008: why a turn failed. What specs/failure-causes.spock cannot state is here: words, several supervisors, folding and old states.
import assert from "node:assert/strict";
import { test } from "node:test";
import { Account, completed, DAY } from "./helpers.mjs";

const MINUTE = 60_000;
const auth = { type: "auth" };
const overloaded = { type: "overloaded" };
const connection = { type: "connection" };
const other = { type: "other" };
const limit = resets_at => ({ type: "usage_limit", ...(resets_at !== undefined && { resets_at }) });
/** 18:55:28, which is told as 18:56. */
const RESET = Date.UTC(2026, 11, 24, 18, 55, 28) / 1000;

const failed = (turn, cause) => ({ ...completed(turn), outcome: "errored", ...(cause && { cause }) });
const explained = (turn, cause) => ({ type: "failure_explained", turn, cause });

function team() {
  const a = Account.team();
  return Object.assign(a, {
    turn: n => `${a.worker}:${n}`,
    fails: (n, cause) => a.tell(a.worker, failed(`${a.worker}:${n}`, cause)),
    explains: (n, cause) => a.tell(a.worker, explained(`${a.worker}:${n}`, cause)),
  });
}
/** What this session is sent now that its tab is ready, without the line that names the worker. Null if that is nothing. */
function wake(a, session = a.orchestrator) {
  a.ready(session);
  if (!a.sent("deliver").length) return null;
  const { key, text } = a.delivery();
  return { key, lines: text.split("\n").slice(1) };
}
const confirm = (a, { key }) => a.answer(key, { type: "delivered" });
/** Sends a wake, has it confirmed and returns its lines. */
function told(a, session) {
  const sent = wake(a, session);
  if (!sent) return null;
  confirm(a, sent);
  return sent.lines;
}
const failures = a => a.state.mailbox.filter(({ source }) => source.kind === "failed");
const watch = (a, args = {}) => {
  const supervisor = a.open(a.projectId);
  a.command({ name: "agents_supervise", args: { worker: a.worker, supervisor, ...args } });
  return supervisor;
};

// ─── Words ───────────────────────────────────────────────────────────────────

test("a failure is told with its cause, in ono-sendai's words", () => {
  const cases = [
    [limit(RESET), "turn 4 failed: usage limit, resets 2026-12-24T18:56Z"],
    [limit(RESET + 32), "turn 4 failed: usage limit, resets 2026-12-24T18:56Z"],
    [limit(), "turn 4 failed: usage limit"],
    [auth, "turn 4 failed: the provider rejected the login"],
    [overloaded, "turn 4 failed: provider overloaded or rate limited"],
    [connection, "turn 4 failed: no connection to the provider"],
    [other, "turn 4 failed with an error"],
    [undefined, "turn 4 failed with an error"],
  ];
  for (const [cause, line] of cases) {
    const a = team();
    a.fails(4, cause);
    assert.deepEqual(told(a), [line]);
  }
});

test("a cause that comes after the wake is told in another one, and other is not", () => {
  const cases = [
    [limit(RESET), ["turn 4 failed because of a usage limit, resets 2026-12-24T18:56Z"]],
    [auth, ["turn 4 failed because the provider rejected the login"]],
    [overloaded, ["turn 4 failed because the provider is overloaded or rate limited"]],
    [connection, ["turn 4 failed because there was no connection to the provider"]],
    [other, null],
  ];
  for (const [cause, lines] of cases) {
    const a = team();
    a.fails(4);
    assert.deepEqual(told(a), ["turn 4 failed with an error"]);
    assert.equal(a.state.mailbox.length, 0);
    a.explains(4, cause);
    assert.deepEqual(told(a), lines);
    assert.equal(told(a), null);
  }
});

test("a prompted failure keeps its request, though its origin is gone when the cause comes", () => {
  for (const isTold of [false, true]) {
    const a = team();
    a.prompt(a.worker, "req-7");
    a.ready(a.worker);
    const { key } = a.delivery();
    const turn = a.tell(a.worker, { type: "working" });
    a.answer(key, { type: "delivered" });
    a.must({ type: "turn_linked", key, turn });
    a.tell(a.worker, failed(turn));
    assert.equal(a.state.origins.size, 0);
    if (isTold) assert.deepEqual(told(a), [`turn ${turn} failed with an error for req-7`]);
    a.tell(a.worker, explained(turn, limit()));
    assert.deepEqual(told(a), [isTold ? `turn ${turn} failed for req-7 because of a usage limit` : `turn ${turn} failed for req-7: usage limit`]);
  }
});

// ─── Who is told ─────────────────────────────────────────────────────────────

test("each supervisor hears of a cause", () => {
  const untold = team();
  const both = [untold.orchestrator, watch(untold)];
  untold.fails(4);
  untold.explains(4, limit());
  for (const reader of both) assert.deepEqual(told(untold, reader), ["turn 4 failed: usage limit"]);

  const a = team();
  const named = watch(a);
  a.fails(4);
  assert.deepEqual(told(a), ["turn 4 failed with an error"]);
  // A wake has named the event of the failure, so the signal for the other is left alone as well. It is one wake all the same.
  a.explains(4, limit());
  assert.deepEqual(told(a), ["turn 4 failed because of a usage limit"]);
  assert.deepEqual(told(a, named), ["turn 4 failed with an error", "turn 4 failed because of a usage limit"]);
  assert.equal(failures(a).length, 0);
});

test("who supervises only since the failure hears of its cause", () => {
  const a = team();
  a.fails(4);
  const named = watch(a);
  a.explains(4, auth);
  assert.deepEqual(told(a), ["turn 4 failed: the provider rejected the login"]);
  assert.deepEqual(told(a, named), ["turn 4 failed because the provider rejected the login"]);
});

test("a signal whose failure any wake has named keeps its words, and the cause comes along", () => {
  const a = team();
  const named = watch(a);
  a.fails(4);
  const open = wake(a);
  a.explains(4, limit());
  assert.deepEqual(open.lines, ["turn 4 failed with an error"]);
  assert.deepEqual(told(a, named), ["turn 4 failed with an error", "turn 4 failed because of a usage limit"]);
  // The answer settles only what was typed.
  confirm(a, open);
  assert.deepEqual(told(a), ["turn 4 failed because of a usage limit"]);
  assert.equal(failures(a).length, 0);
});

test("a wake that was given up on, or that a person decides about, keeps its words too", () => {
  for (const tries of [1, 2]) {
    const a = team();
    a.fails(4);
    for (let left = tries; left > 0; left--) a.must({ type: "unresolved", key: wake(a).key });
    assert.equal(a.state.unresolved.length, tries - 1);
    a.explains(4, auth);
    assert.deepEqual(failures(a).map(({ source }) => source.lines[0].detail),
      ["turn 4 failed with an error", "turn 4 failed because the provider rejected the login"]);
  }
});

test("a reader with two supervisions is told once", () => {
  for (const isTold of [false, true]) {
    const a = team();
    a.command({ name: "agents_supervise", args: { worker: a.worker, supervisor: a.orchestrator } });
    a.fails(4);
    if (isTold) assert.deepEqual(told(a), ["turn 4 failed with an error"]);
    a.explains(4, auth);
    assert.deepEqual(told(a), [isTold ? "turn 4 failed because the provider rejected the login" : "turn 4 failed: the provider rejected the login"]);
    assert.equal(told(a), null);
  }
});

test("who does not hear of failures does not hear of their causes", () => {
  const a = team();
  const named = watch(a, { on: ["completed", "blocked"] });
  a.fails(4);
  told(a);
  a.explains(4, auth);
  assert.deepEqual(failures(a).map(({ target }) => target), [{ orchestratorOf: a.projectId }]);
  assert.equal(told(a, named), null);
});

test("a cause waits for the next holder of a vacant role", () => {
  const a = team();
  a.fails(4);
  told(a);
  a.command({ name: "projects_move", args: { sessions: [a.orchestrator], projectId: null } });
  a.explains(4, auth);
  const next = a.open(a.projectId);
  a.promote(a.projectId, next);
  assert.deepEqual(told(a, next), ["turn 4 failed because the provider rejected the login"]);
});

test("a failure that waits for a vacant role gets its cause in place, and no second signal", () => {
  const a = team();
  a.command({ name: "projects_move", args: { sessions: [a.orchestrator], projectId: null } });
  a.fails(4);
  a.explains(4, auth);
  assert.deepEqual(failures(a).map(({ source }) => source.lines.map(({ detail }) => detail)),
    [["turn 4 failed: the provider rejected the login"]]);
});

test("a failure that waits for the vacant role after its supervisor has ended gets no second signal", () => {
  const a = team();
  const named = watch(a);
  a.command({ name: "agents_unsupervise", args: { worker: a.worker, supervisor: a.orchestrator } });
  a.command({ name: "projects_move", args: { sessions: [a.orchestrator], projectId: null } });
  a.fails(4);
  a.tell(named, { type: "ended", reason: "normal", stranded: false, evidence: null });
  assert.deepEqual(failures(a).map(({ target }) => target), [{ orchestratorOf: a.projectId }]);
  a.explains(4, auth);
  assert.deepEqual(failures(a).map(({ source }) => source.lines.map(({ detail }) => detail)),
    [["turn 4 failed: the provider rejected the login"]]);
});

test("a late cause uses up no superviseOnce", () => {
  const a = team();
  const named = watch(a, { once: true });
  a.fails(4);
  told(a, named);
  a.explains(4, auth);
  assert.deepEqual(told(a, named), ["turn 4 failed because the provider rejected the login"]);
  a.tell(a.worker, completed(a.turn(5)));
  assert.deepEqual(told(a, named), ["turn 5 completed"]);
});

// ─── Which turn ──────────────────────────────────────────────────────────────

test("a cause for any but the last failure without one is only acknowledged", () => {
  const cases = {
    "one that has a cause": a => a.fails(4, limit()),
    "one that was explained": a => {
      a.fails(4);
      a.explains(4, limit());
    },
    "one that completed": a => a.tell(a.worker, completed(a.turn(4))),
    "one that was interrupted": a => a.tell(a.worker, { ...completed(a.turn(4)), outcome: "interrupted" }),
    "one before another failure": a => {
      a.fails(4);
      a.fails(5);
    },
    "one before a turn that has begun": a => {
      a.fails(4);
      a.tell(a.worker, { type: "working" });
    },
    "one that nobody knows": () => {},
  };
  for (const [name, before] of Object.entries(cases)) {
    const a = team();
    before(a);
    const { mailbox, sessions } = a.state;
    const id = a.explains(4, auth);
    assert.deepEqual(a.sent("ack_event"), [{ type: "ack_event", session: a.worker, id }], name);
    assert.deepEqual(a.state.mailbox, mailbox, name);
    const { sequence, ...rest } = a.state.sessions.get(a.worker);
    const { sequence: old, ...unchanged } = sessions.get(a.worker);
    assert.deepEqual([sequence, rest], [old + 1, unchanged], name);
  }
});

test("a cause is no sign of life, and does not make a session ready", () => {
  const a = team();
  a.fails(4);
  a.explains(4, auth);
  const { ready, silence, activeTurn } = a.state.sessions.get(a.worker);
  assert.deepEqual({ ready, silence, activeTurn }, { ready: false, silence: null, activeTurn: null });
  const { lastTurn, sequence } = a.state.sessions.get(a.worker);
  assert.equal(lastTurn, sequence - 1);
});

// ─── The hold ────────────────────────────────────────────────────────────────

/** The reader was told of the first failure, with this cause. */
function toldOf(cause) {
  const a = team();
  a.fails(1, cause);
  assert.equal(told(a).length, 1);
  return a;
}

test("only a kind of cause that the reader has not been told ends the hold", () => {
  const cases = [
    [connection, connection, false],
    [connection, overloaded, true],
    [connection, undefined, false],
    [connection, other, true],
    [undefined, undefined, false],
    [undefined, other, false],
    [undefined, auth, true],
    [other, auth, true],
    [limit(RESET), limit(RESET + 7 * 86_400), false],
    [limit(RESET), limit(), false],
  ];
  for (const [first, second, wakes] of cases) {
    const a = toldOf(first);
    a.fails(2, second);
    assert.equal(wake(a) !== null, wakes, JSON.stringify([first, second]));
  }
});

test("causes that take turns wake the reader once for each kind", () => {
  const a = toldOf(connection);
  const wakes = [];
  for (let turn = 2; turn <= 13; turn++) {
    a.fails(turn, [overloaded, connection, limit(), other][turn % 4]);
    const lines = told(a);
    if (lines) wakes.push(turn);
  }
  assert.deepEqual(wakes, [2, 3, 4]);
});

test("a folded signal names every cause, and one in the middle can end the hold", () => {
  const quiet = toldOf(connection);
  for (const turn of [5, 6, 7]) quiet.fails(turn, connection);
  assert.equal(wake(quiet), null);

  const a = toldOf(connection);
  // Its tab is busy, so nothing is sent in between.
  a.fails(5, connection);
  a.fails(6, limit(RESET));
  a.fails(7, connection);
  assert.equal(failures(a).length, 1);
  assert.deepEqual(told(a),
    ["3 turns failed, from turn 5 to turn 7: no connection to the provider; usage limit, resets 2026-12-24T18:56Z"]);
});

test("three held failures with three causes are told in one line that names all three", () => {
  const a = toldOf(undefined);
  a.fails(2, auth);
  a.fails(3, overloaded);
  a.fails(4, connection);
  assert.deepEqual(told(a), ["3 turns failed, from turn 2 to turn 4: the provider rejected the login; "
    + "provider overloaded or rate limited; no connection to the provider"]);
});

test("a folded signal has the latest time of a usage limit, and takes a late cause", () => {
  const a = toldOf(limit(RESET));
  a.fails(2, limit(RESET));
  a.fails(3, limit(RESET + 3_600));
  a.fails(4);
  assert.equal(wake(a), null);
  a.explains(4, auth);
  assert.equal(failures(a).length, 1);
  assert.deepEqual(told(a),
    ["3 turns failed, from turn 2 to turn 4: usage limit, resets 2026-12-24T19:56Z; the provider rejected the login"]);
});

test("a late cause is held like a repeat, is not counted, and is told when the window ends", () => {
  const a = toldOf(limit());
  a.fails(2);
  a.fails(3, auth);
  assert.deepEqual(told(a), ["2 turns failed, from turn 2 to turn 3: the provider rejected the login"]);
  a.fails(4, connection);
  a.fails(5);
  const lines = told(a);
  assert.deepEqual(lines, ["2 turns failed, from turn 4 to turn 5: no connection to the provider"]);
  a.explains(5, limit());
  assert.equal(wake(a), null);
  a.fails(6, limit());
  a.fails(7, limit());
  assert.equal(wake(a), null);
  assert.deepEqual(failures(a).map(({ source: { run } }) => [run.isLate ?? false, run.repeats]), [[true, 0], [false, 2]]);
  a.clock += 16 * MINUTE;
  a.must({ type: "alarm" });
  assert.deepEqual(told(a), ["turn 5 failed because of a usage limit", "2 turns failed, from turn 6 to turn 7: usage limit"]);
});

test("failures without a known kind are named if others have one, also when that ended the hold", () => {
  for (const isLate of [false, true]) {
    const a = toldOf(connection);
    a.fails(2, connection);
    assert.equal(wake(a), null);
    a.fails(3, isLate ? undefined : other);
    if (isLate) {
      assert.equal(wake(a), null);
      a.explains(3, other);
    }
    assert.deepEqual(told(a), ["2 turns failed, from turn 2 to turn 3: no connection to the provider; another error"]);
    a.fails(4, other);
    assert.equal(wake(a), null);
  }
  const a = toldOf(connection);
  a.fails(2, other);
  a.fails(3, connection);
  a.fails(4, auth);
  assert.deepEqual(told(a), ["3 turns failed, from turn 2 to turn 4: no connection to the provider; the provider rejected the login; another error"]);
});

test("a successor in the role is told every kind", () => {
  const a = toldOf(connection);
  const next = a.open(a.projectId);
  a.promote(a.projectId, next);
  a.fails(2, connection);
  assert.deepEqual(told(a, next), ["turn 2 failed: no connection to the provider"]);
});

test("the time at which a limit resets starts nothing", () => {
  const a = team();
  a.clock = RESET * 1000 - DAY / 2;
  a.fails(1, limit(RESET));
  told(a);
  const { sessions } = a.state;
  a.clock = RESET * 1000 + MINUTE;
  a.must({ type: "alarm" });
  assert.deepEqual(a.sent("deliver"), []);
  assert.equal(a.state.sessions.get(a.worker), sessions.get(a.worker));
});

// ─── States from before ──────────────────────────────────────────────────────

test("after the update an old window holds what says no more than it did", () => {
  for (const [cause, wakes] of [[undefined, false], [other, false], [limit(), true]]) {
    const a = toldOf(undefined);
    a.state = { ...a.state, windows: new Map([...a.state.windows].map(([key, { told: _told, ...old }]) => [key, old])) };
    a.fails(2, cause);
    assert.equal(wake(a) !== null, wakes, JSON.stringify(cause));
  }
});

test("an old window that goes on after the update still counts as told of an error", () => {
  const a = toldOf(undefined);
  a.state = { ...a.state, windows: new Map([...a.state.windows].map(([key, { told: _told, ...old }]) => [key, old])) };
  a.fails(2, auth);
  assert.equal(told(a).length, 1);
  a.fails(3, other);
  assert.equal(wake(a), null);
});

test("a failure from before the update is told, and gets no cause", () => {
  const a = team();
  a.fails(4);
  const { unexplained: _unexplained, ...old } = a.state.sessions.get(a.worker);
  a.state = { ...a.state, sessions: new Map(a.state.sessions).set(a.worker, old) };
  a.explains(4, limit());
  assert.deepEqual(told(a), ["turn 4 failed with an error"]);
});
