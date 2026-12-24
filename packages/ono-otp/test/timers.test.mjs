import assert from "node:assert/strict";
import { test } from "node:test";
import { project } from "ono-otp/queries";
import { Account } from "./helpers.mjs";

const NOTE = "Check whether the nightly run is green, then merge #48.";

class Timers extends Account {
  static team() {
    return Object.setPrototypeOf(Account.team(), Timers.prototype);
  }
  /** The answer, or the code of the refusal. */
  set(name = "ci", minutes = 45, note = NOTE, projectId = this.projectId) {
    return this.run("projects_timer_set", { projectId, name, minutes, note }) ? this.response : this.refused;
  }
  cancel(name = "ci", projectId = this.projectId) {
    return this.run("projects_timer_cancel", { projectId, name }) ? this.response.status : this.refused;
  }
  archive(archived = true) { this.run("projects_update", { projectId: this.projectId, archived }); }
  /** By name and state, as projects_get has them. */
  get timers() {
    return project(this.state, { projectId: this.projectId }).value.timers.map(({ name, state }) => `${name} ${state}`);
  }
}

/** Where the message of a timer can be. */
const PLACES = {
  running: account => account.set(),
  waiting: account => {
    account.set();
    account.pass(45);
  },
  attempted: account => {
    account.ready(account.orchestrator);
    PLACES.waiting(account);
    account.busy(account.state.inFlight[0].key, "working");
  },
  undecided: account => {
    PLACES.attempted(account);
    account.must({ type: "unresolved", key: account.state.inFlight[0].key });
  },
};
const at = place => {
  const account = Timers.team();
  PLACES[place](account);
  account.given.length = 0;
  return account;
};

test("a timer that is due is given to the orchestrator once", () => {
  const account = Timers.team();
  account.ready(account.orchestrator);
  account.clock = Date.UTC(2026, 11, 23, 13, 47);
  account.tick = 0;
  assert.deepEqual(account.set(" ci "), {
    timer: { name: "ci", note: NOTE, dueAt: Date.UTC(2026, 11, 23, 14, 32) }, replaced: false,
  });
  assert.deepEqual(account.timers, ["ci running"]);
  account.pass(44);
  assert.deepEqual(account.given, []);
  account.pass(1);
  assert.deepEqual(account.given, [
    `[Timer: ci] Due 2026-12-23 14:32 UTC, set 45 minutes before, for the orchestrator of Ono.\n${NOTE}`,
  ]);
  assert.deepEqual(account.timers, ["ci unconfirmed"]);
  account.answer(account.state.inFlight[0].key, { type: "delivered" });
  account.ready(account.orchestrator);
  account.pass(10_000);
  assert.equal(account.given.length, 1);
  assert.deepEqual(account.timers, []);
});

test("timers that are due at once come in the order of their times", () => {
  const account = Timers.team();
  account.set("second", 2);
  account.set("first", 1);
  account.clock += 600_000;
  account.must({ type: "alarm" });
  assert.deepEqual(account.texts().map(text => /^\[Timer: (\w+)\]/.exec(text)[1]), ["first", "second"]);
});

test("a message waits while the role is vacant, and goes to the next holder", () => {
  const account = Timers.team();
  account.set();
  account.end(account.orchestrator);
  account.pass(45);
  assert.deepEqual(account.timers, ["ci waiting"]);
  account.ready(account.worker);
  account.promote(account.projectId, account.worker);
  assert.equal(account.state.inFlight[0].key.session, account.worker);
  assert.equal(account.given.length, 1);
});

test("a timer that runs survives a handover", () => {
  const account = Timers.team();
  account.set();
  account.ready(account.worker);
  account.promote(account.projectId, account.worker);
  account.pass(45);
  assert.equal(account.state.inFlight[0].key.session, account.worker);
});

test("a message that one holder may not have got goes to its successor", () => {
  const account = at("undecided");
  account.ready(account.worker);
  account.promote(account.projectId, account.worker);
  assert.equal(account.given.length, 1);
  assert.equal(account.state.inFlight.at(-1).key.session, account.worker);
});

test("a timer goes by itself, also when signals wait", () => {
  const account = Timers.team();
  account.set("ci", 1);
  account.pass(1);
  account.tell(account.worker, { type: "blocked", on: "permission", record: null });
  account.ready(account.orchestrator);
  assert.match(account.delivery().text, /^\[Timer: ci\]/);
  account.answer(account.state.inFlight[0].key, { type: "delivered" });
  account.ready(account.orchestrator);
  assert.match(account.delivery().text, /^\[Supervision: blocked\]/);
});

test("a full mailbox does not keep a timer out", () => {
  const account = Timers.team();
  for (let n = 0; n < 50; n++) assert.ok(account.prompt(account.orchestrator, `p${n}`));
  assert.equal(account.prompt(account.orchestrator, "one more"), false);
  account.set("ci", 1);
  account.pass(1);
  assert.deepEqual(account.timers, ["ci waiting"]);
});

// ─── Cancelling, replacing, archiving ────────────────────────────────────────

for (const [place, cancelled, replaced, left] of [
  ["running", "cancelled", true, []],
  ["waiting", "cancelled", true, []],
  ["attempted", "unconfirmed", false, ["ci unconfirmed"]],
  ["undecided", "unconfirmed", false, ["ci unconfirmed"]],
]) {
  test(`a timer that is ${place}: a cancel answers ${cancelled}`, () => {
    const account = at(place);
    assert.equal(account.cancel("CI "), cancelled);
    assert.deepEqual(account.timers, left);
    assert.equal(account.cancel(), left.length ? "unconfirmed" : "not_found", "again, as after a lost answer");
    if (left.length) return;
    account.ready(account.orchestrator);
    account.pass(100);
    assert.deepEqual(account.given, []);
  });

  test(`a timer that is ${place}: a set with its name answers replaced: ${replaced}`, () => {
    const account = at(place);
    assert.equal(account.set("CI", 10).replaced, replaced);
    assert.deepEqual(account.timers, ["CI running"], "one entry for each name");
    assert.equal(account.set("CI", 10).replaced, true, "again, as after a lost answer");
    if (replaced) return;
    // The new one goes. The old one may have been read.
    assert.equal(account.cancel(), "unconfirmed");
    assert.deepEqual(account.timers, ["ci unconfirmed"]);
    assert.equal(account.state.timers.size, 0);
  });

  test(`a timer that is ${place}: an archived project is not woken by it`, () => {
    const account = at(place);
    account.archive();
    assert.deepEqual(account.timers, place === "undecided" ? ["ci unconfirmed"] : []);
    if (place === "undecided") {
      account.must({ type: "settle", settle: { ...account.state.unresolved[0].key, action: "release" } });
      assert.deepEqual(account.timers, []);
    }
    account.ready(account.orchestrator);
    account.pass(100);
    assert.deepEqual(account.given, []);
    account.archive(false);
    assert.deepEqual(account.timers, []);
  });
}

test("an unconfirmed message that is released is given again", () => {
  const account = at("undecided");
  account.must({ type: "settle", settle: { ...account.state.unresolved[0].key, action: "release" } });
  assert.deepEqual(account.timers, ["ci waiting"]);
  account.ready(account.orchestrator);
  assert.equal(account.given.length, 1);
});

test("an old message and a new timer under its name are both given", () => {
  const account = at("attempted");
  account.set("ci", 10, "new");
  account.pass(10);
  account.ready(account.orchestrator);
  account.answer(account.state.inFlight[0].key, { type: "delivered" });
  account.ready(account.orchestrator);
  // The same attempt can be sent more than once. onod types it once.
  assert.deepEqual([...new Set(account.given.map(text => text.split("\n")[1]))], [NOTE, "new"]);
});

// ─── What is refused ─────────────────────────────────────────────────────────

test("names are one line of 1 to 64 characters", () => {
  const account = Timers.team();
  for (const name of ["", "  ", "a\nb", "a\tb", "a\u{2028}b", "a\u{2029}b", "x".repeat(65)]) {
    assert.equal(account.set(name), "invalid_argument", JSON.stringify(name));
  }
  for (const name of ["x".repeat(64), "🔥".repeat(64), ` ${"y".repeat(64)} `]) assert.equal(account.set(name).replaced, false);
});

test("names that differ in case or Unicode form are the same, and the last spelling is shown", () => {
  const account = Timers.team();
  account.set("Caf\u{e9}");
  assert.equal(account.set("cafe\u{301}").replaced, true);
  assert.deepEqual(account.timers, ["cafe\u{301} running"]);
  assert.equal(account.cancel("CAF\u{c9}"), "cancelled");
});

test("a project has at most 20 timers, running or waiting", () => {
  const account = Timers.team();
  const other = account.project("Other");
  account.set("old", 1);
  account.ready(account.orchestrator);
  account.pass(1);
  assert.deepEqual(account.timers, ["old unconfirmed"], "this one does not count");
  for (let n = 1; n <= 20; n++) assert.equal(account.set(`t${n}`, n <= 10 ? 1 : 60).replaced, false);
  assert.equal(account.set("one more"), "too_many_timers");
  account.pass(1);
  assert.equal(account.timers.filter(timer => timer.endsWith("waiting")).length, 10);
  assert.equal(account.set("one more"), "too_many_timers");
  assert.equal(account.set("t1").replaced, true, "a waiting one is replaced");
  assert.equal(account.set("t20").replaced, true, "a running one is replaced");
  assert.equal(account.set("elsewhere", 1, NOTE, other).replaced, false);
  account.cancel("t5");
  assert.equal(account.set("one more").replaced, false);
});

test("an unknown project is not found, and an archived one takes no timer", () => {
  const account = Timers.team();
  assert.equal(account.set("ci", 1, NOTE, "nobody"), "not_found");
  assert.equal(account.cancel("ci", "nobody"), "not_found");
  account.archive();
  assert.equal(account.set(), "archived");
});
